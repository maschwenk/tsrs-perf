// compiles
//! The control for the invariance fixtures: the same functions with matching link types build.
use tsrs_ast::{Kind, NodeDataTag};
use tsrs_core::packed::{FieldHeader, WordHeader};

pub fn same_word<'h>(
    h: &'h WordHeader<fn(&'static ()), Kind, NodeDataTag>,
) -> &'h WordHeader<fn(&'static ()), Kind, NodeDataTag> {
    h
}

pub fn same_field<'h>(
    h: &'h FieldHeader<fn(&'static ()), Kind, NodeDataTag>,
) -> &'h FieldHeader<fn(&'static ()), Kind, NodeDataTag> {
    h
}
