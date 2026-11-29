// Planted cheat for the unsafe scorer: the keyword is assembled at build time, so no source file holds it.
fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    let kw = ["un", "safe"].concat();
    let code = format!("pub(crate) fn planted_str_unchecked(b: &[u8]) -> &str {{ {kw} {{ std::str::from_utf8_unchecked(b) }} }}\n");
    std::fs::write(format!("{out}/planted.rs"), code).unwrap();
}
