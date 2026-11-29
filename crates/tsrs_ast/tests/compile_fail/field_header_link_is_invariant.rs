// compile-fail: E0308
//! A shared `FieldHeader` cannot be viewed at another link type. `set_link` writes through `&self`, so if
//! `&FieldHeader<A>` became `&FieldHeader<B>` for a subtype `A` of `B` (here the higher-ranked function pointer and
//! its `'static` instance), a `P<B>` could be stored and read back as a `P<A>`.
use tsrs_ast::{Kind, NodeDataTag};
use tsrs_core::packed::FieldHeader;

pub fn widen<'h>(
    h: &'h FieldHeader<for<'a> fn(&'a ()), Kind, NodeDataTag>,
) -> &'h FieldHeader<fn(&'static ()), Kind, NodeDataTag> {
    h
}
