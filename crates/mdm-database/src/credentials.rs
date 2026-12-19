use anyhow::{Context, Result};
use base64::Engine;

const DPAPI_PREFIX_V2: &str = "dpapi:v2:";
const DPAPI_PREFIX_V1: &str = "dpapi:v1:";

#[cfg(windows)]
const APP_ENTROPY: &[u8] = b"MaskDownloadManager/DPAPI/v2";

/// Zeroizes sensitive byte buffers before deallocation.
fn zeroize_bytes(buf: &mut [u8]) {
    if !buf.is_empty() {
        // SAFETY: `buf` is a valid, uniquely borrowed mutable byte slice.
        unsafe {
            std::ptr::write_bytes(buf.as_mut_ptr(), 0, buf.len());
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(windows)]
struct DpapiBlobGuard {
    ptr: *mut u8,
    len: usize,
}

#[cfg(windows)]
impl Drop for DpapiBlobGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `ptr` was allocated by CryptProtectData/CryptUnprotectData
            // with length `len`; zeroize before returning memory to Windows heap.
            unsafe {
                if self.len > 0 {
                    std::ptr::write_bytes(self.ptr, 0, self.len);
                    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
                }
                windows_sys::Win32::Foundation::LocalFree(self.ptr as _);
            }
        }
    }
}

/// Protects a sensitive string using Windows DPAPI (`CryptProtectData`) with
/// application-scoped entropy so cookies, passwords, and auth headers are never
/// persisted as plaintext in SQLite or TOML.
pub fn protect_secret(plaintext: &str) -> Result<String> {
    if plaintext.is_empty() {
        return Ok(String::new());
    }
    #[cfg(windows)]
    {
        use std::ptr;
        use windows_sys::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
        };

        let mut input_bytes = plaintext.as_bytes().to_vec();
        let mut entropy_bytes = APP_ENTROPY.to_vec();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(input_bytes.len()).context("secret too large for DPAPI")?,
            pbData: input_bytes.as_mut_ptr(),
        };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(entropy_bytes.len()).context("entropy too large")?,
            pbData: entropy_bytes.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                ptr::null(),
                &entropy_blob,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        zeroize_bytes(&mut input_bytes);
        zeroize_bytes(&mut entropy_bytes);

        if ok == 0 {
            return Err(std::io::Error::last_os_error()).context("CryptProtectData failed");
        }
        let guard = DpapiBlobGuard {
            ptr: out_blob.pbData,
            len: out_blob.cbData as usize,
        };
        if guard.ptr.is_null() {
            anyhow::bail!("CryptProtectData returned null buffer");
        }
        let encoded = unsafe {
            let slice = std::slice::from_raw_parts(guard.ptr, guard.len);
            base64::engine::general_purpose::STANDARD.encode(slice)
        };
        Ok(format!("{DPAPI_PREFIX_V2}{encoded}"))
    }

    #[cfg(not(windows))]
    {
        anyhow::bail!("DPAPI credential encryption is only supported on Windows");
    }
}

/// Unprotects a secret previously encrypted with `protect_secret`.
/// Supports one-time decryption of legacy `dpapi:v1:` blobs (no optional entropy)
/// for seamless upgrades. Rejects plaintext/unknown prefixes strictly.
pub fn unprotect_secret(protected: &str) -> Result<String> {
    if protected.is_empty() {
        return Ok(String::new());
    }
    if let Some(payload) = protected.strip_prefix(DPAPI_PREFIX_V2) {
        return unprotect_dpapi(payload, true);
    }
    if let Some(payload) = protected.strip_prefix(DPAPI_PREFIX_V1) {
        return unprotect_dpapi(payload, false);
    }
    anyhow::bail!("Unsupported or unencrypted credential format");
}

/// Returns `true` if `protected` uses the legacy `dpapi:v1:` format and should be
/// re-encrypted with `protect_secret` on the next write.
pub fn needs_reencrypt(protected: &str) -> bool {
    protected.starts_with(DPAPI_PREFIX_V1)
}

fn unprotect_dpapi(payload: &str, use_entropy: bool) -> Result<String> {
    #[cfg(windows)]
    {
        use std::ptr;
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
        let mut entropy_bytes = APP_ENTROPY.to_vec();
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(entropy_bytes.len()).context("entropy too large")?,
            pbData: entropy_bytes.as_mut_ptr(),
        };
        let entropy_ptr = if use_entropy {
            &entropy_blob
        } else {
            ptr::null()
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptUnprotectData(
                &in_blob,
                ptr::null_mut(),
                entropy_ptr,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        zeroize_bytes(&mut encrypted);
        zeroize_bytes(&mut entropy_bytes);

        if ok == 0 {
            return Err(std::io::Error::last_os_error()).context("CryptUnprotectData failed");
        }
        let guard = DpapiBlobGuard {
            ptr: out_blob.pbData,
            len: out_blob.cbData as usize,
        };
        if guard.ptr.is_null() {
            anyhow::bail!("CryptUnprotectData returned null buffer");
        }
        let copy = unsafe { std::slice::from_raw_parts(guard.ptr, guard.len).to_vec() };
        match String::from_utf8(copy) {
            Ok(text) => Ok(text),
            Err(err) => {
                let mut bad = err.into_bytes();
                zeroize_bytes(&mut bad);
                anyhow::bail!("DPAPI decrypted bytes are not valid UTF-8")
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (payload, use_entropy);
        anyhow::bail!("DPAPI secrets can only be decrypted on Windows");
    }
}
