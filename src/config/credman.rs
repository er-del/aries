//! Windows Credential Manager backend for Aries API keys.
//!
//! Keys are stored as generic credentials under the target prefix `Aries/<name>`
//! so they never sit in plaintext files and are never logged.

use std::io::{self, Write};
use std::ptr;

use zeroize::Zeroizing;

use super::{
    ProviderConfig,
    credentials::{CredentialsStore, SecretSource, SecretValue},
    invalid, reference,
};
use crate::models::ModelError;

pub const DEFAULT_TARGET_PREFIX: &str = "Aries/";

/// Returns true when tests have opted out of reading the user's real Credential Manager entries.
/// Real `aries.exe` (without `ARIES_DISABLE_CREDMAN=1`) is unaffected.
pub fn credman_disabled() -> bool {
    cfg!(test)
        || std::env::var_os("ARIES_DISABLE_CREDMAN")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// Stores secrets in Windows Credential Manager (`CRED_TYPE_GENERIC`).
pub struct CredManStore {
    prefix: String,
}

impl Default for CredManStore {
    fn default() -> Self {
        Self::new(DEFAULT_TARGET_PREFIX)
    }
}

impl CredManStore {
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
        }
    }

    fn target(&self, name: &str) -> Result<String, ModelError> {
        reference(name, false)?;
        Ok(format!("{}{name}", self.prefix))
    }

    fn is_blocked_default(&self) -> bool {
        self.prefix == DEFAULT_TARGET_PREFIX && credman_disabled()
    }

    pub fn lookup(&self, name: &str) -> Result<Option<SecretValue>, ModelError> {
        if self.is_blocked_default() {
            return Ok(None);
        }
        let target = self.target(name)?;
        cred_read(&target)
    }

    pub fn names(&self) -> Result<Vec<String>, ModelError> {
        if self.is_blocked_default() {
            return Ok(Vec::new());
        }
        cred_enumerate(&self.prefix)
    }

    /// Delete ONLY legacy Codex OAuth tokens (`aries_codex_oauth_v1*`).
    /// Never deletes any provider API key.
    pub fn delete_legacy_codex_oauth_tokens(&self) -> Result<usize, ModelError> {
        if self.is_blocked_default() {
            return Ok(0);
        }
        let mut removed = 0;
        for name in self.names()? {
            if name.starts_with("aries_codex_oauth_v1") {
                self.remove(&name)?;
                removed += 1;
            }
        }
        Ok(removed)
    }
}

impl CredentialsStore for CredManStore {
    fn resolve(
        &self,
        provider: &ProviderConfig,
    ) -> Result<(Option<SecretValue>, SecretSource), ModelError> {
        provider.validate_references()?;
        let profile = provider.profile();
        let variable = if profile.adapter == "ollama" {
            provider.ollama_credential_env()
        } else if crate::models::EnginePresetId::from_kind(provider.kind.trim())
            .is_known_local_engine()
        {
            provider.api_key_env.as_deref()
        } else {
            profile.credential_env()
        };
        let Some(name) = provider.credential_name.as_deref().or(variable) else {
            return Ok((None, SecretSource::Keyless));
        };
        if let Ok(value) = std::env::var(variable.unwrap_or(name))
            && !value.trim().is_empty()
        {
            return Ok((Some(SecretValue::new(value)), SecretSource::EnvVar));
        }
        let value = self.lookup(name)?.ok_or_else(|| ModelError::MissingEnv {
            variable: variable.unwrap_or(name).into(),
            profile: name.into(),
        })?;
        Ok((Some(value), SecretSource::CredentialsFile))
    }

    fn store(&self, name: &str, value: &SecretValue) -> Result<(), ModelError> {
        let target = self.target(name)?;
        let raw = value.expose();
        if raw.trim().is_empty() || raw.contains(['\r', '\n', '\0']) {
            return Err(invalid("Expected a nonempty single-line credential"));
        }
        cred_write(&target, raw)
    }

    fn remove(&self, name: &str) -> Result<(), ModelError> {
        let target = self.target(name)?;
        cred_delete(&target)
    }
}

/// Resolves credentials from env vars first, then Windows Credential Manager,
/// then an optional legacy `EnvFileStore` fallback. Writes/deletes go to Credential Manager.
pub struct LayeredCredentialsStore {
    credman: CredManStore,
    fallback: super::EnvFileStore,
}

impl LayeredCredentialsStore {
    pub fn new(credman: CredManStore, fallback: super::EnvFileStore) -> Self {
        Self { credman, fallback }
    }
}

impl CredentialsStore for LayeredCredentialsStore {
    fn resolve(
        &self,
        provider: &ProviderConfig,
    ) -> Result<(Option<SecretValue>, SecretSource), ModelError> {
        match self.credman.resolve(provider) {
            Err(ModelError::MissingEnv { .. }) => self.fallback.resolve(provider),
            other => other,
        }
    }

    fn store(&self, name: &str, value: &SecretValue) -> Result<(), ModelError> {
        self.credman.store(name, value)
    }

    fn remove(&self, name: &str) -> Result<(), ModelError> {
        self.credman.remove(name)
    }
}

/// Reads a secret from an interactive Windows console with echo disabled.
/// Returns a `Zeroizing<String>` so the buffer is wiped when dropped.
pub fn read_secret_hidden(prompt: &str) -> io::Result<Zeroizing<String>> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
    };

    let mut stderr = io::stderr();
    stderr.write_all(prompt.as_bytes())?;
    stderr.flush()?;

    // SAFETY: GetStdHandle(STD_INPUT_HANDLE) is safe; we only toggle echo when a console exists.
    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let mut original_mode = 0u32;
    let echo_disabled = !handle.is_null()
        && handle != INVALID_HANDLE_VALUE
        && unsafe { GetConsoleMode(handle, &mut original_mode) } != 0
        && unsafe { SetConsoleMode(handle, original_mode & !ENABLE_ECHO_INPUT) } != 0;

    let mut buf = Zeroizing::new(String::new());
    let read_result = io::stdin().read_line(&mut buf);

    if echo_disabled {
        // SAFETY: restoring the exact mode obtained from GetConsoleMode on the same handle.
        unsafe { SetConsoleMode(handle, original_mode) };
        let _ = stderr.write_all(b"\n");
        let _ = stderr.flush();
    }

    read_result?;
    let trimmed_len = buf.trim_end_matches(['\r', '\n']).len();
    buf.truncate(trimmed_len);
    Ok(buf)
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn cred_write(target: &str, secret: &str) -> Result<(), ModelError> {
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
    };

    let mut target_w = to_wide(target);
    let mut user_w = to_wide("aries");
    let mut secret_bytes = Zeroizing::new(secret.as_bytes().to_vec());

    let cred = CREDENTIALW {
        Flags: 0,
        Type: CRED_TYPE_GENERIC,
        TargetName: target_w.as_mut_ptr(),
        Comment: ptr::null_mut(),
        LastWritten: unsafe { std::mem::zeroed() },
        CredentialBlobSize: u32::try_from(secret_bytes.len())
            .map_err(|_| invalid("Credential is too large for Windows Credential Manager"))?,
        CredentialBlob: secret_bytes.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: ptr::null_mut(),
        TargetAlias: ptr::null_mut(),
        UserName: user_w.as_mut_ptr(),
    };

    // SAFETY: all pointers remain valid for the duration of CredWriteW.
    let ok = unsafe { CredWriteW(&cred, 0) };
    if ok == 0 {
        let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        return Err(ModelError::Unavailable(format!(
            "Windows Credential Manager write failed (error {code})"
        )));
    }
    Ok(())
}

fn cred_read(target: &str) -> Result<Option<SecretValue>, ModelError> {
    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{
        CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
    };

    let target_w = to_wide(target);
    let mut ptr_cred: *mut CREDENTIALW = ptr::null_mut();

    // SAFETY: target_w is null-terminated; ptr_cred is initialized by CredReadW and freed via CredFree.
    let ok = unsafe { CredReadW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr_cred) };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        if code == ERROR_NOT_FOUND {
            return Ok(None);
        }
        return Err(ModelError::Unavailable(format!(
            "Windows Credential Manager read failed (error {code})"
        )));
    }

    let result = (|| {
        // SAFETY: CredReadW succeeded and returned a non-null CREDENTIALW pointer.
        let cred = unsafe { &*ptr_cred };
        if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
            return Ok(None);
        }
        let slice = unsafe {
            std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
        };
        let text = std::str::from_utf8(slice)
            .map_err(|_| ModelError::Unavailable("Stored credential is not valid UTF-8".into()))?;
        Ok(Some(SecretValue::new(text)))
    })();

    // SAFETY: ptr_cred was allocated by CredReadW.
    unsafe { CredFree(ptr_cred.cast()) };
    result
}

/// Read a non-secret raw generic credential string (used for sealed local
/// permission mode consent stored outside config files).
#[allow(dead_code)] // no caller at present
pub(crate) fn read_raw(target: &str) -> Result<Option<String>, ModelError> {
    if credman_disabled() {
        return Ok(None);
    }
    Ok(cred_read(target)?.map(|s| s.expose().to_owned()))
}

/// Write a raw generic credential string directly to Windows Credential Manager.
#[allow(dead_code)] // no caller at present
pub(crate) fn write_raw(target: &str, value: &str) -> Result<(), ModelError> {
    if credman_disabled() {
        return Err(ModelError::Unavailable(
            "Windows Credential Manager is disabled".into(),
        ));
    }
    cred_write(target, value)
}

/// Delete a raw generic credential from Windows Credential Manager.
pub(crate) fn delete_raw(target: &str) -> Result<(), ModelError> {
    if credman_disabled() {
        return Ok(());
    }
    cred_delete(target)
}

fn cred_delete(target: &str) -> Result<(), ModelError> {
    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};

    let target_w = to_wide(target);
    // SAFETY: target_w is null-terminated.
    let ok = unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0) };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        if code == ERROR_NOT_FOUND {
            return Ok(());
        }
        return Err(ModelError::Unavailable(format!(
            "Windows Credential Manager delete failed (error {code})"
        )));
    }
    Ok(())
}

fn cred_enumerate(prefix: &str) -> Result<Vec<String>, ModelError> {
    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{CREDENTIALW, CredEnumerateW, CredFree};

    let filter = to_wide(&format!("{prefix}*"));
    let mut count = 0u32;
    let mut creds: *mut *mut CREDENTIALW = ptr::null_mut();

    // SAFETY: filter is null-terminated; creds is freed with CredFree on success.
    let ok = unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut creds) };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        if code == ERROR_NOT_FOUND {
            return Ok(Vec::new());
        }
        return Err(ModelError::Unavailable(format!(
            "Windows Credential Manager enumerate failed (error {code})"
        )));
    }

    let mut names = Vec::with_capacity(count as usize);
    // SAFETY: CredEnumerateW returned `count` valid credential pointers.
    let slice = unsafe { std::slice::from_raw_parts(creds, count as usize) };
    for &cred_ptr in slice {
        if cred_ptr.is_null() {
            continue;
        }
        let target_ptr = unsafe { (*cred_ptr).TargetName };
        if target_ptr.is_null() {
            continue;
        }
        let mut len = 0usize;
        unsafe {
            while *target_ptr.add(len) != 0 {
                len += 1;
            }
            let wide = std::slice::from_raw_parts(target_ptr, len);
            let target = String::from_utf16_lossy(wide);
            if let Some(name) = target.strip_prefix(prefix) {
                names.push(name.to_owned());
            }
        }
    }
    unsafe { CredFree(creds.cast()) };
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credman_roundtrip_isolated_prefix() {
        let unique = format!("AriesTest-{}/", uuid::Uuid::new_v4());
        let store = CredManStore::new(unique);
        let key_name = "TEST_API_KEY";

        assert!(store.lookup(key_name).unwrap().is_none());
        store
            .store(key_name, &SecretValue::new("dummy-not-a-real-key"))
            .unwrap();
        let read = store.lookup(key_name).unwrap().expect("stored secret");
        assert_eq!(read.expose(), "dummy-not-a-real-key");
        assert_eq!(store.names().unwrap(), vec![key_name.to_string()]);

        store.remove(key_name).unwrap();
        assert!(store.lookup(key_name).unwrap().is_none());
        assert!(store.names().unwrap().is_empty());
    }
}
