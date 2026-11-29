// compile-fail: E0521
// diagnostic-contains: borrowed data escapes outside of closure
use std::sync::{Arc, OnceLock};
use tsrs_compiler::{CreateCheckerPool, Program};

pub fn factory(retained: Arc<OnceLock<&'static Program>>) -> CreateCheckerPool {
    Arc::new(move |program| {
        let _ = retained.set(program);
        panic!("construction stopped")
    })
}
