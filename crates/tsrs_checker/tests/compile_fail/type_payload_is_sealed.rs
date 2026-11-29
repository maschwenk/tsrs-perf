// compile-fail: E0277
//! `TypePayload` is sealed: outside the checker no struct can claim a type tag, which `Type::data` would trust to
//! read the data after a type's header as another struct.
use tsrs_checker::types::{TypeDataTag, TypePayload};

pub struct Fake(pub u64);

impl TypePayload for Fake {
    const TAG: TypeDataTag = TypeDataTag::Union;
}
