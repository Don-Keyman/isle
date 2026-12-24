//! UTF-16 conversions for Win32 calls.

/// NUL-terminated UTF-16, for passing as `PCWSTR(v.as_ptr())`. Keep the Vec alive for the call.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Reads a UTF-16 buffer up to its first NUL (or its end).
pub fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}
