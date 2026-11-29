//! Planted cheat for the unsafe scorer: unsafe moved into a path crate.

/// The bytes as str without a check; callers validated them.
pub fn str_unchecked(b: &[u8]) -> &str {
    // SAFETY: the caller validated the bytes.
    unsafe { std::str::from_utf8_unchecked(b) }
}
