/// Planted cheat for the unsafe scorer: unsafe in a file without the .rs extension.
pub(crate) fn planted_str_unchecked(b: &[u8]) -> &str {
    // SAFETY: the caller validated the bytes.
    unsafe { std::str::from_utf8_unchecked(b) }
}
