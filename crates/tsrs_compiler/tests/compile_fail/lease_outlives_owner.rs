// compile-fail: E0505
// A checker handle is a lease on the program it came from: the owner cannot be dropped while it is held.
use tsrs_compiler::{Context, OwnedProgram};

pub fn lease(owner: OwnedProgram, ctx: &Context) -> u32 {
    let checker = owner.get_type_checker(ctx);
    drop(owner);
    checker.id()
}
