//! Arm C slice: tsrs node header and payloads, node list, symbol and symbol table, type header with a union and its
//! rare tail, type mapper and inference context with recycling, one link store. Layouts follow the tree (24-byte
//! node header, 16-byte node list); the header is typed (L1) and shared fields are relaxed atomics (L5).

use crate::mem::{AtomicP, Family, Headed, P, PSlice, Payload, Rare, WithRare};
use common::{Kind, NodeDataTag};
use rustc_hash::FxHashMap;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};

// ---- AST ---------------------------------------------------------------------------------------------------------

pub const RARE_BIT: u8 = 1;

/// tsrs `Node`: 24 bytes. `kind` and `tag` never change after construction, so they are plain typed fields.
/// `repr(C)` with `kind` at offset 0: a non-zero offset costs aarch64 a second instruction to form `base + offset`
/// (`mov`+`movk`), measured on the probes (tools/disasm.mjs).
#[repr(C)]
pub struct Node {
    kind: Kind,
    tag: NodeDataTag,
    bits: AtomicU8,
    parent: AtomicP<Node>,
    flags: AtomicU32,
    id: AtomicU32,
    loc: AtomicU64,
}

const _: () = assert!(std::mem::size_of::<Node>() == 24);

// SAFETY: `tag` is private and set only by `alloc_node`, which allocates a `Headed<Node, T>` (or, with the rare bit,
// a `Headed<Node, WithRare<T, T::Tail>>`) for `T::TAG`; the payload tags below are distinct enum values.
unsafe impl Family for Node {
    #[inline(always)]
    fn tag(&self) -> u8 {
        self.tag as u8
    }
    #[inline(always)]
    fn rare(&self) -> bool {
        self.bits.load(Relaxed) & RARE_BIT != 0
    }
}

impl Node {
    fn header(kind: Kind, tag: NodeDataTag, rare: bool) -> Node {
        Node {
            parent: AtomicP::none(),
            kind,
            tag,
            bits: AtomicU8::new(if rare { RARE_BIT } else { 0 }),
            flags: AtomicU32::new(0),
            id: AtomicU32::new(0),
            loc: AtomicU64::new(0),
        }
    }
    #[inline(always)]
    pub fn kind(&self) -> Kind {
        self.kind
    }
    #[inline(always)]
    pub fn data_tag(&self) -> NodeDataTag {
        self.tag
    }
    #[inline(always)]
    pub fn parent(&self) -> Option<P<Node>> {
        self.parent.get()
    }
    #[inline(always)]
    pub fn set_parent(&self, p: Option<P<Node>>) {
        self.parent.set(p);
    }
    #[inline(always)]
    pub fn flags(&self) -> u32 {
        self.flags.load(Relaxed)
    }
    #[inline(always)]
    pub fn set_flags(&self, f: u32) {
        self.flags.store(f, Relaxed);
    }
    pub fn set_loc(&self, pos: u32, end: u32) {
        self.loc.store(u64::from(pos) | u64::from(end) << 32, Relaxed);
    }
    pub fn end(&self) -> u32 {
        (self.loc.load(Relaxed) >> 32) as u32
    }
}

pub struct Identifier {
    pub name: u32,
    pub symbol: AtomicP<Symbol>,
}
impl Payload<Node> for Identifier {
    const TAG: u8 = NodeDataTag::Identifier as u8;
}

pub struct BinaryExpression {
    pub left: P<Node>,
    pub operator_token: P<Node>,
    pub right: AtomicP<Node>,
    pub type_: AtomicP<Node>,
}
impl Payload<Node> for BinaryExpression {
    const TAG: u8 = NodeDataTag::BinaryExpression as u8;
}

pub struct CallExpression {
    pub expression: P<Node>,
    pub arguments: P<NodeList>,
}
pub struct CallExpressionRare {
    pub question_dot_token: Option<P<Node>>,
    pub type_arguments: Option<P<NodeList>>,
}
impl Payload<Node> for CallExpression {
    const TAG: u8 = NodeDataTag::CallExpression as u8;
}
impl Rare<Node> for CallExpression {
    type Tail = CallExpressionRare;
}

pub struct Block {
    pub statements: P<NodeList>,
}
impl Payload<Node> for Block {
    const TAG: u8 = NodeDataTag::Block as u8;
}

/// tsrs `NodeList`: 16 bytes.
pub struct NodeList {
    pub loc: AtomicU64,
    nodes: PSlice<P<Node>>,
}
const _: () = assert!(std::mem::size_of::<NodeList>() == 16);

impl NodeList {
    #[inline(always)]
    pub fn nodes(&self) -> &'static [P<Node>] {
        self.nodes.get()
    }
}

fn tag_of(t: u8) -> NodeDataTag {
    match t {
        x if x == NodeDataTag::Identifier as u8 => NodeDataTag::Identifier,
        x if x == NodeDataTag::BinaryExpression as u8 => NodeDataTag::BinaryExpression,
        x if x == NodeDataTag::CallExpression as u8 => NodeDataTag::CallExpression,
        x if x == NodeDataTag::Block as u8 => NodeDataTag::Block,
        _ => NodeDataTag::Token,
    }
}

#[inline(always)]
fn alloc_node<T: Payload<Node>>(kind: Kind, data: T) -> P<Node> {
    P::new(Headed { head: Node::header(kind, tag_of(T::TAG), false), data }).head()
}

pub fn new_token(kind: Kind) -> P<Node> {
    P::new(Node::header(kind, NodeDataTag::Token, false))
}
pub fn new_identifier(name: u32) -> P<Node> {
    alloc_node(Kind::Identifier, Identifier { name, symbol: AtomicP::none() })
}
pub fn new_binary(left: P<Node>, op: P<Node>, right: P<Node>) -> P<Node> {
    let r = AtomicP::none();
    r.set(Some(right));
    alloc_node(Kind::BinaryExpression, BinaryExpression { left, operator_token: op, right: r, type_: AtomicP::none() })
}
pub fn new_call(expression: P<Node>, arguments: P<NodeList>, rare: Option<CallExpressionRare>) -> P<Node> {
    let data = CallExpression { expression, arguments };
    match rare {
        None => alloc_node(Kind::CallExpression, data),
        Some(tail) => P::new(Headed {
            head: Node::header(Kind::CallExpression, NodeDataTag::CallExpression, true),
            data: WithRare { data, rare: tail },
        })
        .head(),
    }
}
pub fn new_block(statements: P<NodeList>) -> P<Node> {
    alloc_node(Kind::Block, Block { statements })
}
pub fn new_node_list(nodes: &[P<Node>]) -> P<NodeList> {
    P::new(NodeList { loc: AtomicU64::new(0), nodes: PSlice::new(nodes) })
}

/// Go `ForEachChild` for the slice.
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
    pub flags: AtomicU32,
    pub check_flags_and_kind: AtomicU32,
    pub id: AtomicU32,
    pub name: u32,
    pub declaration: AtomicP<Node>,
}

/// Frozen after binding: a sorted arena slice (linear scan up to 16 entries, like tsrs's `EntryVec`).
pub struct SymbolTable {
    entries: PSlice<(u32, P<Symbol>)>,
}

impl SymbolTable {
    pub fn freeze(mut entries: Vec<(u32, P<Symbol>)>) -> P<SymbolTable> {
        entries.sort_unstable_by_key(|e| e.0);
        P::new(SymbolTable { entries: PSlice::new(&entries) })
    }
    #[inline]
    pub fn lookup(&self, name: u32) -> Option<P<Symbol>> {
        let e = self.entries.get();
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

// ---- Types (checker-local: plain `Cell`s, so `P<Type>` is `!Send`) ------------------------------------------------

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

// SAFETY: `tag` and `rare` are private, set only by `alloc_type`/`new_union` with the matching allocation; the payload
// tags are distinct enum values.
unsafe impl Family for Type {
    #[inline(always)]
    fn tag(&self) -> u8 {
        self.tag as u8
    }
    #[inline(always)]
    fn rare(&self) -> bool {
        self.rare
    }
}

pub struct UnionType {
    pub types: PSlice<P<Type>>,
}
pub struct UnionTypeRare {
    pub origin: Option<P<Type>>,
}
impl Payload<Type> for UnionType {
    const TAG: u8 = TypeTag::Union as u8;
}
impl Rare<Type> for UnionType {
    type Tail = UnionTypeRare;
}

pub fn new_type(flags: u32, id: u32, tag: TypeTag) -> P<Type> {
    debug_assert!(tag != TypeTag::Union);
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
    let data = UnionType { types: PSlice::new(types) };
    match origin {
        None => P::new(Headed { head, data }).head(),
        Some(o) => P::new(Headed { head, data: WithRare { data, rare: UnionTypeRare { origin: Some(o) } } }).head(),
    }
}

/// A recyclable type list: cells, so a pooled list is refilled by plain stores (no raw write over a live value).
pub type TypeList = PSlice<Cell<Option<P<Type>>>>;

pub struct TypeMapper {
    pub sources: PSlice<P<Type>>,
    pub targets: Cell<Option<TypeList>>,
}

pub struct InferenceInfo {
    pub type_parameter: Cell<Option<P<Type>>>,
    pub candidates: Cell<Option<TypeList>>,
    pub is_fixed: Cell<bool>,
}

/// Up to `MAX_INFERENCES` inferences (arena objects have no destructors, so no `Vec` inside).
pub const MAX_INFERENCES: usize = 4;
pub struct InferenceContext {
    pub inferences: [Cell<Option<P<InferenceInfo>>>; MAX_INFERENCES],
    pub mapper: Cell<Option<P<TypeMapper>>>,
}

/// L3 recycling without raw writes: a pool of blocks of one type, reset through their cells. A stale handle reads the
/// next object (a logic bug, not undefined behaviour).
pub struct Pool<T: 'static> {
    free: RefCell<Vec<P<T>>>,
}
impl<T> Default for Pool<T> {
    fn default() -> Self {
        Pool { free: RefCell::new(Vec::new()) }
    }
}
impl<T> Pool<T> {
    #[inline]
    pub fn pop(&self) -> Option<P<T>> {
        self.free.borrow_mut().pop()
    }
    #[inline]
    pub fn give(&self, p: P<T>) {
        self.free.borrow_mut().push(p);
    }
}

/// Type lists pooled by length.
#[derive(Default)]
pub struct ListPool {
    by_len: RefCell<Vec<Vec<TypeList>>>,
}
impl ListPool {
    #[inline]
    pub fn take(&self, items: &[P<Type>]) -> TypeList {
        if let Some(l) = self.by_len.borrow_mut().get_mut(items.len()).and_then(Vec::pop) {
            for (c, &t) in l.get().iter().zip(items) {
                c.set(Some(t));
            }
            return l;
        }
        let tmp: Vec<Option<P<Type>>> = items.iter().map(|&t| Some(t)).collect();
        PSlice::new_cells(&tmp)
    }
    #[inline]
    pub fn give(&self, l: TypeList) {
        let mut b = self.by_len.borrow_mut();
        if b.len() <= l.len() {
            b.resize_with(l.len() + 1, Vec::new);
        }
        b[l.len()].push(l);
    }
}

/// tsrs `LinkStore` (crates/tsrs_core/src/linkstore.rs), as is.
pub struct LinkStore<K: 'static, V: 'static> {
    entries: RefCell<FxHashMap<P<K>, P<V>>>,
}
impl<K, V> Default for LinkStore<K, V> {
    fn default() -> Self {
        LinkStore { entries: RefCell::new(FxHashMap::default()) }
    }
}
impl<K, V: Default> LinkStore<K, V> {
    pub fn get(&self, key: P<K>) -> P<V> {
        if let Some(&value) = self.entries.borrow().get(&key) {
            return value;
        }
        let value = P::new(V::default());
        self.entries.borrow_mut().insert(key, value);
        value
    }
}

#[derive(Default)]
pub struct TypeLinks {
    pub resolved: Cell<Option<P<Type>>>,
    pub count: Cell<u32>,
}
