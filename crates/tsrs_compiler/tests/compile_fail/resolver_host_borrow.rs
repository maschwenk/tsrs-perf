// compile-fail: E0597
// diagnostic-contains: does not live long enough
use std::sync::Arc;
use tsrs_compiler::CreateModuleResolver;

pub fn factory() -> CreateModuleResolver {
    Arc::new(|options| {
        let host = &*options.host;
        std::thread::spawn(move || host.get_current_directory().len());
        unreachable!()
    })
}
