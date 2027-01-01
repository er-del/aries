use super::{
    AppConfig,
    credentials::{io_error, lock, replace, sibling, write_new},
    invalid, looks_secret,
};
use crate::models::ModelError;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use toml_edit::{DocumentMut, Item, TableLike, value};

pub struct MigrationPreview {
    pub toml: String,
    pub diff: String,
}

/// Removed provider IDs that must migrate to `"disabled"` (never auto-switched).
/// `anthropic` is intentionally NOT in this list (explicit paid API key exception).
pub const REMOVED_PROVIDER_IDS: &[&str] = &[
    "chatgpt",
    "codex-oauth",
    "openai",
    "deepseek",
    "qwen",
    "qwen-omni-realtime",
    "openai-realtime",
    "openai_decisions",
    "openai-stt",
    "gemini-stt",
];

/// Outcome of migrating old saved provider settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProviderMigrationResult {
    pub changed: bool,
    pub disabled_provider: Option<String>,
    pub notice: Option<String>,
}

/// Safely migrate a saved active provider selection pointing to a removed provider.
/// Sets the selection to `"disabled"` (never auto-switches to another provider),
/// leaves `anthropic` untouched, and emits a one-time user-facing notice.
pub fn migrate_removed_provider_selection(active_provider: &str) -> ProviderMigrationResult {
    let trimmed = active_provider.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("disabled") {
        return ProviderMigrationResult::default();
    }
    if REMOVED_PROVIDER_IDS
        .iter()
        .any(|id| id.eq_ignore_ascii_case(trimmed))
    {
        return ProviderMigrationResult {
            changed: true,
            disabled_provider: Some(trimmed.to_string()),
            notice: Some(format!(
                "Provider '{trimmed}' was removed in this version of Aries. It has been set to disabled — please choose a Free API key provider, Anthropic (Paid API key required), or ChatGPT Plus/Pro (SIWC). No API keys were deleted."
            )),
        };
    }
    ProviderMigrationResult::default()
}

fn rename(table: &mut dyn TableLike, old: &str, new: &str) {
    let Some(key) = table.key(old) else { return };
    let decor = key.leaf_decor().clone();
    let item = table.remove(old).unwrap();
    table.insert(new, item);
    *table.key_mut(new).unwrap().leaf_decor_mut() = decor;
}

// One full-context hunk. Retain matching lines as context across table edits.
fn unified_diff(before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }
    let old = before.split_inclusive('\n');
    let new = after.split_inclusive('\n').collect::<Vec<_>>();
    let mut diff = format!(
        "--- a/aries.toml\n+++ b/aries.toml\n@@ -1,{} +1,{} @@\n",
        before.lines().count(),
        new.len()
    );
    let mut emit = |mark: char, line: &str| {
        diff.push(mark);
        diff.push_str(line);
        if !line.ends_with('\n') {
            diff.push_str("\n\\ No newline at end of file\n");
        }
    };
    let mut rest = &new[..];
    for line in old {
        if let Some(index) = rest.iter().position(|&s| s == line) {
            for addition in &rest[..index] {
                emit('+', addition);
            }
            emit(' ', line);
            rest = &rest[index + 1..];
        } else {
            emit('-', line);
        }
    }
    for addition in rest {
        emit('+', addition);
    }
    diff
}

pub(super) fn migrate_document(
    source: &str,
    mut doc: DocumentMut,
) -> Result<DocumentMut, ModelError> {
    if looks_secret(source) {
        return Err(invalid("Remove literal credentials before migration"));
    }
    // AppConfig normalizes v0.3 and retains v1 role-specific overrides.
    let expected = AppConfig::from_toml_str(source)?;
    rename(doc.as_table_mut(), "profiles", "providers");
    if let Some(providers) = doc.get_mut("providers").and_then(Item::as_table_like_mut) {
        for (_, provider) in providers.iter_mut() {
            let table = provider
                .as_table_like_mut()
                .ok_or_else(|| invalid("Invalid profile"))?;
            rename(table, "adapter", "kind");
        }
    }
    if let Some((key, roi)) = doc.remove_entry("verify_roi") {
        let mut control = toml_edit::Table::new();
        control.insert_formatted(&key, roi);
        doc["control"] = Item::Table(control);
    }
    if !doc.contains_key("version") {
        doc["version"] = value(1);
    }
    if let Some(routing) = doc.get_mut("routing").and_then(Item::as_table_like_mut)
        && !routing.contains_key("decide")
    {
        routing.insert("decide", value("local"));
    }
    let toml = doc.to_string();
    let migrated = AppConfig::from_toml_str(&toml)?;
    if migrated != expected {
        return Err(invalid("Migration changed routing settings"));
    }
    Ok(doc)
}

pub fn preview_legacy_toml(source: &str) -> Result<MigrationPreview, ModelError> {
    let doc = source
        .parse::<DocumentMut>()
        .map_err(|_| invalid("Invalid legacy TOML"))?;
    let toml = migrate_document(source, doc)?.to_string();
    Ok(MigrationPreview {
        diff: unified_diff(source, &toml),
        toml,
    })
}

/// Recheck both sides of the preview under the write lock before backing up.
/// Returns the backup path only when the migration changed the file.
pub fn apply_migration(
    path: &Path,
    preview: &MigrationPreview,
) -> Result<Option<PathBuf>, ModelError> {
    let _guard = lock(path).map_err(io_error)?;
    let source = fs::read_to_string(path).map_err(io_error)?;
    let current = preview_legacy_toml(&source)?;
    if current.toml != preview.toml || current.diff != preview.diff {
        return Err(invalid("Configuration changed. Preview migration again"));
    }
    if current.diff.is_empty() {
        return Ok(None);
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid("Invalid system time"))?
        .as_nanos();
    let backup = sibling(path, format!("{stamp}.bak"));
    write_new(&backup, source.as_bytes()).map_err(io_error)?;
    replace(path, current.toml.as_bytes()).map_err(io_error)?;
    Ok(Some(backup))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_removed_providers_disables_without_autoswitch_and_keeps_anthropic() {
        for removed in [
            "chatgpt",
            "codex-oauth",
            "openai",
            "deepseek",
            "qwen-omni-realtime",
            "openai-realtime",
            "openai-stt",
            "gemini-stt",
        ] {
            let res = migrate_removed_provider_selection(removed);
            assert!(res.changed, "{removed} should migrate");
            assert_eq!(res.disabled_provider.as_deref(), Some(removed));
            let notice = res.notice.expect("must emit one-time notice");
            assert!(notice.contains("disabled") && notice.contains("No API keys were deleted"));
        }

        // Override: Anthropic is explicitly KEPT and must never be migrated or disabled.
        let ant = migrate_removed_provider_selection("anthropic");
        assert!(!ant.changed);
        assert!(ant.notice.is_none());

        // Fresh install and kept providers are untouched.
        for kept in [
            "",
            "disabled",
            "gemini",
            "groq",
            "openrouter",
            "nvidia_nim",
            "chatgpt_siwc",
            "ollama",
        ] {
            let res = migrate_removed_provider_selection(kept);
            assert!(!res.changed, "{kept} should not migrate");
            assert!(res.notice.is_none());
        }
    }
}
