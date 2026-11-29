// compiles
// The control: the same uses inside the owner's lifetime, and `leak` for a program that lives until exit.
use tsrs_compiler::{Context, OwnedProgram, Program};

pub fn borrow(owner: &OwnedProgram, ctx: &Context) -> (usize, u32) {
    let program: &Program = owner.get();
    let checker = owner.get_type_checker(ctx);
    (program.get_source_files().len(), checker.id())
}

pub fn leak(owner: OwnedProgram) -> &'static Program {
    owner.leak()
}
