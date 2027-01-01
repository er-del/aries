//! URL validation rules for `open`. No DNS, network calls, or app lookup.
//!
//! Adapted from Freefall (`src/freefall/open_links.py`, MIT license).

use url::Url;

pub const REFUSED: &str = "open_scheme_refused: use an HTTP or HTTPS link or a mailto draft";
pub const INVALID: &str = "open_invalid_url: check the address and encode spaces as %20";

/// Common top-level domains for recognizing bare hostnames without DNS.
const COMMON_TLDS: &[&str] = &[
    "ai", "app", "au", "biz", "ca", "ch", "cloud", "co", "com", "de", "dev", "edu", "es", "eu",
    "fr", "gov", "in", "info", "io", "it", "jp", "kr", "me", "net", "nl", "nz", "org", "page",
    "ru", "se", "sh", "site", "so", "tech", "to", "tv", "uk", "us", "xyz",
];

const LOCAL_EXTS: &[&str] = &[
    ".app", ".exe", ".txt", ".md", ".pdf", ".docx", ".xlsx", ".csv", ".json", ".toml", ".rs",
];

fn has_scheme(name: &str) -> bool {
    let Some((prefix, _)) = name.split_once(':') else {
        return false;
    };
    let mut chars = prefix.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn valid_domain(domain: &str) -> bool {
    let mut labels = domain.split('.').peekable();
    let mut count = 0usize;
    while let Some(label) = labels.next() {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        let bytes = label.as_bytes();
        if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
            return false;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return false;
        }
        count += 1;
        if labels.peek().is_none() && !(2..=63).contains(&label.len()) {
            return false;
        }
    }
    count >= 2 && domain.is_ascii()
}

/// Recognize explicit schemes or bare domains (e.g. `example.com`) without touching the network.
pub fn instant_link(name: &str) -> Option<String> {
    let host = name.split(['/', '#', '?']).next().unwrap_or(name);
    let (domain, port) = match host.split_once(':') {
        Some((d, p)) => (d, Some(p)),
        None => (host, None),
    };
    let lower = domain.to_ascii_lowercase();
    let local = (lower.starts_with("com.")
        || lower.starts_with("org.")
        || lower.starts_with("net.")
        || lower.starts_with("io."))
        && lower.matches('.').count() >= 2
        || LOCAL_EXTS.iter().any(|ext| lower.ends_with(ext));
    let tld = lower.rsplit('.').next().unwrap_or_default();
    let port_ok = port.is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !local && COMMON_TLDS.contains(&tld) && valid_domain(domain) && port_ok {
        return Some(format!("https://{name}"));
    }
    if has_scheme(name) {
        return Some(name.to_owned());
    }
    None
}

/// Validate an `open` target. Plain app/folder names return `None` (allowed).
pub fn link_error(name: &str) -> Option<&'static str> {
    let name = name.trim();
    if !has_scheme(name) {
        return None;
    }
    let scheme = name
        .split_once(':')
        .map(|(s, _)| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(scheme.as_str(), "http" | "https" | "mailto") {
        return Some(REFUSED);
    }
    if name
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '"' | '<' | '>'))
    {
        return Some(INVALID);
    }
    // Reject broken percent escapes.
    let bytes = name.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'%'
            && !(i + 2 < bytes.len()
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit())
        {
            return Some(INVALID);
        }
    }
    if scheme == "mailto" {
        let rest = &name[7..];
        if rest.starts_with("//") || rest.contains('#') {
            return Some(INVALID);
        }
        let (addr, query) = match rest.split_once('?') {
            Some((a, q)) => (a, Some(q)),
            None => (rest, None),
        };
        let Some((local, dom)) = addr.split_once('@') else {
            return Some(INVALID);
        };
        if local.is_empty()
            || dom.is_empty()
            || dom.contains('@')
            || addr
                .chars()
                .any(|c| matches!(c, '/' | ':' | ',' | ';' | '?' | '&' | '%'))
        {
            return Some(INVALID);
        }
        if let Some(q) = query {
            for field in q.split('&') {
                let Some((k, _)) = field.split_once('=') else {
                    return Some(INVALID);
                };
                if !matches!(k.to_ascii_lowercase().as_str(), "subject" | "body") {
                    return Some(INVALID);
                }
            }
        }
        return None;
    }
    let Ok(url) = Url::parse(name) else {
        return Some(INVALID);
    };
    if url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port() == Some(0)
        || name
            .split(['/', '?', '#'])
            .nth(2)
            .is_some_and(|auth| auth.ends_with(':'))
    {
        return Some(INVALID);
    }
    None
}
