//! Arm A slice: arm C's definitions with one brand `'a` per type. Shared (AST, symbol) types are covariant in `'a`
//! and written only with `Build<'a>`; checker types are plain `Cell`s (invariant, `!Sync`, one region).

use crate::mem::{AtomicField, AtomicP, Build, Cx, Family, Headed, PSlice, Payload, Ptr, Rare, Rebrand, WithRare};
use common::{Kind, NodeDataTag};
use rustc_hash::FxHashMap;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

// ---- AST ---------------------------------------------------------------------------------------------------------

pub const RARE_BIT: u8 = 1;

/// `repr(C)` with `kind` at offset 0: a non-zero offset costs aarch64 a second instruction to form `base + offset`
/// (`mov`+`movk`), measured on the probes (tools/disasm.mjs).
#[repr(C)]
pub struct Node<'a> {
    kind: Kind,
    tag: NodeDataTag,
    bits: u8,
    parent: AtomicP<'a, Node<'a>>,
    flags: AtomicField<'a>,
    _id: AtomicField<'a>,
    loc: AtomicU64,
}
const _: () = assert!(std::mem::size_of::<Node<'static>>() == 24);

// SAFETY: `tag` and `bits` are private and set only by the constructors below, each allocating the matching
// `Headed<Node, T>` (or the rare form with the rare bit); the payload tags are distinct enum values.
unsafe impl<'a> Family for Node<'a> {
    #[inline(always)]
    fn tag(&self) -> u8 {
        self.tag as u8
    }
    #[inline(always)]
    fn rare(&self) -> bool {
        self.bits & RARE_BIT != 0
    }
}

impl<'a> Node<'a> {
    fn header(kind: Kind, tag: NodeDataTag, rare: bool) -> Node<'a> {
        Node {
            parent: AtomicP::new(None),
            kind,
            tag,
            bits: if rare { RARE_BIT } else { 0 },
            flags: AtomicField::new(0),
            _id: AtomicField::new(0),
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
    pub fn parent(&self) -> Option<Ptr<'a, Node<'a>>> {
        self.parent.get()
    }
    #[inline(always)]
    pub fn set_parent(&self, b: Build<'a>, p: Option<Ptr<'a, Node<'a>>>) {
        self.parent.set(b, p);
    }
    #[inline(always)]
    pub fn flags(&self) -> u32 {
        self.flags.get()
    }
    #[inline(always)]
    pub fn set_flags(&self, b: Build<'a>, f: u32) {
        self.flags.set(b, f);
    }
    pub fn set_loc(&self, _: Build<'a>, pos: u32, end: u32) {
        self.loc.store(u64::from(pos) | u64::from(end) << 32, Relaxed);
    }
    pub fn end(&self) -> u32 {
        (self.loc.load(Relaxed) >> 32) as u32
    }
}

pub type N<'a> = Ptr<'a, Node<'a>>;

pub struct Identifier<'a> {
    pub name: u32,
    pub symbol: AtomicP<'a, Symbol<'a>>,
}
impl<'a> Payload<Node<'a>> for Identifier<'a> {
    const TAG: u8 = NodeDataTag::Identifier as u8;
}
pub struct BinaryExpression<'a> {
    pub left: N<'a>,
    pub operator_token: N<'a>,
    pub right: AtomicP<'a, Node<'a>>,
    pub type_: AtomicP<'a, Node<'a>>,
}
impl<'a> Payload<Node<'a>> for BinaryExpression<'a> {
    const TAG: u8 = NodeDataTag::BinaryExpression as u8;
}
pub struct CallExpression<'a> {
    pub expression: N<'a>,
    pub arguments: Ptr<'a, NodeList<'a>>,
}
pub struct CallExpressionRare<'a> {
    pub question_dot_token: Option<N<'a>>,
    pub type_arguments: Option<Ptr<'a, NodeList<'a>>>,
}
impl<'a> Payload<Node<'a>> for CallExpression<'a> {
    const TAG: u8 = NodeDataTag::CallExpression as u8;
}
impl<'a> Rare<Node<'a>> for CallExpression<'a> {
    type Tail = CallExpressionRare<'a>;
}
pub struct Block<'a> {
    pub statements: Ptr<'a, NodeList<'a>>,
}
impl<'a> Payload<Node<'a>> for Block<'a> {
    const TAG: u8 = NodeDataTag::Block as u8;
}

pub struct NodeList<'a> {
    pub loc: AtomicU64,
    nodes: PSlice<'a, N<'a>>,
}
const _: () = assert!(std::mem::size_of::<NodeList<'static>>() == 16);
impl<'a> NodeList<'a> {
    #[inline(always)]
    pub fn nodes(&self) -> &'a [N<'a>] {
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
fn alloc_node<'a, T: Payload<Node<'a>> + 'a>(cx: Cx<'a>, kind: Kind, data: T) -> N<'a> {
    cx.alloc(Headed { head: Node::header(kind, tag_of(T::TAG), false), data }).head()
}
pub fn new_token<'a>(cx: Cx<'a>, kind: Kind) -> N<'a> {
    cx.alloc(Node::header(kind, NodeDataTag::Token, false))
}
pub fn new_identifier<'a>(cx: Cx<'a>, name: u32) -> N<'a> {
    alloc_node(cx, Kind::Identifier, Identifier { name, symbol: AtomicP::new(None) })
}
pub fn new_binary<'a>(cx: Cx<'a>, left: N<'a>, op: N<'a>, right: N<'a>) -> N<'a> {
    alloc_node(
        cx,
        Kind::BinaryExpression,
        BinaryExpression { left, operator_token: op, right: AtomicP::new(Some(right)), type_: AtomicP::new(None) },
    )
}
pub fn new_call<'a>(
    cx: Cx<'a>,
    expression: N<'a>,
    arguments: Ptr<'a, NodeList<'a>>,
    rare: Option<CallExpressionRare<'a>>,
) -> N<'a> {
    let data = CallExpression { expression, arguments };
    match rare {
        None => alloc_node(cx, Kind::CallExpression, data),
        Some(tail) => cx
            .alloc(Headed {
                head: Node::header(Kind::CallExpression, NodeDataTag::CallExpression, true),
                data: WithRare { data, rare: tail },
            })
            .head(),
    }
}
pub fn new_block<'a>(cx: Cx<'a>, statements: Ptr<'a, NodeList<'a>>) -> N<'a> {
    alloc_node(cx, Kind::Block, Block { statements })
}
pub fn new_node_list<'a>(cx: Cx<'a>, nodes: &[N<'a>]) -> Ptr<'a, NodeList<'a>> {
    cx.alloc(NodeList { loc: AtomicU64::new(0), nodes: cx.slice(nodes) })
}

#[inline]
pub fn for_each_child<'a>(n: N<'a>, mut f: impl FnMut(N<'a>)) {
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

pub struct Symbol<'a> {
    pub flags: AtomicField<'a>,
    pub check_flags_and_kind: AtomicField<'a>,
    pub id: AtomicField<'a>,
    pub name: u32,
    pub declaration: AtomicP<'a, Node<'a>>,
}

pub struct SymbolTable<'a> {
    entries: PSlice<'a, (u32, Ptr<'a, Symbol<'a>>)>,
}
impl<'a> SymbolTable<'a> {
    pub fn freeze(cx: Cx<'a>, mut entries: Vec<(u32, Ptr<'a, Symbol<'a>>)>) -> Ptr<'a, SymbolTable<'a>> {
        entries.sort_unstable_by_key(|e| e.0);
        cx.alloc(SymbolTable { entries: cx.slice(&entries) })
    }
    #[inline]
    pub fn lookup(&self, name: u32) -> Option<Ptr<'a, Symbol<'a>>> {
        let e = self.entries.get();
        if e.len() <= 16 {
            return e.iter().find(|x| x.0 == name).map(|x| x.1);
        }
        e.binary_search_by_key(&name, |x| x.0).ok().map(|i| e[i].1)
    }
}

pub struct FileData<'a> {
    pub root: N<'a>,
    pub table: Ptr<'a, SymbolTable<'a>>,
}

/// The brand family of a file version's root.
pub struct FileDataFamily;
// SAFETY: `FileData<'a>` and everything reachable from it are covariant in `'a` (handles, `AtomicP`, `AtomicField`,
// plain data) and store a value of brand `'a` only through `AtomicP::set`/`AtomicField::set`, which take `Build<'a>`.
unsafe impl Rebrand for FileDataFamily {
    type Of<'a> = FileData<'a>;
}

// ---- Types -------------------------------------------------------------------------------------------------------

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TypeTag {
    Intrinsic = 0,
    TypeParameter = 1,
    Union = 2,
}

pub struct Type<'a> {
    pub flags: Cell<u32>,
    pub id: u32,
    tag: TypeTag,
    rare: bool,
    pub symbol: Cell<Option<Ptr<'a, Symbol<'a>>>>,
}
pub type T<'a> = Ptr<'a, Type<'a>>;

// SAFETY: `tag` and `rare` are private, set only by `new_type`/`new_union` with the matching allocation.
unsafe impl<'a> Family for Type<'a> {
    #[inline(always)]
    fn tag(&self) -> u8 {
        self.tag as u8
    }
    #[inline(always)]
    fn rare(&self) -> bool {
        self.rare
    }
}

pub struct UnionType<'a> {
    pub types: PSlice<'a, T<'a>>,
}
pub struct UnionTypeRare<'a> {
    pub origin: Option<T<'a>>,
}
impl<'a> Payload<Type<'a>> for UnionType<'a> {
    const TAG: u8 = TypeTag::Union as u8;
}
impl<'a> Rare<Type<'a>> for UnionType<'a> {
    type Tail = UnionTypeRare<'a>;
}

pub fn new_type<'a>(cx: Cx<'a>, flags: u32, id: u32, tag: TypeTag) -> T<'a> {
    debug_assert!(tag != TypeTag::Union);
    cx.alloc(Type { flags: Cell::new(flags), id, tag, rare: false, symbol: Cell::new(None) })
}

pub fn new_union<'a>(cx: Cx<'a>, id: u32, types: &[T<'a>], origin: Option<T<'a>>) -> T<'a> {
    let head = Type {
        flags: Cell::new(common::type_flags::UNION),
        id,
        tag: TypeTag::Union,
        rare: origin.is_some(),
        symbol: Cell::new(None),
    };
    let data = UnionType { types: cx.slice(types) };
    match origin {
        None => cx.alloc(Headed { head, data }).head(),
        Some(o) => cx.alloc(Headed { head, data: WithRare { data, rare: UnionTypeRare { origin: Some(o) } } }).head(),
    }
}

pub type TypeList<'a> = PSlice<'a, Cell<Option<T<'a>>>>;

pub struct TypeMapper<'a> {
    pub sources: PSlice<'a, T<'a>>,
    pub targets: Cell<Option<TypeList<'a>>>,
}
pub struct InferenceInfo<'a> {
    pub type_parameter: Cell<Option<T<'a>>>,
    pub candidates: Cell<Option<TypeList<'a>>>,
    pub is_fixed: Cell<bool>,
}
pub const MAX_INFERENCES: usize = 4;
pub struct InferenceContext<'a> {
    pub inferences: [Cell<Option<Ptr<'a, InferenceInfo<'a>>>>; MAX_INFERENCES],
    pub mapper: Cell<Option<Ptr<'a, TypeMapper<'a>>>>,
}

/// L3 recycling by cell reset, branded: a pool holds only objects of its own brand.
pub struct Pool<'a, X: 'a> {
    free: RefCell<Vec<Ptr<'a, X>>>,
}
impl<X> Default for Pool<'_, X> {
    fn default() -> Self {
        Pool { free: RefCell::new(Vec::new()) }
    }
}
impl<'a, X: 'a> Pool<'a, X> {
    #[inline]
    pub fn pop(&self) -> Option<Ptr<'a, X>> {
        self.free.borrow_mut().pop()
    }
    #[inline]
    pub fn give(&self, p: Ptr<'a, X>) {
        self.free.borrow_mut().push(p);
    }
}

pub struct ListPool<'a> {
    by_len: RefCell<Vec<Vec<TypeList<'a>>>>,
}
impl Default for ListPool<'_> {
    fn default() -> Self {
        ListPool { by_len: RefCell::new(Vec::new()) }
    }
}
impl<'a> ListPool<'a> {
    #[inline]
    pub fn take(&self, cx: Cx<'a>, items: &[T<'a>]) -> TypeList<'a> {
        if let Some(l) = self.by_len.borrow_mut().get_mut(items.len()).and_then(Vec::pop) {
            for (c, &t) in l.get().iter().zip(items) {
                c.set(Some(t));
            }
            return l;
        }
        let tmp: Vec<Option<T<'a>>> = items.iter().map(|&t| Some(t)).collect();
        cx.cells(&tmp)
    }
    #[inline]
    pub fn give(&self, l: TypeList<'a>) {
        let mut b = self.by_len.borrow_mut();
        if b.len() <= l.len() {
            b.resize_with(l.len() + 1, Vec::new);
        }
        b[l.len()].push(l);
    }
}

pub struct LinkStore<'a, K: 'a, V: 'a> {
    entries: RefCell<FxHashMap<Ptr<'a, K>, Ptr<'a, V>>>,
}
impl<'a, K: 'a, V: 'a> Default for LinkStore<'a, K, V> {
    fn default() -> Self {
        LinkStore { entries: RefCell::new(FxHashMap::default()) }
    }
}
impl<'a, K: 'a, V: Default + 'a> LinkStore<'a, K, V> {
    pub fn get(&self, cx: Cx<'a>, key: Ptr<'a, K>) -> Ptr<'a, V> {
        if let Some(&value) = self.entries.borrow().get(&key) {
            return value;
        }
        let value = cx.alloc(V::default());
        self.entries.borrow_mut().insert(key, value);
        value
    }
}

#[derive(Default)]
pub struct TypeLinks<'a> {
    pub resolved: Cell<Option<T<'a>>>,
    pub count: Cell<u32>,
}
