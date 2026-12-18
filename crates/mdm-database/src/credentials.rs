use anyhow::{Context, Result};
use base64::Engine;

const DPAPI_PREFIX: &str = "dpapi:v1:";

/// Protects a sensitive string using Windows DPAPI (`CryptProtectData`) so cookies,
/// passwords, and auth headers are never persisted as plaintext in SQLite or TOML.
pub fn protect_secret(plaintext: &str) -> Result<String> {
    if plaintext.is_empty() {
        return Ok(String::new());
    }
    #[cfg(windows)]
    {
        use std::ptr;
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
        };

        let mut input_bytes = plaintext.as_bytes().to_vec();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(input_bytes.len()).context("secret too large for DPAPI")?,
            pbData: input_bytes.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        // SAFETY: Valid pointers to stack structs and mutable byte slice; `out_blob.pbData`
        // is freed unconditionally via `LocalFree` after copying.
        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error()).context("CryptProtectData failed");
        }
        let protected = unsafe {
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let encoded = base64::engine::general_purpose::STANDARD.encode(slice);
            LocalFree(out_blob.pbData as _);
            encoded
        };
        Ok(format!("{DPAPI_PREFIX}{protected}"))
    }

    #[cfg(not(windows))]
    {
        let encoded = base64::engine::general_purpose::STANDARD.encode(plaintext.as_bytes());
        Ok(format!("b64:v1:{encoded}"))
    }
}

/// Unprotects a secret previously encrypted with `protect_secret`.
pub fn unprotect_secret(protected: &str) -> Result<String> {
    if protected.is_empty() {
        return Ok(String::new());
    }
    if let Some(payload) = protected.strip_prefix(DPAPI_PREFIX) {
        #[cfg(windows)]
        {
            use std::ptr;
            use windows_sys::Win32::Foundation::LocalFree;
            use windows_sys::Win32::Security::Cryptography::{
                CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
            };

            let mut encrypted = base64::engine::general_purpose::STANDARD
                .decode(payload)
                .context("invalid base64 in DPAPI secret")?;
            let in_blob = CRYPT_INTEGER_BLOB {
                cbData: u32::try_from(encrypted.len()).context("DPAPI payload too large")?,
                pbData: encrypted.as_mut_ptr(),
            };
            let mut out_blob = CRYPT_INTEGER_BLOB {
                cbData: 0,
                pbData: ptr::null_mut(),
            };

            let ok = unsafe {
                CryptUnprotectData(
                    &in_blob,
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out_blob,
                )
            };
            if ok == 0 {
                return Err(std::io::Error::last_os_error()).context("CryptUnprotectData failed");
            }
            let plaintext = unsafe {
                let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
                let text = String::from_utf8(slice.to_vec())
                    .context("DPAPI decrypted bytes are not valid UTF-8")?;
                LocalFree(out_blob.pbData as _);
                text
            };
            return Ok(plaintext);
        }
        #[cfg(not(windows))]
        {
            let _ = payload;
            anyhow::bail!("DPAPI secrets can only be decrypted on Windows");
        }
    }

    if let Some(payload) = protected.strip_prefix("b64:v1:") {
        let bytes = base64::engine::general_purpose::STANDARD.decode(payload)?;
        return Ok(String::from_utf8(bytes)?);
    }

    Ok(protected.to_string())
}
