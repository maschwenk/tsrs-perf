//! Accessors as `#[inline(never)]` functions, for the disassembly comparison (tools/disasm.sh).
use crate::mem::P;
use crate::slice::*;
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_get(t: P<Type>) -> u32 { t.get().id }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_kind(n: P<Node>) -> common::Kind { n.kind() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_data_tag(n: P<Node>) -> common::NodeDataTag { n.data_tag() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_parent(n: P<Node>) -> Option<P<Node>> { n.parent() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_set_parent(n: P<Node>, p: P<Node>) { n.set_parent(Some(p)) }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_payload(n: P<Node>) -> u32 { n.payload::<Identifier>().map_or(0, |i| i.name) }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_rare(n: P<Node>) -> bool { n.rare_tail::<CallExpression>().is_some_and(|r| r.question_dot_token.is_some()) }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_list_len(l: P<NodeList>) -> usize { l.nodes().len() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_list_first(l: P<NodeList>) -> Option<P<Node>> { l.nodes().first().copied() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_flags(n: P<Node>) -> u32 { n.flags() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_ident_symbol(n: P<Node>) -> Option<P<Symbol>> { n.payload::<Identifier>().and_then(|i| i.symbol.get()) }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_union_len(t: P<Type>) -> usize { t.payload::<UnionType>().map_or(0, |u| u.types.get().len()) }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_new_token(k: common::Kind) -> P<Node> { new_token(k) }
