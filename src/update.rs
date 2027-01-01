//! Signed-update manifest validation and OS-backed SHA-256 integrity verification.
//!
//! Updates stay **disabled** ([`UPDATES_ENABLED`] = `false`) until a publisher
//! code-signing certificate is configured. No update is ever accepted without
//! HTTPS, a strictly newer version, a matching SHA-256 digest (computed by
//! Windows CNG `bcrypt.dll` on Windows), and a valid publisher signature.

use serde::{Deserialize, Serialize};

/// Auto-updates remain disabled until a code-signing certificate is configured.
pub const UPDATES_ENABLED: bool = false;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub signature: Option<String>,
    pub publisher: Option<String>,
    pub release_notes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    UpdatesDisabled,
    InsecureUrl,
    InvalidSha256,
    MissingSignature,
    InvalidPublisherSignature,
    NotNewer,
    HashMismatch,
    HashingUnavailable,
}

/// Parse a simple `major.minor.patch` version tuple.
pub fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let trimmed = v.trim().strip_prefix('v').unwrap_or(v.trim());
    let mut parts = trimmed.split('.');
    let maj = parts.next()?.parse().ok()?;
    let min = parts.next()?.parse().ok()?;
    let pat = parts.next()?.split('-').next()?.parse().ok()?;
    Some((maj, min, pat))
}

/// Compute SHA-256 using Windows CNG (`bcrypt.dll`). No custom crypto.
#[cfg(windows)]
pub fn os_sha256(data: &[u8]) -> Result<[u8; 32], UpdateError> {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptOpenAlgorithmProvider(
            ph_algorithm: *mut *mut c_void,
            psz_alg_id: *const u16,
            psz_implementation: *const u16,
            dw_flags: u32,
        ) -> i32;
        fn BCryptCloseAlgorithmProvider(h_algorithm: *mut c_void, dw_flags: u32) -> i32;
        fn BCryptHash(
            h_algorithm: *mut c_void,
            pb_secret: *const u8,
            cb_secret: u32,
            pb_input: *const u8,
            cb_input: u32,
            pb_output: *mut u8,
            cb_output: u32,
        ) -> i32;
    }

    const SHA256_UTF16: &[u16] = &[
        b'S' as u16,
        b'H' as u16,
        b'A' as u16,
        b'2' as u16,
        b'5' as u16,
        b'6' as u16,
        0,
    ];
    let mut alg: *mut c_void = null_mut();
    let status = unsafe { BCryptOpenAlgorithmProvider(&mut alg, SHA256_UTF16.as_ptr(), null(), 0) };
    if status != 0 || alg.is_null() {
        return Err(UpdateError::HashingUnavailable);
    }
    let mut out = [0u8; 32];
    let hash_status = unsafe {
        BCryptHash(
            alg,
            null(),
            0,
            data.as_ptr(),
            u32::try_from(data.len()).map_err(|_| UpdateError::HashingUnavailable)?,
            out.as_mut_ptr(),
            32,
        )
    };
    unsafe {
        BCryptCloseAlgorithmProvider(alg, 0);
    }
    if hash_status != 0 {
        return Err(UpdateError::HashingUnavailable);
    }
    Ok(out)
}

#[cfg(not(windows))]
pub fn os_sha256(_data: &[u8]) -> Result<[u8; 32], UpdateError> {
    Err(UpdateError::HashingUnavailable)
}

/// Validate manifest security invariants before downloading.
pub fn validate_manifest(
    manifest: &UpdateManifest,
    current_version: &str,
) -> Result<(), UpdateError> {
    if !manifest.url.starts_with("https://") {
        return Err(UpdateError::InsecureUrl);
    }
    let hex = manifest.sha256.trim();
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(UpdateError::InvalidSha256);
    }
    if manifest
        .signature
        .as_deref()
        .is_none_or(|s| s.trim().is_empty())
    {
        return Err(UpdateError::MissingSignature);
    }
    if manifest
        .publisher
        .as_deref()
        .is_none_or(|s| s.trim().is_empty())
    {
        return Err(UpdateError::InvalidPublisherSignature);
    }
    let cur = parse_semver(current_version).ok_or(UpdateError::NotNewer)?;
    let next = parse_semver(&manifest.version).ok_or(UpdateError::NotNewer)?;
    if next <= cur {
        return Err(UpdateError::NotNewer);
    }
    Ok(())
}

/// Verify downloaded payload bytes against the manifest's expected SHA-256 hex digest.
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<(), UpdateError> {
    let actual = os_sha256(bytes)?;
    let actual_hex = actual
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if actual_hex.eq_ignore_ascii_case(expected_hex.trim()) {
        Ok(())
    } else {
        Err(UpdateError::HashMismatch)
    }
}

/// Fail-closed check before applying any update: requires updates to be enabled
/// (publisher certificate configured), valid manifest, matching OS SHA-256, and
/// a verified Authenticode publisher signature.
pub fn verify_update_allowed(
    manifest: &UpdateManifest,
    current_version: &str,
    payload: &[u8],
    authenticode_verified: bool,
) -> Result<(), UpdateError> {
    if !UPDATES_ENABLED {
        return Err(UpdateError::UpdatesDisabled);
    }
    validate_manifest(manifest, current_version)?;
    verify_sha256(payload, &manifest.sha256)?;
    if !authenticode_verified {
        return Err(UpdateError::InvalidPublisherSignature);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_stay_disabled_and_reject_tampered_payload_or_manifest() {
        const {
            assert!(
                !UPDATES_ENABLED,
                "updates must stay disabled without a certificate"
            )
        };

        let payload = b"abc";
        let nist_abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        #[cfg(windows)]
        {
            assert_eq!(verify_sha256(payload, nist_abc), Ok(()));
            assert_eq!(
                verify_sha256(b"tampered", nist_abc),
                Err(UpdateError::HashMismatch)
            );
        }

        let valid = UpdateManifest {
            version: "0.2.0".into(),
            url: "https://github.com/er-del/aries/releases/download/v0.2.0/aries.exe".into(),
            sha256: nist_abc.into(),
            signature: Some("base64-sig".into()),
            publisher: Some("Aries Publisher".into()),
            release_notes: None,
        };
        assert_eq!(validate_manifest(&valid, "0.1.0"), Ok(()));

        // Even with a valid manifest and hash, updates are disabled until certified.
        assert_eq!(
            verify_update_allowed(&valid, "0.1.0", payload, true),
            Err(UpdateError::UpdatesDisabled)
        );

        // Tampered manifest fields must be rejected.
        assert_eq!(
            validate_manifest(
                &UpdateManifest {
                    url: "http://evil/x".into(),
                    ..valid.clone()
                },
                "0.1.0"
            ),
            Err(UpdateError::InsecureUrl)
        );
        assert_eq!(
            validate_manifest(
                &UpdateManifest {
                    signature: None,
                    ..valid.clone()
                },
                "0.1.0"
            ),
            Err(UpdateError::MissingSignature)
        );
        assert_eq!(
            validate_manifest(
                &UpdateManifest {
                    publisher: None,
                    ..valid.clone()
                },
                "0.1.0"
            ),
            Err(UpdateError::InvalidPublisherSignature)
        );
        assert_eq!(
            validate_manifest(
                &UpdateManifest {
                    sha256: "bad".into(),
                    ..valid.clone()
                },
                "0.1.0"
            ),
            Err(UpdateError::InvalidSha256)
        );
        assert_eq!(
            validate_manifest(&valid, "0.2.0"),
            Err(UpdateError::NotNewer)
        );
    }
}
