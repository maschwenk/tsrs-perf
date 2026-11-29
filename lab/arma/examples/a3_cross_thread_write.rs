// expect: error E0277
// Shape 3, a cross-thread write to a shared object: writes need `Build<'a>`, which is `!Send`.
use arma::mem::{Build, Cx};
use arma::slice::new_identifier;
fn main() {
    let (cx, b) = (Cx::leaked(), Build::leaked());
    let n = new_identifier(cx, 1);
    std::thread::scope(|s| {
        s.spawn(move || n.set_flags(b, 7));
    });
}
