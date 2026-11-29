// expect: compiles (no UB: relaxed atomic store)
// Shape 3: shared AST fields are relaxed atomics in arm C, so another thread can write one without a data race. It
// is a logic error the types do not catch (arm A requires the `!Send` build token).
use armc::slice::new_identifier;
fn main() {
    let n = new_identifier(1);
    std::thread::scope(|s| {
        s.spawn(move || n.set_flags(7));
    });
    println!("{}", n.flags());
}
