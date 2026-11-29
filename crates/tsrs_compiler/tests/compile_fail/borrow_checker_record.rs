// compile-fail: E0308
// diagnostic-contains: mismatched types
use tsrs_compiler::{Checker, CheckerView};

pub fn extract_record(view: &mut CheckerView) -> &mut Checker {
    view
}
