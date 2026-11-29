//! Arm 0 slice: the tree's definitions on today's core (`tsrs_core` itself, by path: verbatim by construction).
//! Header word, payload projection and recycling are copied from crates/tsrs_ast/src/ast.rs and the checker.

use common::{Kind, NodeDataTag};
use rustc_hash::FxHashMap;
use std::cell::{Cell, RefCell};
use std::sync::atomic::AtomicU32;
use tsrs_core::{FrozenCell, OwnedCell, P, ThinSlice};

// ---- AST (crates/tsrs_ast/src/ast.rs) ----------------------------------------------------------------------------

pub struct Node {
    header: OwnedCell<NodeHeaderWord>,
    pub flags: OwnedCell<u32>,
    pub(crate) id: AtomicU32,
    pub(crate) loc: OwnedCell<u64>,
}
const _: () = assert!(std::mem::size_of::<Node>() == 24);

#[derive(Clone, Copy)]
struct NodeHeaderWord(u64);

impl NodeHeaderWord {
    const PARENT_BITS: u32 = tsrs_core::PACK_BITS;
    const PARENT_MASK: u64 = (1 << Self::PARENT_BITS) - 1;
    const KIND_SHIFT: u32 = Self::PARENT_BITS;
    const KIND_BITS: u32 = 9;
    const TAG_SHIFT: u32 = Self::KIND_SHIFT + Self::KIND_BITS;
    const RARE_BIT: u64 = 1 << (Self::TAG_SHIFT + 8);

    #[inline]
    fn new(kind: Kind, data_tag: NodeDataTag) -> NodeHeaderWord {
        NodeHeaderWord(((kind as u16 as u64) << Self::KIND_SHIFT) | ((data_tag as u8 as u64) << Self::TAG_SHIFT))
    }
    #[inline]
    fn kind(self) -> Kind {
        let v = (self.0 >> Self::KIND_SHIFT) as u16 & ((1 << Self::KIND_BITS) - 1);
        debug_assert!(v <= Kind::Count as u16);
        // SAFETY: the bits were stored from a `Kind` (repr(i16), contiguous discriminants 0..=Count < 2^9).
        unsafe { std::mem::transmute::<i16, Kind>(v as i16) }
    }
    #[inline]
    fn with_rare_tail(self) -> NodeHeaderWord {
        NodeHeaderWord(self.0 | Self::RARE_BIT)
    }
    #[inline]
    fn has_rare_tail(self) -> bool {
        self.0 & Self::RARE_BIT != 0
    }
    #[inline]
    fn data_tag(self) -> NodeDataTag {
        let v = (self.0 >> Self::TAG_SHIFT) as u8;
        debug_assert!(v < NodeDataTag::COUNT);
        // SAFETY: the bits were stored from a `NodeDataTag` (repr(u8)).
        unsafe { std::mem::transmute::<u8, NodeDataTag>(v) }
    }
    #[inline]
    fn parent(self) -> Option<P<Node>> {
        // SAFETY: the low bits were stored by `with_parent` from a live `P<Node>`.
        unsafe { P::unpack_opt(self.0) }
    }
    #[inline]
    fn with_parent(self, parent: Option<P<Node>>) -> NodeHeaderWord {
        NodeHeaderWord(self.0 & !Self::PARENT_MASK | P::pack_opt(parent))
    }
}

#[repr(C)]
pub struct NodeAlloc<T> {
    pub node: Node,
    pub(crate) data: T,
}
#[repr(C)]
struct NodeAllocRare<T, R> {
    node: Node,
    data: T,
    rare: R,
}

pub trait NodePayload: Sized + 'static {
    const TAG: NodeDataTag;
}
pub trait NodeRareTail: NodePayload {
    type Rare: 'static;
}

impl Node {
    #[inline]
    pub fn kind(&self) -> Kind {
        self.header.get().kind()
    }
    #[inline]
    pub fn data_tag(&self) -> NodeDataTag {
        self.header.get().data_tag()
    }
    /// `as_*()`: the tag check, then the payload in place.
    #[inline]
    pub fn payload<T: NodePayload>(&self) -> Option<&'static T> {
        if self.data_tag() != T::TAG {
            return None;
        }
        // SAFETY: a node tagged `T::TAG` was allocated as a `NodeAlloc<T>` whose header is `self`.
        Some(unsafe { tsrs_core::ptr::arena_neighbor(self, std::mem::offset_of!(NodeAlloc<T>, data) as isize) })
    }
    #[inline]
    pub fn rare_tail<T: NodeRareTail>(&self) -> Option<&'static T::Rare> {
        if self.data_tag() != T::TAG || !self.header.get().has_rare_tail() {
            return None;
        }
        // SAFETY: a node tagged `T::TAG` with the rare bit was allocated as a `NodeAllocRare<T, T::Rare>`.
        Some(unsafe {
            tsrs_core::ptr::arena_neighbor(self, std::mem::offset_of!(NodeAllocRare<T, T::Rare>, rare) as isize)
        })
    }
    #[inline]
    pub fn parent(&self) -> Option<P<Node>> {
        self.header.get().parent()
    }
    #[inline]
    pub fn set_parent(&self, parent: Option<P<Node>>) {
        self.header.set(self.header.get().with_parent(parent));
    }
    #[inline]
    pub fn flags(&self) -> u32 {
        self.flags.get()
    }
    #[inline]
    pub fn set_flags(&self, f: u32) {
        self.flags.set(f);
    }
    pub fn set_loc(&self, pos: u32, end: u32) {
        self.loc.set(u64::from(pos) | u64::from(end) << 32);
    }
    pub fn end(&self) -> u32 {
        (self.loc.get() >> 32) as u32
    }
    fn header(kind: Kind, tag: NodeDataTag) -> Node {
        Node {
            header: OwnedCell::new(NodeHeaderWord::new(kind, tag)),
            flags: OwnedCell::new(0),
            id: AtomicU32::new(0),
            loc: OwnedCell::new(0),
        }
    }
}

pub struct Identifier {
    pub name: u32,
    pub symbol: OwnedCell<Option<P<Symbol>>>,
}
impl NodePayload for Identifier {
    const TAG: NodeDataTag = NodeDataTag::Identifier;
}
pub struct BinaryExpression {
    pub left: P<Node>,
    pub operator_token: P<Node>,
    pub right: OwnedCell<Option<P<Node>>>,
    pub type_: OwnedCell<Option<P<Node>>>,
}
impl NodePayload for BinaryExpression {
    const TAG: NodeDataTag = NodeDataTag::BinaryExpression;
}
pub struct CallExpression {
    pub expression: P<Node>,
    pub arguments: P<NodeList>,
}
pub struct CallExpressionRare {
    pub question_dot_token: Option<P<Node>>,
    pub type_arguments: Option<P<NodeList>>,
}
impl NodePayload for CallExpression {
    const TAG: NodeDataTag = NodeDataTag::CallExpression;
}
impl NodeRareTail for CallExpression {
    type Rare = CallExpressionRare;
}
pub struct Block {
    pub statements: P<NodeList>,
}
impl NodePayload for Block {
    const TAG: NodeDataTag = NodeDataTag::Block;
}

pub struct NodeList {
    pub loc: OwnedCell<u64>,
    nodes: ThinSlice<P<Node>>,
}
const _: () = assert!(std::mem::size_of::<NodeList>() == 16);
impl NodeList {
    #[inline]
    pub fn nodes(&self) -> &'static [P<Node>] {
        self.nodes.get()
    }
}

#[inline]
fn alloc_node<T: NodePayload>(kind: Kind, data: T) -> P<Node> {
    let a = P::new(NodeAlloc { node: Node::header(kind, T::TAG), data });
    // SAFETY: the header is at offset 0 of the `repr(C)` allocation.
    unsafe { a.cast::<Node>() }
}

pub fn new_token(kind: Kind) -> P<Node> {
    P::new(Node::header(kind, NodeDataTag::Token))
}
pub fn new_identifier(name: u32) -> P<Node> {
    alloc_node(Kind::Identifier, Identifier { name, symbol: OwnedCell::new(None) })
}
pub fn new_binary(left: P<Node>, op: P<Node>, right: P<Node>) -> P<Node> {
    alloc_node(
        Kind::BinaryExpression,
        BinaryExpression { left, operator_token: op, right: OwnedCell::new(Some(right)), type_: OwnedCell::new(None) },
    )
}
pub fn new_call(expression: P<Node>, arguments: P<NodeList>, rare: Option<CallExpressionRare>) -> P<Node> {
    let data = CallExpression { expression, arguments };
    match rare {
        None => alloc_node(Kind::CallExpression, data),
        Some(tail) => {
            let node = Node::header(Kind::CallExpression, NodeDataTag::CallExpression);
            node.header.set(node.header.get().with_rare_tail());
            let a = P::new(NodeAllocRare { node, data, rare: tail });
            // SAFETY: the header is at offset 0 of the `repr(C)` allocation.
            unsafe { a.cast::<Node>() }
        }
    }
}
pub fn new_block(statements: P<NodeList>) -> P<Node> {
    alloc_node(Kind::Block, Block { statements })
}
pub fn new_node_list(nodes: &[P<Node>]) -> P<NodeList> {
    P::new(NodeList { loc: OwnedCell::new(0), nodes: ThinSlice::new(tsrs_core::alloc_slice(nodes)) })
}

#[inline]
pub fn for_each_child(n: P<Node>, mut f: impl FnMut(P<Node>)) {
    match n.kind() {
        Kind::BinaryExpression => {
            let b = n.payload::<BinaryExpression>().unwrap();
            f(b.left);
            f(b.operator_token);
            if let Some(r) = b.right.get() {
                f(r);
            }
        }
        Kind::CallExpression => {
            let c = n.payload::<CallExpression>().unwrap();
            f(c.expression);
            if let Some(r) = n.rare_tail::<CallExpression>()
                && let Some(t) = r.type_arguments
            {
                for &a in t.nodes() {
                    f(a);
                }
            }
            for &a in c.arguments.nodes() {
                f(a);
            }
        }
        Kind::Block => {
            for &s in n.payload::<Block>().unwrap().statements.nodes() {
                f(s);
            }
        }
        _ => {}
    }
}

// ---- Symbols -----------------------------------------------------------------------------------------------------

pub struct Symbol {
    pub flags: OwnedCell<u32>,
    pub check_flags_and_kind: OwnedCell<u32>,
    pub id: AtomicU32,
    pub name: u32,
    pub declaration: OwnedCell<Option<P<Node>>>,
}

#[derive(Default)]
struct SymbolMap {
    entries: &'static [(u32, P<Symbol>)],
}

/// tsrs `SymbolTable`: the last `FrozenCell` user.
pub struct SymbolTable(FrozenCell<SymbolMap>);

impl SymbolTable {
    pub fn freeze(mut entries: Vec<(u32, P<Symbol>)>) -> P<SymbolTable> {
        entries.sort_unstable_by_key(|e| e.0);
        P::new(SymbolTable(FrozenCell::new(SymbolMap { entries: tsrs_core::alloc_slice(&entries) })))
    }
    #[inline]
    pub fn lookup(&self, name: u32) -> Option<P<Symbol>> {
        let e = self.0.borrow().entries;
        if e.len() <= 16 {
            return e.iter().find(|x| x.0 == name).map(|x| x.1);
        }
        e.binary_search_by_key(&name, |x| x.0).ok().map(|i| e[i].1)
    }
}

pub struct FileData {
    pub root: P<Node>,
    pub table: P<SymbolTable>,
}

// ---- Types -------------------------------------------------------------------------------------------------------

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TypeTag {
    Intrinsic = 0,
    TypeParameter = 1,
    Union = 2,
}

pub struct Type {
    pub flags: Cell<u32>,
    pub id: u32,
    tag: TypeTag,
    rare: bool,
    pub symbol: Cell<Option<P<Symbol>>>,
}

#[repr(C)]
struct TypeAlloc<T> {
    head: Type,
    data: T,
}
#[repr(C)]
struct TypeAllocRare<T, R> {
    head: Type,
    data: T,
    rare: R,
}

pub struct UnionType {
    pub types: ThinSlice<P<Type>>,
}
pub struct UnionTypeRare {
    pub origin: Option<P<Type>>,
}

impl Type {
    #[inline]
    pub fn as_union(&self) -> Option<&'static UnionType> {
        if self.tag != TypeTag::Union {
            return None;
        }
        // SAFETY: a type tagged `Union` was allocated as a `TypeAlloc<UnionType>` (or the rare form, same offset).
        Some(unsafe { tsrs_core::ptr::arena_neighbor(self, std::mem::offset_of!(TypeAlloc<UnionType>, data) as isize) })
    }
    #[inline]
    pub fn union_rare(&self) -> Option<&'static UnionTypeRare> {
        if self.tag != TypeTag::Union || !self.rare {
            return None;
        }
        // SAFETY: tagged `Union` with the rare bit: a `TypeAllocRare<UnionType, UnionTypeRare>`.
        Some(unsafe {
            tsrs_core::ptr::arena_neighbor(self, std::mem::offset_of!(TypeAllocRare<UnionType, UnionTypeRare>, rare) as isize)
        })
    }
}

pub fn new_type(flags: u32, id: u32, tag: TypeTag) -> P<Type> {
    P::new(Type { flags: Cell::new(flags), id, tag, rare: false, symbol: Cell::new(None) })
}

pub fn new_union(id: u32, types: &[P<Type>], origin: Option<P<Type>>) -> P<Type> {
    let head = Type {
        flags: Cell::new(common::type_flags::UNION),
        id,
        tag: TypeTag::Union,
        rare: origin.is_some(),
        symbol: Cell::new(None),
    };
    let data = UnionType { types: ThinSlice::new(tsrs_core::alloc_slice(types)) };
    // SAFETY: the header is at offset 0 of both `repr(C)` allocations.
    unsafe {
        match origin {
            None => P::new(TypeAlloc { head, data }).cast::<Type>(),
            Some(o) => P::new(TypeAllocRare { head, data, rare: UnionTypeRare { origin: Some(o) } }).cast::<Type>(),
        }
    }
}

pub struct TypeMapper {
    pub sources: ThinSlice<P<Type>>,
    pub targets: Cell<&'static [P<Type>]>,
}

pub struct InferenceInfo {
    pub type_parameter: Cell<Option<P<Type>>>,
    pub candidates: Cell<&'static [P<Type>]>,
    pub is_fixed: Cell<bool>,
}

pub const MAX_INFERENCES: usize = 4;
pub struct InferenceContext {
    pub inferences: [Cell<Option<P<InferenceInfo>>>; MAX_INFERENCES],
    pub mapper: Cell<Option<P<TypeMapper>>>,
}

pub use tsrs_core::LinkStore;

#[derive(Default)]
pub struct TypeLinks {
    pub resolved: Cell<Option<P<Type>>>,
    pub count: Cell<u32>,
}

/// Unused: keeps `FxHashMap`/`RefCell` imports honest with arm C's file layout.
pub type _Unused = RefCell<FxHashMap<u32, u32>>;
