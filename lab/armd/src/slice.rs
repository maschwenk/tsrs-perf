//! Arm D-lite slice: every arena type is a `Row` (atomics only, any bits valid). Payload access needs no trusted
//! tag: reading the wrong payload type reads valid garbage.

use crate::mem::{Id, IdCell, OptId, Row, Slice, current};
use common::{Kind, NodeDataTag};
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering::Relaxed};

/// Total decode: any `u16` is a kind (values past `Count` read as `Unknown`).
#[inline(always)]
pub fn kind_of(v: u16) -> Kind {
    match v {
        1 => Kind::Identifier,
        2 => Kind::PlusToken,
        3 => Kind::MinusToken,
        4 => Kind::AsteriskToken,
        5 => Kind::QuestionDotToken,
        6 => Kind::BinaryExpression,
        7 => Kind::CallExpression,
        8 => Kind::Block,
        9 => Kind::Count,
        _ => Kind::Unknown,
    }
}

#[repr(C)]
pub struct Node {
    kind: AtomicU16,
    tag: AtomicU8,
    bits: AtomicU8,
    parent: OptId<Node>,
    flags: AtomicU32,
    id: AtomicU32,
    loc: AtomicU64,
}
const _: () = assert!(std::mem::size_of::<Node>() == 24);
// SAFETY: atomics only, 24 bytes, 8-aligned.
unsafe impl Row for Node {}

pub type N = Id<Node>;

/// Header then payload, both rows.
#[repr(C)]
pub struct Headed<H: Row, T: Row> {
    pub head: H,
    pub data: T,
}
// SAFETY: two rows in sequence (`repr(C)`); padding between or after them has no validity requirement.
unsafe impl<H: Row, T: Row> Row for Headed<H, T> {}
#[repr(C)]
pub struct WithRare<T: Row, R: Row> {
    pub data: T,
    pub rare: R,
}
// SAFETY: as `Headed`.
unsafe impl<T: Row, R: Row> Row for WithRare<T, R> {}

pub trait Payload: Row {
    const TAG: NodeDataTag;
}
pub trait Rare: Payload {
    type Tail: Row;
}

pub const RARE_BIT: u8 = 1;

impl Node {
    #[inline(always)]
    pub fn kind(&self) -> Kind {
        kind_of(self.kind.load(Relaxed))
    }
    #[inline(always)]
    pub fn tag(&self) -> u8 {
        self.tag.load(Relaxed)
    }
    #[inline(always)]
    pub fn parent(&self) -> Option<N> {
        self.parent.get()
    }
    #[inline(always)]
    pub fn set_parent(&self, p: Option<N>) {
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
    fn init(&self, kind: Kind, tag: NodeDataTag, rare: bool) {
        self.kind.store(kind as u16, Relaxed);
        self.tag.store(tag as u8, Relaxed);
        self.bits.store(if rare { RARE_BIT } else { 0 }, Relaxed);
        self.parent.set(None);
        self.flags.store(0, Relaxed);
        self.id.store(0, Relaxed);
        self.loc.store(0, Relaxed);
    }
}

pub trait NodeExt {
    fn payload<T: Payload>(self) -> Option<&'static T>;
    fn rare_tail<T: Rare>(self) -> Option<&'static T::Tail>;
}
impl NodeExt for N {
    #[inline(always)]
    fn payload<T: Payload>(self) -> Option<&'static T> {
        (self.tag() == T::TAG as u8).then(|| &self.cast::<Headed<Node, T>>().get().data)
    }
    #[inline(always)]
    fn rare_tail<T: Rare>(self) -> Option<&'static T::Tail> {
        (self.tag() == T::TAG as u8 && self.bits.load(Relaxed) & RARE_BIT != 0).then(|| {
            &self.cast::<Headed<Node, WithRare<T, T::Tail>>>().get().data.rare
        })
    }
}

pub struct Identifier {
    pub name: AtomicU32,
    pub symbol: OptId<Symbol>,
}
// SAFETY: atomics only.
unsafe impl Row for Identifier {}
impl Payload for Identifier {
    const TAG: NodeDataTag = NodeDataTag::Identifier;
}
pub struct BinaryExpression {
    pub left: IdCell<Node>,
    pub operator_token: IdCell<Node>,
    pub right: OptId<Node>,
    pub type_: OptId<Node>,
}
// SAFETY: atomics only.
unsafe impl Row for BinaryExpression {}
impl Payload for BinaryExpression {
    const TAG: NodeDataTag = NodeDataTag::BinaryExpression;
}
pub struct CallExpression {
    pub expression: IdCell<Node>,
    pub arguments: IdCell<NodeList>,
}
// SAFETY: atomics only.
unsafe impl Row for CallExpression {}
pub struct CallExpressionRare {
    pub question_dot_token: OptId<Node>,
    pub type_arguments: OptId<NodeList>,
}
// SAFETY: atomics only.
unsafe impl Row for CallExpressionRare {}
impl Payload for CallExpression {
    const TAG: NodeDataTag = NodeDataTag::CallExpression;
}
impl Rare for CallExpression {
    type Tail = CallExpressionRare;
}
pub struct Block {
    pub statements: IdCell<NodeList>,
}
// SAFETY: an atomic.
unsafe impl Row for Block {}
impl Payload for Block {
    const TAG: NodeDataTag = NodeDataTag::Block;
}

pub struct NodeList {
    pub loc: AtomicU64,
    nodes: Slice<IdCell<Node>>,
}
// SAFETY: atomics only.
unsafe impl Row for NodeList {}
impl NodeList {
    #[inline(always)]
    pub fn nodes(&self) -> &'static [IdCell<Node>] {
        self.nodes.get()
    }
}

fn header_init<T: Payload>(h: &Headed<Node, T>, kind: Kind) {
    h.head.init(kind, T::TAG, false);
}

pub fn new_token(kind: Kind) -> N {
    current().alloc(|n: &Node| n.init(kind, NodeDataTag::Token, false))
}
pub fn new_identifier(name: u32) -> N {
    let h = current().alloc(|h: &Headed<Node, Identifier>| {
        header_init(h, Kind::Identifier);
        h.data.name.store(name, Relaxed);
        h.data.symbol.set(None);
    });
    h.cast()
}
pub fn new_binary(left: N, op: N, right: N) -> N {
    let h = current().alloc(|h: &Headed<Node, BinaryExpression>| {
        header_init(h, Kind::BinaryExpression);
        h.data.left.set(left);
        h.data.operator_token.set(op);
        h.data.right.set(Some(right));
        h.data.type_.set(None);
    });
    h.cast()
}
pub fn new_call(expression: N, arguments: Id<NodeList>, rare: Option<(Option<N>, Option<Id<NodeList>>)>) -> N {
    match rare {
        None => {
            let h = current().alloc(|h: &Headed<Node, CallExpression>| {
                header_init(h, Kind::CallExpression);
                h.data.expression.set(expression);
                h.data.arguments.set(arguments);
            });
            h.cast()
        }
        Some((q, t)) => {
            let h = current().alloc(|h: &Headed<Node, WithRare<CallExpression, CallExpressionRare>>| {
                h.head.init(Kind::CallExpression, NodeDataTag::CallExpression, true);
                h.data.data.expression.set(expression);
                h.data.data.arguments.set(arguments);
                h.data.rare.question_dot_token.set(q);
                h.data.rare.type_arguments.set(t);
            });
            h.cast()
        }
    }
}
pub fn new_block(statements: Id<NodeList>) -> N {
    let h = current().alloc(|h: &Headed<Node, Block>| {
        header_init(h, Kind::Block);
        h.data.statements.set(statements);
    });
    h.cast()
}
pub fn new_node_list(nodes: &[N]) -> Id<NodeList> {
    let s = Slice::new(current(), nodes, |c: &IdCell<Node>, v| c.set(v));
    current().alloc(|l: &NodeList| {
        l.loc.store(0, Relaxed);
        l.nodes.set(&s);
    })
}

#[inline]
pub fn for_each_child(n: N, mut f: impl FnMut(N)) {
    match n.kind() {
        Kind::BinaryExpression => {
            if let Some(b) = n.payload::<BinaryExpression>() {
                f(b.left.get());
                f(b.operator_token.get());
                if let Some(r) = b.right.get() {
                    f(r);
                }
            }
        }
        Kind::CallExpression => {
            if let Some(c) = n.payload::<CallExpression>() {
                f(c.expression.get());
                if let Some(r) = n.rare_tail::<CallExpression>()
                    && let Some(t) = r.type_arguments.get()
                {
                    for a in t.nodes() {
                        f(a.get());
                    }
                }
                for a in c.arguments.get().nodes() {
                    f(a.get());
                }
            }
        }
        Kind::Block => {
            if let Some(b) = n.payload::<Block>() {
                for s in b.statements.get().nodes() {
                    f(s.get());
                }
            }
        }
        _ => {}
    }
}

pub struct Symbol {
    pub flags: AtomicU32,
    pub check_flags_and_kind: AtomicU32,
    pub id: AtomicU32,
    pub name: AtomicU32,
    pub declaration: OptId<Node>,
}
// SAFETY: atomics only.
unsafe impl Row for Symbol {}

/// An entry of a frozen table: name and symbol.
pub struct Entry {
    pub name: AtomicU32,
    pub symbol: IdCell<Symbol>,
}
// SAFETY: atomics only.
unsafe impl Row for Entry {}

pub struct SymbolTable {
    entries: Slice<Entry>,
}
// SAFETY: atomics only.
unsafe impl Row for SymbolTable {}
impl SymbolTable {
    pub fn freeze(mut entries: Vec<(u32, Id<Symbol>)>) -> Id<SymbolTable> {
        entries.sort_unstable_by_key(|e| e.0);
        let s = Slice::new(current(), &entries, |e: &Entry, (n, sym)| {
            e.name.store(n, Relaxed);
            e.symbol.set(sym);
        });
        current().alloc(|t: &SymbolTable| t.entries.set(&s))
    }
    #[inline]
    pub fn lookup(&self, name: u32) -> Option<Id<Symbol>> {
        let e = self.entries.get();
        if e.len() <= 16 {
            return e.iter().find(|x| x.name.load(Relaxed) == name).map(|x| x.symbol.get());
        }
        e.binary_search_by_key(&name, |x| x.name.load(Relaxed)).ok().map(|i| e[i].symbol.get())
    }
}

pub struct FileData {
    pub root: IdCell<Node>,
    pub table: IdCell<SymbolTable>,
}
// SAFETY: atomics only.
unsafe impl Row for FileData {}

// ---- Types: rows too (a forged id from any thread may alias one) --------------------------------------------------

pub const TAG_INTRINSIC: u8 = 0;
pub const TAG_TYPE_PARAMETER: u8 = 1;
pub const TAG_UNION: u8 = 2;

#[repr(C)]
pub struct Type {
    pub flags: AtomicU32,
    pub id: AtomicU32,
    pub tag: AtomicU8,
    pub rare: AtomicU8,
    _pad: AtomicU16,
    pub symbol: OptId<Symbol>,
}
// SAFETY: atomics only, 16 bytes.
unsafe impl Row for Type {}
pub type T = Id<Type>;

impl Type {
    fn init(&self, flags: u32, id: u32, tag: u8, rare: bool) {
        self.flags.store(flags, Relaxed);
        self.id.store(id, Relaxed);
        self.tag.store(tag, Relaxed);
        self.rare.store(u8::from(rare), Relaxed);
        self.symbol.set(None);
    }
}

pub struct UnionType {
    pub types: Slice<IdCell<Type>>,
}
// SAFETY: atomics only.
unsafe impl Row for UnionType {}
pub struct UnionTypeRare {
    pub origin: OptId<Type>,
}
// SAFETY: an atomic.
unsafe impl Row for UnionTypeRare {}

pub trait TypeExt {
    fn as_union(self) -> Option<&'static UnionType>;
}
impl TypeExt for T {
    #[inline(always)]
    fn as_union(self) -> Option<&'static UnionType> {
        (self.tag.load(Relaxed) == TAG_UNION).then(|| &self.cast::<Headed<Type, UnionType>>().get().data)
    }
}

pub fn new_type(flags: u32, id: u32, tag: u8) -> T {
    current().alloc(|t: &Type| t.init(flags, id, tag, false))
}

pub fn new_union(id: u32, types: &[T], origin: Option<T>) -> T {
    let s = Slice::new(current(), types, |c: &IdCell<Type>, v| c.set(v));
    match origin {
        None => {
            let h = current().alloc(|h: &Headed<Type, UnionType>| {
                h.head.init(common::type_flags::UNION, id, TAG_UNION, false);
                h.data.types.set(&s);
            });
            h.cast()
        }
        Some(o) => {
            let h = current().alloc(|h: &Headed<Type, WithRare<UnionType, UnionTypeRare>>| {
                h.head.init(common::type_flags::UNION, id, TAG_UNION, true);
                h.data.data.types.set(&s);
                h.data.rare.origin.set(Some(o));
            });
            h.cast()
        }
    }
}

pub struct TypeMapper {
    pub sources: Slice<IdCell<Type>>,
    pub targets: Slice<OptId<Type>>,
}
// SAFETY: atomics only.
unsafe impl Row for TypeMapper {}
pub struct InferenceInfo {
    pub type_parameter: OptId<Type>,
    pub candidates: Slice<OptId<Type>>,
    pub is_fixed: AtomicU32,
}
// SAFETY: atomics only.
unsafe impl Row for InferenceInfo {}
pub const MAX_INFERENCES: usize = 4;
pub struct InferenceContext {
    pub inferences: [OptId<InferenceInfo>; MAX_INFERENCES],
    pub mapper: OptId<TypeMapper>,
}
// SAFETY: atomics only.
unsafe impl Row for InferenceContext {}

pub struct Pool<X: Row> {
    free: RefCell<Vec<Id<X>>>,
}
impl<X: Row> Default for Pool<X> {
    fn default() -> Self {
        Pool { free: RefCell::new(Vec::new()) }
    }
}
impl<X: Row> Pool<X> {
    #[inline]
    pub fn pop(&self) -> Option<Id<X>> {
        self.free.borrow_mut().pop()
    }
    #[inline]
    pub fn give(&self, p: Id<X>) {
        self.free.borrow_mut().push(p);
    }
}

#[derive(Default)]
pub struct ListPool {
    by_len: RefCell<Vec<Vec<(u32, u32)>>>,
}
impl ListPool {
    #[inline]
    pub fn take(&self, items: &[T]) -> Slice<OptId<Type>> {
        if let Some((id, n)) = self.by_len.borrow_mut().get_mut(items.len()).and_then(Vec::pop) {
            let l: Slice<OptId<Type>> = Slice::from_raw_existing(id, n);
            for (c, &t) in l.get().iter().zip(items) {
                c.set(Some(t));
            }
            return l;
        }
        Slice::new(current(), items, |c: &OptId<Type>, v| c.set(Some(v)))
    }
    #[inline]
    pub fn give(&self, l: &Slice<OptId<Type>>) {
        let (id, n) = l.raw();
        let mut b = self.by_len.borrow_mut();
        if b.len() <= n as usize {
            b.resize_with(n as usize + 1, Vec::new);
        }
        b[n as usize].push((id, n));
    }
}

pub struct LinkStore<K: Row, V: Row> {
    entries: RefCell<FxHashMap<Id<K>, Id<V>>>,
}
impl<K: Row, V: Row> Default for LinkStore<K, V> {
    fn default() -> Self {
        LinkStore { entries: RefCell::new(FxHashMap::default()) }
    }
}
impl<K: Row, V: Row> LinkStore<K, V> {
    pub fn get(&self, key: Id<K>, init: impl FnOnce(&V)) -> Id<V> {
        if let Some(&value) = self.entries.borrow().get(&key) {
            return value;
        }
        let value = current().alloc(init);
        self.entries.borrow_mut().insert(key, value);
        value
    }
}

pub struct TypeLinks {
    pub resolved: OptId<Type>,
    pub count: AtomicU32,
}
// SAFETY: atomics only.
unsafe impl Row for TypeLinks {}
