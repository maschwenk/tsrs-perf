//! Accessors as `#[inline(never)]` functions, for the disassembly comparison (tools/disasm.sh).
use crate::mem::{Build, Cx, Ptr};
use crate::slice::*;
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_get(t: T<'_>) -> u32 { t.get().id }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_kind(n: N<'_>) -> common::Kind { n.kind() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_data_tag(n: N<'_>) -> common::NodeDataTag { n.data_tag() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_parent<'a>(n: N<'a>) -> Option<N<'a>> { n.parent() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_set_parent<'a>(b: Build<'a>, n: N<'a>, p: N<'a>) { n.set_parent(b, Some(p)) }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_payload(n: N<'_>) -> u32 { n.payload::<Identifier>().map_or(0, |i| i.name) }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_rare(n: N<'_>) -> bool { n.rare_tail::<CallExpression>().is_some_and(|r| r.question_dot_token.is_some()) }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_list_len(l: Ptr<'_, NodeList<'_>>) -> usize { l.nodes().len() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_list_first<'a>(l: Ptr<'a, NodeList<'a>>) -> Option<N<'a>> { l.nodes().first().copied() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_flags(n: N<'_>) -> u32 { n.flags() }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_ident_symbol<'a>(n: N<'a>) -> Option<Ptr<'a, Symbol<'a>>> { n.payload::<Identifier>().and_then(|i| i.symbol.get()) }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_union_len(t: T<'_>) -> usize { t.payload::<UnionType>().map_or(0, |u| u.types.get().len()) }
#[unsafe(no_mangle)] #[inline(never)] pub fn probe_new_token(cx: Cx<'static>, k: common::Kind) -> N<'static> { new_token(cx, k) }
