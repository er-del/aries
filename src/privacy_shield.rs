//! Fast, zero-dependency local Privacy Shield & secret redactor.
//!
//! Adapted from Benson (MIT License, Copyright (c) 2026 Kenvero):
//! `reference/benson/windows/src/Benson.Core/Security/PrivacyAppList.cs` and `PrivacyRedactor.cs`.

const SENSITIVE_APPS: &[&str] = &[
    "passwords",
    "keychain access",
    "1password",
    "1password7",
    "1password8",
    "onepassword",
    "bitwarden",
    "keepass",
    "keepass2",
    "keepassxc",
    "dashlane",
    "lastpass",
    "protonpass",
    "proton pass",
    "protonmail",
    "proton mail",
    "tutanota",
    "tuta",
    "enpass",
    "roboform",
    "nordpass",
    "keeper",
    "keeperpasswordmanager",
    "keeper password manager",
    "icloudpasswords",
    "icloud passwords",
    "authy",
    "ente_auth",
    "ente auth",
    "yubico authenticator",
    "pwsafe",
    "passwordsafe",
    "strongbox",
    "macpass",
    "secrets",
    "signal",
    "ledger live",
    "ledger-live",
    "trezor suite",
    "trezor-suite",
    "exodus",
    "phantom",
    "electrum",
    "bitcoin core",
    "bitcoin-qt",
    "sparrow wallet",
    "wasabi wallet",
    "atomic wallet",
    "monero-wallet-gui",
    "nault",
    "seahorse",
    "kwalletmanager",
    "kwalletmanager5",
];

const WINDOWS_SYSTEM_PROMPTS: &[&str] = &[
    "consent",
    "credentialuibroker",
    "lockapp",
    "logonui",
    "winlogon",
    "sechealthui",
    "securityhealthsystray",
    "securityhealthservice",
    "smartscreen",
    "pickerhost",
    "windows security",
    "useraccountcontrolsettings",
    "bioenrollmenthost",
    "lsass",
    "lsaiso",
    "regedit",
    "taskmgr",
    "mmc",
];

const SENSITIVE_HOSTS: &[&str] = &[
    // Password manager web vaults
    "1password.com",
    "1password.ca",
    "1password.eu",
    "bitwarden.com",
    "bitwarden.eu",
    "lastpass.com",
    "dashlane.com",
    "keepersecurity.com",
    "keepersecurity.eu",
    "nordpass.com",
    "pass.proton.me",
    "roboform.com",
    "passwords.google.com",
    "vault.zoho.com",
    // Banks, cards and payments
    "chase.com",
    "bankofamerica.com",
    "wellsfargo.com",
    "citi.com",
    "citibank.com",
    "capitalone.com",
    "usbank.com",
    "pnc.com",
    "schwab.com",
    "fidelity.com",
    "vanguard.com",
    "americanexpress.com",
    "discover.com",
    "ally.com",
    "sofi.com",
    "chime.com",
    "usaa.com",
    "navyfederal.org",
    "truist.com",
    "tdbank.com",
    "citizensbank.com",
    "regions.com",
    "key.com",
    "53.com",
    "huntington.com",
    "synchrony.com",
    "mysynchrony.com",
    "marcus.com",
    "etrade.com",
    "robinhood.com",
    "merrilledge.com",
    "ml.com",
    "betterment.com",
    "wealthfront.com",
    "paypal.com",
    "venmo.com",
    "cash.app",
    "wise.com",
    "revolut.com",
    "monzo.com",
    "barclays.co.uk",
    "hsbc.com",
    "hsbc.co.uk",
    "lloydsbank.com",
    "lloydsbank.co.uk",
    "natwest.com",
    "santander.co.uk",
    "nationwide.co.uk",
    "halifax.co.uk",
    "halifax-online.co.uk",
    "tsb.co.uk",
    "starlingbank.com",
    "firstdirect.com",
    "virginmoney.com",
    "rbs.co.uk",
    "bankofscotland.co.uk",
    "n26.com",
    "bunq.com",
    "deutsche-bank.de",
    "commerzbank.de",
    "sparkasse.de",
    "ing.nl",
    "ing.de",
    "abnamro.nl",
    "rabobank.nl",
    "rbcroyalbank.com",
    "td.com",
    "scotiabank.com",
    "bmo.com",
    "cibc.com",
    "tangerine.ca",
    "desjardins.com",
    "commbank.com.au",
    "westpac.com.au",
    "anz.com",
    "anz.com.au",
    "nab.com.au",
    "onlinesbi.sbi",
    "hdfcbank.com",
    "icicibank.com",
    "axisbank.com",
    "mufg.jp",
    "smbc.co.jp",
    "mizuhobank.co.jp",
    "jp-bank.japanpost.jp",
    "emiratesnbd.com",
    "alrajhibank.com.sa",
    // Crypto exchanges
    "coinbase.com",
    "kraken.com",
    "binance.com",
    "gemini.com",
    "crypto.com",
];

const URL_SCHEMES: &[&str] = &[
    "postgresql://",
    "postgres://",
    "mongodb+srv://",
    "mongodb://",
    "mysql://",
    "rediss://",
    "redis://",
    "amqps://",
    "amqp://",
    "https://",
    "http://",
    "ftps://",
    "ftp://",
    "sftp://",
    "ssh://",
    "wss://",
    "ws://",
];

const PEM_BEGIN: &str = "-----BEGIN ";
const PEM_END: &str = "-----END ";

/// Fast O(n) prefilter: returns `false` when text cannot possibly match any secret pattern or card.
pub fn has_secret_hint(input: &str) -> bool {
    let b = input.as_bytes();
    if b.len() < 7 {
        return false;
    }
    let mut digits = 0usize;
    for &ch in b {
        if ch.is_ascii_digit() {
            digits += 1;
            if digits >= 9 {
                return true;
            }
        }
        if matches!(ch, b'_' | b'@' | b':' | b'=') {
            return true;
        }
    }
    input.contains("sk-")
        || input.contains("glpat-")
        || input.contains("pypi-")
        || input.contains("xox")
        || input.contains("xai-")
        || input.contains("AIza")
        || input.contains("AKIA")
        || input.contains("ASIA")
        || input.contains("eyJ")
        || input.contains(PEM_BEGIN)
        || b.windows(7)
            .any(|w| w[..6].eq_ignore_ascii_case(b"bearer") && w[6].is_ascii_whitespace())
        || b.windows(6)
            .any(|w| w[..5].eq_ignore_ascii_case(b"basic") && w[5].is_ascii_whitespace())
}

/// Redact API keys, JWTs, PEM blocks, credentialed URLs, Bearer/Basic headers, SSNs, and Luhn-valid cards.
pub fn redact_secrets(input: &str) -> String {
    if !has_secret_hint(input) {
        return input.to_owned();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut last = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(end) = match_secret_span(input, bytes, i) {
            out.push_str(&input[last..i]);
            out.push_str("[redacted]");
            i = end;
            last = end;
        } else if bytes[i].is_ascii() {
            i += 1;
        } else {
            let ch_len = input[i..].chars().next().map_or(1, char::len_utf8);
            i += ch_len;
        }
    }
    if last == 0 {
        return input.to_owned();
    }
    out.push_str(&input[last..]);
    out
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

fn is_auth_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=')
}

fn is_b64url_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')
}

fn starts_with_ci(bytes: &[u8], i: usize, pat: &[u8]) -> bool {
    i + pat.len() <= bytes.len() && bytes[i..i + pat.len()].eq_ignore_ascii_case(pat)
}

fn match_prefixed_token(
    bytes: &[u8],
    i: usize,
    prefix: &[u8],
    min_tail: usize,
    allow_dash: bool,
) -> Option<usize> {
    if !bytes[i..].starts_with(prefix) {
        return None;
    }
    if i > 0 && is_word_byte(bytes[i - 1]) {
        return None;
    }
    let start = i + prefix.len();
    let mut end = start;
    while end < bytes.len() {
        let b = bytes[end];
        let ok = if allow_dash {
            is_token_byte(b)
        } else {
            b.is_ascii_alphanumeric() || b == b'_'
        };
        if !ok {
            break;
        }
        end += 1;
    }
    (end - start >= min_tail).then_some(end)
}

fn match_pem(input: &str, i: usize) -> Option<usize> {
    let rest = &input[i..];
    if !rest.starts_with(PEM_BEGIN) {
        return None;
    }
    let after_begin = &rest[PEM_BEGIN.len()..];
    let header_end = after_begin.find("-----")?;
    let header = &after_begin[..header_end];
    if !header.ends_with("PRIVATE KEY") && !header.ends_with("PRIVATE KEY BLOCK") {
        return None;
    }
    if !header
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b' ')
    {
        return None;
    }
    let body_start = i + PEM_BEGIN.len() + header_end + 5;
    if let Some(end_rel) = input[body_start..].find(PEM_END) {
        let end_header = body_start + end_rel + PEM_END.len();
        if let Some(close_rel) = input[end_header..].find("-----") {
            return Some(end_header + close_rel + 5);
        }
    }
    Some(input.len())
}

fn match_credentialed_url(bytes: &[u8], i: usize) -> Option<usize> {
    if i > 0 && is_word_byte(bytes[i - 1]) {
        return None;
    }
    let scheme = URL_SCHEMES
        .iter()
        .find(|s| starts_with_ci(bytes, i, s.as_bytes()))?;
    let mut pos = i + scheme.len();
    let colon_limit = bytes.len();
    let mut colon_pos = None;
    while pos < colon_limit {
        let b = bytes[pos];
        if b.is_ascii_whitespace() || matches!(b, b'/' | b'@') {
            break;
        }
        if b == b':' {
            colon_pos = Some(pos);
            break;
        }
        pos += 1;
    }
    let colon = colon_pos?;
    if colon == i + scheme.len() {
        return None;
    }
    let mut end = colon + 1;
    while end < bytes.len() {
        let b = bytes[end];
        if b.is_ascii_whitespace() || b == b'/' {
            return None;
        }
        if b == b'@' {
            return (end > colon + 1).then_some(end + 1);
        }
        end += 1;
    }
    None
}

fn match_jwt(bytes: &[u8], i: usize) -> Option<usize> {
    if !bytes[i..].starts_with(b"eyJ") || (i > 0 && is_word_byte(bytes[i - 1])) {
        return None;
    }
    let mut p = i;
    let mut seg = 0usize;
    let mut seg_len = 0usize;
    while p < bytes.len() {
        let b = bytes[p];
        if is_b64url_byte(b) {
            seg_len += 1;
            p += 1;
        } else if b == b'.' && seg < 2 && seg_len >= 10 {
            seg += 1;
            seg_len = 0;
            p += 1;
        } else {
            break;
        }
    }
    (seg == 2 && seg_len >= 10).then_some(p)
}

fn match_auth_header(bytes: &[u8], i: usize) -> Option<usize> {
    if i > 0 && is_word_byte(bytes[i - 1]) {
        return None;
    }
    let is_bearer = starts_with_ci(bytes, i, b"bearer");
    let prefix = if is_bearer {
        6
    } else if starts_with_ci(bytes, i, b"basic") {
        5
    } else {
        return None;
    };
    let mut p = i + prefix;
    if p >= bytes.len() || !bytes[p].is_ascii_whitespace() {
        return None;
    }
    while p < bytes.len() && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    let start = p;
    while p < bytes.len() && is_auth_token_byte(bytes[p]) {
        p += 1;
    }
    let len = p - start;
    if is_bearer {
        let has_marker = bytes[start..p]
            .iter()
            .any(|b| b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'+' | b'/' | b'='));
        (len >= 8 || (len >= 6 && has_marker)).then_some(p)
    } else {
        (len >= 16).then_some(p)
    }
}

const SECRET_KV_KEYS: &[&[u8]] = &[
    b"refresh_token",
    b"access_token",
    b"client_secret",
    b"authorization",
    b"private_key",
    b"auth_token",
    b"passphrase",
    b"password",
    b"api_key",
    b"apikey",
    b"passwd",
    b"secret",
    b"token",
];

fn match_kv_secret(bytes: &[u8], i: usize) -> Option<usize> {
    if i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_') {
        return None;
    }
    let key = SECRET_KV_KEYS
        .iter()
        .find(|k| starts_with_ci(bytes, i, k))?;
    let mut p = i + key.len();
    if p < bytes.len() && matches!(bytes[p], b'"' | b'\'') {
        p += 1;
    }
    while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
        p += 1;
    }
    if p >= bytes.len() || !matches!(bytes[p], b'=' | b':') {
        return None;
    }
    p += 1;
    while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
        p += 1;
    }
    if p >= bytes.len() {
        return None;
    }
    if matches!(bytes[p], b'"' | b'\'') {
        let quote = bytes[p];
        p += 1;
        let val_start = p;
        while p < bytes.len() && bytes[p] != quote && !matches!(bytes[p], b'\r' | b'\n') {
            p += 1;
        }
        let val = &bytes[val_start..p];
        if val.iter().all(|b| b.is_ascii_whitespace()) {
            return None;
        }
        if p < bytes.len() && bytes[p] == quote {
            p += 1;
        }
        return Some(p);
    }
    let val_start = p;
    while p < bytes.len()
        && !bytes[p].is_ascii_whitespace()
        && !matches!(
            bytes[p],
            b',' | b';' | b'}' | b']' | b')' | b'>' | b'&' | b'#'
        )
    {
        p += 1;
    }
    if key == b"authorization"
        && (bytes[val_start..p].eq_ignore_ascii_case(b"bearer")
            || bytes[val_start..p].eq_ignore_ascii_case(b"basic"))
    {
        return match_auth_header(bytes, val_start);
    }
    while p > val_start && bytes[p - 1] == b'.' {
        p -= 1;
    }
    (p > val_start).then_some(p)
}

fn match_aws_secret(bytes: &[u8], i: usize) -> Option<usize> {
    const LABEL: &[u8] = b"AWS_SECRET_ACCESS_KEY";
    if !bytes[i..].starts_with(LABEL) {
        return None;
    }
    let mut p = i + LABEL.len();
    while p < bytes.len() && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if p >= bytes.len() || !matches!(bytes[p], b':' | b'=') {
        return None;
    }
    p += 1;
    while p < bytes.len() && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    if p < bytes.len() && matches!(bytes[p], b'"' | b'\'') {
        p += 1;
    }
    let start = p;
    while p < bytes.len()
        && (bytes[p].is_ascii_alphanumeric() || matches!(bytes[p], b'/' | b'+' | b'='))
    {
        p += 1;
    }
    if p - start < 32 {
        return None;
    }
    if p < bytes.len() && matches!(bytes[p], b'"' | b'\'') {
        p += 1;
    }
    Some(p)
}

fn match_ssn(bytes: &[u8], i: usize) -> Option<usize> {
    if i + 11 > bytes.len() {
        return None;
    }
    if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
        return None;
    }
    if i + 11 < bytes.len() && bytes[i + 11].is_ascii_alphanumeric() {
        return None;
    }
    let seg = &bytes[i..i + 11];
    let ok = seg[0..3].iter().all(u8::is_ascii_digit)
        && seg[3] == b'-'
        && seg[4..6].iter().all(u8::is_ascii_digit)
        && seg[6] == b'-'
        && seg[7..11].iter().all(u8::is_ascii_digit);
    ok.then_some(i + 11)
}

fn luhn_valid(digits: &[u8]) -> bool {
    let mut sum = 0u32;
    let mut double = false;
    for &d in digits.iter().rev() {
        let mut n = u32::from(d - b'0');
        if double {
            n *= 2;
            if n > 9 {
                n -= 9;
            }
        }
        sum += n;
        double = !double;
    }
    sum.is_multiple_of(10)
}

fn match_luhn_card(bytes: &[u8], i: usize) -> Option<usize> {
    if !bytes[i].is_ascii_digit() || (i > 0 && bytes[i - 1].is_ascii_digit()) {
        return None;
    }
    let mut digits = [0u8; 19];
    let mut count = 0usize;
    let mut p = i;
    let mut last_digit_end = i;
    while p < bytes.len() && count < 19 {
        let b = bytes[p];
        if b.is_ascii_digit() {
            digits[count] = b;
            count += 1;
            p += 1;
            last_digit_end = p;
        } else if matches!(b, b' ' | b'-') && p + 1 < bytes.len() && bytes[p + 1].is_ascii_digit() {
            p += 1;
        } else {
            break;
        }
    }
    if last_digit_end < bytes.len() && bytes[last_digit_end].is_ascii_digit() {
        return None;
    }
    (count >= 13 && luhn_valid(&digits[..count])).then_some(last_digit_end)
}

fn match_secret_span(input: &str, bytes: &[u8], i: usize) -> Option<usize> {
    match bytes[i] {
        b'-' => match_pem(input, i),
        b's' => match_prefixed_token(bytes, i, b"sk-ant-", 16, true)
            .or_else(|| match_prefixed_token(bytes, i, b"sk-proj-", 16, true))
            .or_else(|| match_prefixed_token(bytes, i, b"sk-live-", 16, true))
            .or_else(|| match_prefixed_token(bytes, i, b"sk-test-", 16, true))
            .or_else(|| match_prefixed_token(bytes, i, b"sk-or-v1-", 16, true))
            .or_else(|| match_prefixed_token(bytes, i, b"sk-", 8, true))
            .or_else(|| match_prefixed_token(bytes, i, b"sk_live_", 16, false))
            .or_else(|| match_prefixed_token(bytes, i, b"sk_test_", 16, false))
            .or_else(|| match_kv_secret(bytes, i))
            .or_else(|| match_credentialed_url(bytes, i)),
        b'r' => match_prefixed_token(bytes, i, b"rk_live_", 16, false)
            .or_else(|| match_prefixed_token(bytes, i, b"rk_test_", 16, false))
            .or_else(|| match_kv_secret(bytes, i))
            .or_else(|| match_credentialed_url(bytes, i)),
        b'w' => match_prefixed_token(bytes, i, b"whsec_", 16, false)
            .or_else(|| match_credentialed_url(bytes, i)),
        b'g' => match_prefixed_token(bytes, i, b"github_pat_", 22, false)
            .or_else(|| match_prefixed_token(bytes, i, b"ghp_", 20, false))
            .or_else(|| match_prefixed_token(bytes, i, b"gho_", 20, false))
            .or_else(|| match_prefixed_token(bytes, i, b"ghu_", 20, false))
            .or_else(|| match_prefixed_token(bytes, i, b"ghs_", 20, false))
            .or_else(|| match_prefixed_token(bytes, i, b"ghr_", 20, false))
            .or_else(|| match_prefixed_token(bytes, i, b"glpat-", 20, true))
            .or_else(|| match_prefixed_token(bytes, i, b"gsk_", 20, false)),
        b'h' => match_prefixed_token(bytes, i, b"hf_", 20, false)
            .or_else(|| match_credentialed_url(bytes, i)),
        b'n' => match_prefixed_token(bytes, i, b"npm_", 20, false),
        b'p' => match_prefixed_token(bytes, i, b"pypi-", 20, true)
            .or_else(|| match_kv_secret(bytes, i))
            .or_else(|| match_credentialed_url(bytes, i)),
        b'v' => match_prefixed_token(bytes, i, b"vck_", 20, true),
        b'x' => match_prefixed_token(bytes, i, b"xoxb-", 12, true)
            .or_else(|| match_prefixed_token(bytes, i, b"xoxa-", 12, true))
            .or_else(|| match_prefixed_token(bytes, i, b"xoxp-", 12, true))
            .or_else(|| match_prefixed_token(bytes, i, b"xoxr-", 12, true))
            .or_else(|| match_prefixed_token(bytes, i, b"xoxs-", 12, true))
            .or_else(|| match_prefixed_token(bytes, i, b"xai-", 20, false)),
        b'A' => match_prefixed_token(bytes, i, b"AIza", 25, true)
            .or_else(|| match_prefixed_token(bytes, i, b"AKIA", 16, false))
            .or_else(|| match_prefixed_token(bytes, i, b"ASIA", 16, false))
            .or_else(|| match_aws_secret(bytes, i))
            .or_else(|| match_kv_secret(bytes, i))
            .or_else(|| match_credentialed_url(bytes, i)),
        b'B' | b'b' => match_auth_header(bytes, i),
        b'e' => match_jwt(bytes, i),
        b'a' => match_kv_secret(bytes, i).or_else(|| match_credentialed_url(bytes, i)),
        b'c' | b'C' | b't' | b'T' | b'P' | b'R' | b'S' => {
            match_kv_secret(bytes, i).or_else(|| match_credentialed_url(bytes, i))
        }
        b'm' | b'f' | b'H' | b'M' | b'F' | b'W' => match_credentialed_url(bytes, i),
        b'0'..=b'9' => match_ssn(bytes, i).or_else(|| match_luhn_card(bytes, i)),
        _ => None,
    }
}

fn normalize_token(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    trimmed.strip_suffix(".exe").unwrap_or(&trimmed).to_string()
}

fn matches_app_entry(candidate: &str, entry: &str) -> bool {
    if candidate == entry {
        return true;
    }
    candidate
        .strip_prefix(entry)
        .is_some_and(|rest| rest.starts_with(['.', '-', ' ']))
}

/// Returns `true` when `process_name` or `title` identifies a Windows security prompt that must never be driven.
pub fn is_system_security_prompt(process_name: Option<&str>, title: Option<&str>) -> bool {
    if let Some(proc_name) = process_name {
        let norm = normalize_token(proc_name);
        if WINDOWS_SYSTEM_PROMPTS
            .iter()
            .any(|p| matches_app_entry(&norm, p))
        {
            return true;
        }
    }
    if let Some(t) = title {
        let norm = normalize_token(t);
        if WINDOWS_SYSTEM_PROMPTS
            .iter()
            .any(|p| norm == *p || norm.contains(p) && p.contains(' '))
        {
            return true;
        }
    }
    false
}

/// Returns `true` when `host` equals or is a subdomain of a known bank, payment, crypto, or password-vault host.
pub fn is_sensitive_host(host: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    SENSITIVE_HOSTS.iter().any(|site| {
        h == *site
            || h.strip_suffix(site)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

/// Returns `true` when `app` or `title` identifies a password manager, authenticator, wallet, or sensitive site.
pub fn is_sensitive_app_or_title(app: Option<&str>, title: Option<&str>) -> bool {
    if is_system_security_prompt(app, title) {
        return true;
    }
    if let Some(app_name) = app {
        let norm = normalize_token(app_name);
        if SENSITIVE_APPS
            .iter()
            .any(|entry| matches_app_entry(&norm, entry))
        {
            return true;
        }
    }
    if let Some(t) = title {
        let lower = t.to_ascii_lowercase();
        if SENSITIVE_HOSTS.iter().any(|host| {
            let mut start = 0usize;
            while let Some(rel) = lower[start..].find(host) {
                let pos = start + rel;
                let before_ok = pos == 0
                    || !lower.as_bytes()[pos - 1].is_ascii_alphanumeric()
                        && lower.as_bytes()[pos - 1] != b'-';
                let after = pos + host.len();
                let after_ok = after == lower.len()
                    || !lower.as_bytes()[after].is_ascii_alphanumeric()
                        && lower.as_bytes()[after] != b'-';
                if before_ok && after_ok {
                    return true;
                }
                start = after;
            }
            false
        }) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_api_keys_tokens_and_headers() {
        let samples = [
            "key=sk-ant-api03-abcdefghijklmnop1234",
            "openai sk-proj-1234567890abcdefghijklmn",
            "token sk-secret12345 failed",
            "stripe sk_live_1234567890abcdef1234",
            "hook whsec_1234567890abcdef1234",
            "gh ghp_1234567890abcdefghijklmno",
            "pat github_pat_1234567890abcdefghijklm",
            "gl glpat-1234567890abcdefghijklm",
            "hf hf_1234567890abcdefghijklm",
            "npm npm_1234567890abcdefghijklm",
            "pypi pypi-1234567890abcdefghijklm",
            "google AIzaSyA1234567890abcdefghijklmno",
            "vercel vck_1234567890abcdefghijklm",
            "aws AKIAIOSFODNN7EXAMPLE",
            "slack xoxb-123456789012-abcdef",
            "groq gsk_1234567890abcdefghijklm",
            "xai xai-1234567890abcdefghijklm",
            "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.abcdef",
            "Authorization: Basic dXNlcjpwYXNzMTIzNDU2Nzg=",
            "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        ];
        for s in samples {
            let out = redact_secrets(s);
            assert!(
                out.contains("[redacted]"),
                "expected redaction for: {s} -> {out}"
            );
        }
    }

    #[test]
    fn redacts_credentialed_urls_jwts_and_ssns() {
        let url = redact_secrets("connect postgres://admin:s3cr3t@db.internal/app now");
        assert!(
            !url.contains("s3cr3t") && url.contains("[redacted]"),
            "{url}"
        );

        let https = redact_secrets("curl https://alice:hunter2@example.com/api");
        assert!(
            !https.contains("hunter2") && https.contains("[redacted]"),
            "{https}"
        );

        let jwt = redact_secrets(
            "tok=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
        );
        assert!(
            !jwt.contains("dozjgNryP4J3jVmNHl0w5N") && jwt.contains("[redacted]"),
            "{jwt}"
        );

        let ssn = redact_secrets("SSN: 123-45-6789.");
        assert!(
            !ssn.contains("123-45-6789") && ssn.contains("[redacted]"),
            "{ssn}"
        );
    }

    #[test]
    fn redacts_pem_blocks_closed_and_unclosed_with_utf8() {
        let closed = "before café\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----\nafter";
        let out = redact_secrets(closed);
        assert!(out.starts_with("before café\n[redacted]\nafter"), "{out}");
        assert!(!out.contains("MIIEowIBAAKCAQEA"), "{out}");

        let unclosed = "header —\n-----BEGIN PRIVATE KEY-----\nsecretpayload";
        let out2 = redact_secrets(unclosed);
        assert!(out2.starts_with("header —\n[redacted]"), "{out2}");
        assert!(!out2.contains("secretpayload"), "{out2}");
    }

    #[test]
    fn redacts_only_luhn_valid_card_numbers() {
        let valid_card = redact_secrets("Card: 4111 1111 1111 1111 thanks");
        assert!(
            !valid_card.contains("4111 1111") && valid_card.contains("[redacted]"),
            "{valid_card}"
        );

        let valid_dashes = redact_secrets("Card: 4242-4242-4242-4242");
        assert!(
            !valid_dashes.contains("4242-4242") && valid_dashes.contains("[redacted]"),
            "{valid_dashes}"
        );

        let invalid = redact_secrets("Ticket 1111 1111 1111 1111 opened");
        assert_eq!(invalid, "Ticket 1111 1111 1111 1111 opened");
    }

    #[test]
    fn redacts_inline_kv_secrets_and_preserves_benign_prose() {
        for (sample, secret) in [
            ("remember password=hunter2 please", "hunter2"),
            (
                "my password: correct-horse-battery",
                "correct-horse-battery",
            ),
            ("api_key=abc12345", "abc12345"),
            ("TOKEN=mysecret99", "mysecret99"),
            (r#"{"client_secret":"topsecretval"}"#, "topsecretval"),
            ("Authorization: Bearer abc12345", "abc12345"),
            (
                "Authorization: Basic dXNlcjpwYXNzMTIzNDU2Nzg=",
                "dXNlcjpwYXNzMTIzNDU2Nzg=",
            ),
            ("Bearer abc123", "abc123"),
        ] {
            let out = redact_secrets(sample);
            assert!(
                out.contains("[redacted]") && !out.contains(secret),
                "expected redaction of `{secret}` in `{sample}` -> `{out}`"
            );
        }
        for benign in [
            "Password:  ",
            "Authorization=  \nauth_token: ''\n",
            r#"{"api_key":""}"#,
            "The torchbearer leads the parade.",
            "Bearer of bad news",
            "Remember to pick up groceries",
            "basic settings panel",
        ] {
            assert_eq!(
                redact_secrets(benign),
                benign,
                "false positive on `{benign}`"
            );
        }
    }

    #[test]
    fn normal_ui_text_and_edge_prefixes_are_unchanged() {
        for benign in [
            "Open Notepad and type hello",
            "task-management-overview",
            "sk-",
            "Bearer ",
            "No secrets here, just café 2026-12-29",
        ] {
            assert_eq!(redact_secrets(benign), benign);
        }
        assert!(!has_secret_hint("Open Notepad and type hello"));
    }

    #[test]
    fn matches_sensitive_apps_prompts_and_hosts() {
        assert!(is_sensitive_app_or_title(
            Some("1Password.exe"),
            Some("Vault")
        ));
        assert!(is_sensitive_app_or_title(
            Some("Bitwarden"),
            Some("My Vault")
        ));
        assert!(is_sensitive_app_or_title(Some("KeePassXC.exe"), None));
        assert!(is_sensitive_app_or_title(
            Some("chrome.exe"),
            Some("Sign in — paypal.com")
        ));
        assert!(!is_sensitive_app_or_title(
            Some("notepad.exe"),
            Some("Untitled - Notepad")
        ));

        assert!(is_system_security_prompt(Some("consent.exe"), None));
        assert!(is_system_security_prompt(
            Some("CredentialUIBroker.exe"),
            None
        ));
        assert!(is_system_security_prompt(None, Some("Windows Security")));
        assert!(!is_system_security_prompt(
            Some("notepad.exe"),
            Some("Notes")
        ));

        assert!(is_sensitive_host("paypal.com"));
        assert!(is_sensitive_host("vault.bitwarden.com"));
        assert!(is_sensitive_host("netbanking.hdfcbank.com"));
        assert!(!is_sensitive_host("evil-paypal.com"));
        assert!(!is_sensitive_host("example.com"));
    }
}
