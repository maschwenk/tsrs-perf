//! tsrs-only, `--fast`: publish once, import by copy (notes/perf-fast-publish-once.md).
//!
//! Every checker builds its own universe of types. Under `--fast` with many checkers, the checker that first needs
//! the type of another file's unannotated top-level `const` infers it (for an Effect program that is the whole
//! initializer: overload resolution, inference, handler return types), and every other checker that needs it infers
//! it again. Here the first checker to finish such a type publishes it in a checker-independent form (`CNode`):
//! binder symbols and AST nodes by identity (they are shared by every checker), the types every checker creates at
//! construction by id (`Prefix`: created in the same order, so with the same id everywhere), and everything else by
//! structure. Another checker that needs the type rebuilds it with its own constructors (`rebuild`) instead of
//! inferring it. Rebuilding re-runs only the cheap, cached constructors (literal, union, reference, instantiation),
//! and it is lazy below them: members of a rebuilt instantiation are resolved in the importer only if it reads them.
//!
//! What may be published (`publish_end`): the computation of the symbol's type reported no diagnostic and no TS2590
//! in the publishing checker (so an importer, even the file's own checker, loses no diagnostic by not computing it),
//! and every type it reaches has a canonical form (otherwise nothing is published: `Bail`). The canonical form
//! names only things that are the same in every checker, so the rebuilt type is the type the importer would have
//! built, up to type ids. Racing publishers: the first insert wins; the forms they would publish are equal when the
//! inference is a function of the program (the `--fast` contract; see notes/open-history-dependence.md).
//!
//! Off by default (one project gains; notes/perf-fast-publish-once.md). `TSRS_PUBLISH=on` publishes and imports,
//! `TSRS_PUBLISH=census` canonicalizes and counts without importing;
//! `TSRS_PUBLISH_STATS=1` prints counters to stderr at exit. Off under Go-compatible history and when checkers can be
//! freed (`TSRS_MAX_MEMORY`), since a published form may point at strings in the publisher's arena.

use crate::*;
use rustc_hash::FxHashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Off,
    Census,
    On,
}

pub(crate) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        if tsrs_core::compat::go_compatible_history()
            || std::env::var("TSRS_MAX_MEMORY").is_ok_and(|v| !v.is_empty() && v != "0")
        {
            return Mode::Off;
        }
        match std::env::var("TSRS_PUBLISH").ok().as_deref().map(str::trim) {
            Some("census") => Mode::Census,
            Some("0" | "off") => Mode::Off,
            Some("1" | "on") => Mode::On,
            _ => Mode::Off,
        }
    })
}

/// A type in a form that means the same in every checker.
pub(crate) enum CNode {
    /// A type created at checker construction (same id in every checker).
    Prefix(u32),
    Str(&'static str),
    Num(jsnum::Number),
    Big(jsnum::PseudoBigInt),
    /// `get_declared_type_of_symbol(symbol)`: classes, interfaces, enums, enum members, type parameters.
    Declared(P<Symbol>),
    /// `get_type_of_symbol(symbol)` of a declared function, method, class, enum or module.
    TypeOf(P<Symbol>),
    /// `get_type_from_type_node(node)` of a type literal, mapped type, function or constructor type node.
    TypeNode(P<Node>),
    /// A reference to a generic class or interface.
    Ref(P<Symbol>, Box<[CRef]>),
    Tuple { infos: Box<[(ElementFlags, Option<P<Node>>)]>, readonly: bool, args: Box<[CRef]> },
    Union { types: Box<[CRef]>, alias: Option<CAlias>, origin: Option<CRef> },
    Intersection { types: Box<[CRef]>, alias: Option<CAlias> },
    /// An instantiated anonymous or mapped type: its declared target, instantiated with the target's outer type
    /// parameters (by symbol) mapped to `args`.
    Inst { target: CRef, sources: Box<[P<Symbol>]>, args: Box<[CRef]> },
    /// A (widened) object literal type.
    ObjLit { symbol: Option<P<Symbol>>, object_flags: ObjectFlags, props: Box<[CProp]> },
}

pub(crate) type CRef = Arc<CNode>;

pub(crate) struct CAlias {
    symbol: P<Symbol>,
    args: Box<[CRef]>,
}

pub(crate) struct CProp {
    name: &'static str,
    flags: SymbolFlags,
    check_flags: CheckFlags,
    declarations: Box<[P<Node>]>,
    value_declaration: Option<P<Node>>,
    parent: Option<P<Symbol>>,
    target: Option<P<Symbol>>,
    t: CRef,
}

/// Why a type has no canonical form (census counters).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Bail {
    Depth,
    FreshLiteral,
    EnumLiteral,
    UniqueSymbol,
    DeferredRef,
    RefTarget,
    InstTarget,
    InstMapper,
    InstThis,
    AnonFunction,
    AnonOther,
    ObjLitShape,
    ObjLitProp,
    TypeParameter,
    Conditional,
    Index,
    IndexedAccess,
    Template,
    Substitution,
    OtherObject,
    Other,
}

const BAILS: usize = Bail::Other as usize + 1;
const BAIL_NAMES: [&str; BAILS] = [
    "depth",
    "fresh-literal",
    "enum-literal",
    "unique-symbol",
    "deferred-ref",
    "ref-target",
    "inst-target",
    "inst-mapper",
    "inst-this",
    "anon-function",
    "anon-other",
    "objlit-shape",
    "objlit-prop",
    "type-parameter",
    "conditional",
    "index",
    "indexed-access",
    "template",
    "substitution",
    "other-object",
    "other",
];

struct Stats {
    candidates: AtomicU64,
    candidate_ns: AtomicU64,
    published: AtomicU64,
    published_ns: AtomicU64,
    lost_race: AtomicU64,
    diag: AtomicU64,
    diag_ns: AtomicU64,
    imported: AtomicU64,
    import_ns: AtomicU64,
    import_failed: AtomicU64,
    bails: [AtomicU64; BAILS],
    bail_ns: [AtomicU64; BAILS],
}

fn stats() -> &'static Stats {
    static S: OnceLock<Stats> = OnceLock::new();
    S.get_or_init(|| Stats {
        candidates: AtomicU64::new(0),
        candidate_ns: AtomicU64::new(0),
        published: AtomicU64::new(0),
        published_ns: AtomicU64::new(0),
        lost_race: AtomicU64::new(0),
        diag: AtomicU64::new(0),
        diag_ns: AtomicU64::new(0),
        imported: AtomicU64::new(0),
        import_ns: AtomicU64::new(0),
        import_failed: AtomicU64::new(0),
        bails: std::array::from_fn(|_| AtomicU64::new(0)),
        bail_ns: std::array::from_fn(|_| AtomicU64::new(0)),
    })
}

/// Prints the counters (`TSRS_PUBLISH_STATS=1`).
pub fn print_stats() {
    if mode() == Mode::Off || std::env::var("TSRS_PUBLISH_STATS").ok().as_deref() != Some("1") {
        return;
    }
    let s = stats();
    let ms = |a: &AtomicU64| a.load(Ordering::Relaxed) as f64 / 1e6;
    let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
    eprintln!(
        "publish: mode={:?} candidates={} ({:.1} ms outermost) published={} ({:.1} ms) lost_race={} diag={} ({:.1} ms) imported={} ({:.1} ms rebuild) import_failed={}",
        mode(),
        n(&s.candidates),
        ms(&s.candidate_ns),
        n(&s.published),
        ms(&s.published_ns),
        n(&s.lost_race),
        n(&s.diag),
        ms(&s.diag_ns),
        n(&s.imported),
        ms(&s.import_ns),
        n(&s.import_failed),
    );
    if let Some(d) = DETAIL.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
        let mut v: Vec<_> = d.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        for (k, n) in v.into_iter().take(25) {
            eprintln!("publish: anon {n} {k}");
        }
    }
    for i in 0..BAILS {
        if n(&s.bails[i]) > 0 {
            eprintln!("publish: bail {} = {} ({:.1} ms)", BAIL_NAMES[i], n(&s.bails[i]), ms(&s.bail_ns[i]));
        }
    }
}

const SHARDS: usize = 64;

struct Store {
    shards: Box<[Mutex<FxHashMap<P<Symbol>, CRef>>]>,
}

fn store() -> &'static Store {
    static S: OnceLock<Store> = OnceLock::new();
    S.get_or_init(|| Store { shards: (0..SHARDS).map(|_| Mutex::new(FxHashMap::default())).collect() })
}

fn shard(symbol: P<Symbol>) -> &'static Mutex<FxHashMap<P<Symbol>, CRef>> {
    &store().shards[(symbol.addr() >> 4) % SHARDS]
}

fn lookup(symbol: P<Symbol>) -> Option<CRef> {
    shard(symbol).lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&symbol).cloned()
}

/// Inserts unless present; false when another checker published first.
fn insert(symbol: P<Symbol>, c: CRef) -> bool {
    let mut m = shard(symbol).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if m.contains_key(&symbol) {
        return false;
    }
    m.insert(symbol, c);
    true
}

/// Per-checker state.
#[derive(Default)]
pub(crate) struct PublishState {
    canon_memo: FxHashMap<P<Type>, CRef>,
    /// The forms built for canonical ids (they may name merged symbols, so they never feed `rebuild`).
    ids_memo: FxHashMap<P<Type>, CRef>,
    ids_mode: bool,
    /// Canonical ids (relation sharing): per type, None when it has no canonical form.
    ids: FxHashMap<P<Type>, Result<u128, Bail>>,
    /// Hash of each canonical node, by node address.
    node_hashes: FxHashMap<usize, u128>,
    rebuild_memo: FxHashMap<usize, P<Type>>,
    /// Nesting of candidate computations (only the outermost is timed into `candidate_ns`).
    depth: u32,
}

pub(crate) struct Ticket {
    diagnostic_adds: u32,
    too_complex_reports: u32,
    start: std::time::Instant,
    outermost: bool,
}

/// Whether `symbol`'s type may be published or imported: an unannotated, initialized variable declared at the top
/// level of a source file that is not a declaration file.
fn is_candidate(symbol: P<Symbol>) -> bool {
    if !symbol.flags().intersects(SymbolFlags::Variable)
        || symbol.flags().intersects(SymbolFlags::Transient)
    {
        return false;
    }
    let Some(decl) = symbol.value_declaration() else { return false };
    if !ast::is_variable_declaration(decl) || decl.type_node().is_some() || decl.initializer().is_none() {
        return false;
    }
    let Some(list) = decl.parent() else { return false };
    let Some(stmt) = list.parent() else { return false };
    if !ast::is_variable_statement(stmt) {
        return false;
    }
    let Some(file) = stmt.parent() else { return false };
    ast::is_source_file(file) && !file.as_source_file().is_declaration_file()
}

impl Checker {
    fn publish_state(&mut self) -> &mut PublishState {
        self.publish.get_or_insert_with(Default::default)
    }

    /// Whether `symbol` names the same thing in every checker: a binder symbol, or (for canonical ids only, which are
    /// never rebuilt) a checker's merge of binder symbols, named by its first declaration.
    fn sym_ok(&self, symbol: P<Symbol>) -> bool {
        !symbol.flags().intersects(SymbolFlags::Transient)
            || self.publish.as_ref().is_some_and(|s| s.ids_mode)
                && symbol.check_flags().is_empty()
                && !symbol.declarations().is_empty()
    }

    /// The published type of `symbol`, rebuilt in this checker, if another checker published it.
    pub(crate) fn publish_try_import(&mut self, symbol: P<Symbol>) -> Option<P<Type>> {
        if mode() != Mode::On || !is_candidate(symbol) {
            return None;
        }
        // The file's own checker computes the types of the file it is checking (diagnostics, node links).
        let decl = symbol.value_declaration()?;
        let file = ast::get_source_file_of_node(decl)?;
        if self.checking_file == Some(file) {
            return None;
        }
        let c = lookup(symbol)?;
        let start = std::time::Instant::now();
        let r = self.rebuild(&c, 0);
        let s = stats();
        match r {
            Some(t) => {
                s.imported.fetch_add(1, Ordering::Relaxed);
                s.import_ns.fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
                Some(t)
            }
            None => {
                s.import_failed.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    pub(crate) fn publish_begin(&mut self, symbol: P<Symbol>) -> Option<Ticket> {
        if mode() == Mode::Off || !is_candidate(symbol) {
            return None;
        }
        let diagnostic_adds = self.diagnostics.count() as u32;
        let too_complex_reports = self.too_complex_reports;
        let st = self.publish_state();
        st.depth += 1;
        Some(Ticket { diagnostic_adds, too_complex_reports, start: std::time::Instant::now(), outermost: st.depth == 1 })
    }

    pub(crate) fn publish_end(&mut self, symbol: P<Symbol>, t: P<Type>, ticket: Ticket) {
        let ns = ticket.start.elapsed().as_nanos() as u64;
        self.publish_state().depth -= 1;
        let s = stats();
        let counted = if ticket.outermost { ns } else { 0 };
        s.candidates.fetch_add(1, Ordering::Relaxed);
        s.candidate_ns.fetch_add(counted, Ordering::Relaxed);
        // An `any` result may be a circularity that reported nothing (it depends on where the computation entered).
        if self.diagnostics.count() as u32 != ticket.diagnostic_adds
            || self.too_complex_reports != ticket.too_complex_reports
            || t.flags().intersects(TypeFlags::Any)
        {
            s.diag.fetch_add(1, Ordering::Relaxed);
            s.diag_ns.fetch_add(counted, Ordering::Relaxed);
            return;
        }
        match self.canon(t, 0) {
            Ok(c) => {
                if mode() == Mode::On && !insert(symbol, c) {
                    s.lost_race.fetch_add(1, Ordering::Relaxed);
                } else {
                    s.published.fetch_add(1, Ordering::Relaxed);
                    s.published_ns.fetch_add(counted, Ordering::Relaxed);
                }
            }
            Err(b) => {
                s.bails[b as usize].fetch_add(1, Ordering::Relaxed);
                s.bail_ns[b as usize].fetch_add(counted, Ordering::Relaxed);
            }
        }
    }

    fn canon_list(&mut self, types: &[P<Type>], depth: u32) -> Result<Box<[CRef]>, Bail> {
        types.iter().map(|&t| self.canon(t, depth + 1)).collect()
    }

    fn canon_alias(&mut self, alias: Option<P<TypeAlias>>, depth: u32) -> Result<Option<CAlias>, Bail> {
        let Some(alias) = alias else { return Ok(None) };
        let Some(symbol) = alias.symbol() else { return Err(Bail::Other) };
        if !self.sym_ok(symbol) {
            return Err(Bail::Other);
        }
        Ok(Some(CAlias { symbol, args: self.canon_list(alias.type_arguments(), depth)? }))
    }

    /// The declared type of a binder symbol, as far as this checker has computed it (no side effects).
    fn cached_declared_type(&self, symbol: P<Symbol>) -> Option<P<Type>> {
        self.declared_type_links.try_get(symbol)?.declared_type.get()
    }

    fn cached_symbol_type(&self, symbol: P<Symbol>) -> Option<P<Type>> {
        self.value_symbol_links.try_get_if_id_assigned(symbol)?.resolved_type.get()
    }

    fn cached_type_node_type(&self, node: P<Node>) -> Option<P<Type>> {
        self.type_node_links.try_get(node)?.resolved_type.get()
    }

    fn canon(&mut self, t: P<Type>, depth: u32) -> Result<CRef, Bail> {
        if let Some(c) = self.publish.as_ref().and_then(|s| if s.ids_mode { s.ids_memo.get(&t) } else { s.canon_memo.get(&t) }) {
            return Ok(c.clone());
        }
        if depth > 100 {
            return Err(Bail::Depth);
        }
        let c = Arc::new(self.canon_worker(t, depth)?);
        let st = self.publish_state();
        if st.ids_mode { st.ids_memo.insert(t, c.clone()) } else { st.canon_memo.insert(t, c.clone()) };
        Ok(c)
    }

    /// A target of an instantiation or an uninstantiated anonymous type, by its declaration.
    fn canon_declared_anonymous(&self, t: P<Type>) -> Option<CNode> {
        let symbol = t.symbol()?;
        if !self.sym_ok(symbol) {
            return None;
        }
        let decl = *symbol.declarations().first()?;
        if (ast::is_type_literal_node(decl)
            || ast::is_mapped_type_node(decl)
            || ast::is_function_type_node(decl)
            || ast::is_constructor_type_node(decl))
            && self.cached_type_node_type(decl) == Some(t)
        {
            return Some(CNode::TypeNode(decl));
        }
        if symbol.flags().intersects(
            SymbolFlags::Function | SymbolFlags::Method | SymbolFlags::Class | SymbolFlags::Enum | SymbolFlags::ValueModule,
        ) && !ast::is_function_expression_or_arrow_function(decl)
            && !ast::is_class_expression(decl)
            && self.cached_symbol_type(symbol) == Some(t)
        {
            return Some(CNode::TypeOf(symbol));
        }
        None
    }

    fn canon_worker(&mut self, t: P<Type>, depth: u32) -> Result<CNode, Bail> {
        if (t.id.0 as usize) <= self.prefix_types.len() {
            return Ok(CNode::Prefix(t.id.0));
        }
        if let Some(symbol) = t.symbol()
            && self.sym_ok(symbol)
            && self.cached_declared_type(symbol) == Some(t)
        {
            return Ok(CNode::Declared(symbol));
        }
        let flags = t.flags();
        if flags.intersects(TypeFlags::UniqueESSymbol)
            && self.publish.as_ref().is_some_and(|s| s.ids_mode)
            && let Some(s) = t.symbol()
            && self.sym_ok(s)
        {
            return Ok(CNode::TypeOf(s));
        }
        if flags.intersects(TypeFlags::StringLiteral | TypeFlags::NumberLiteral | TypeFlags::BigIntLiteral) {
            if flags.intersects(TypeFlags::EnumLiteral) {
                let ids = self.publish.as_ref().is_some_and(|s| s.ids_mode);
                let lit = t.as_literal_type();
                return match t.symbol() {
                    Some(s) if ids && self.sym_ok(s) && lit.regular_type().is_none_or(|r| r == t) => Ok(CNode::Declared(s)),
                    _ => Err(Bail::EnumLiteral),
                };
            }
            let lit = t.as_literal_type();
            if lit.regular_type().is_some_and(|r| r != t) {
                return Err(Bail::FreshLiteral);
            }
            return match lit.value() {
                Some(LiteralValue::String(s)) => Ok(CNode::Str(s)),
                Some(LiteralValue::Number(n)) => Ok(CNode::Num(n)),
                Some(LiteralValue::BigInt(b)) => Ok(CNode::Big(b)),
                _ => Err(Bail::Other),
            };
        }
        if flags.intersects(TypeFlags::Union) {
            let types = self.canon_list(t.as_union_type().types(), depth)?;
            let alias = self.canon_alias(t.alias(), depth)?;
            let origin = match t.as_union_type().origin() {
                Some(o) => Some(self.canon(o, depth + 1)?),
                None => None,
            };
            return Ok(CNode::Union { types, alias, origin });
        }
        if flags.intersects(TypeFlags::Intersection) {
            let types = self.canon_list(t.as_intersection_type().types(), depth)?;
            let alias = self.canon_alias(t.alias(), depth)?;
            return Ok(CNode::Intersection { types, alias });
        }
        if flags.intersects(TypeFlags::Object) {
            let of = t.object_flags();
            if of.intersects(ObjectFlags::Reference) {
                let r = t.as_type_reference();
                if let Some(node) = r.node.get() {
                    // A deferred reference: the reference its node declares, instantiated with the node's outer
                    // type parameters mapped by its mapper.
                    let Some(declared) = self.cached_type_node_type(node) else { return Err(Bail::DeferredRef) };
                    if declared.flags().intersects(TypeFlags::Object)
                        && declared.object_flags().intersects(ObjectFlags::Reference)
                        && declared.as_type_reference().node.get() == Some(node)
                        && declared.mapper().is_none()
                    {
                        if declared == t {
                            return Ok(CNode::TypeNode(node));
                        }
                        return self.canon_inst(t, node, CNode::TypeNode(node), depth);
                    }
                    return Err(Bail::DeferredRef);
                }
                let Some(args) = r.resolved_type_arguments.get() else { return Err(Bail::DeferredRef) };
                let Some(target) = t.object_target() else { return Err(Bail::RefTarget) };
                if target.object_flags().intersects(ObjectFlags::Tuple) {
                    let tt = target.as_tuple_type();
                    let infos =
                        tt.element_infos().iter().map(|i| (i.flags, i.labeled_declaration)).collect();
                    let readonly = tt.is_readonly();
                    return Ok(CNode::Tuple { infos, readonly, args: self.canon_list(args, depth)? });
                }
                let Some(symbol) = target.symbol() else { return Err(Bail::RefTarget) };
                if !self.sym_ok(symbol) || self.cached_declared_type(symbol) != Some(target)
                {
                    return Err(Bail::RefTarget);
                }
                return Ok(CNode::Ref(symbol, self.canon_list(args, depth)?));
            }
            if of.intersects(ObjectFlags::Instantiated) && of.intersects(ObjectFlags::Anonymous | ObjectFlags::Mapped) {
                let Some(target) = t.object_target() else { return Err(Bail::InstTarget) };
                let ids = self.publish.as_ref().is_some_and(|s| s.ids_mode);
                let tc = match self.canon_declared_anonymous(target) {
                    Some(tc) => tc,
                    // Canonical ids only: the declared type of a declaration is one type per checker, so the
                    // declaration names it (it is never rebuilt from this).
                    None if ids => match target.symbol().and_then(|s| s.declarations().first().copied()) {
                        Some(d) if target.symbol().is_some_and(|s| self.sym_ok(s)) && !target.object_flags().intersects(ObjectFlags::Instantiated) => CNode::TypeNode(d),
                        _ => return Err(Bail::InstTarget),
                    },
                    None => return Err(Bail::InstTarget),
                };
                let Some(symbol) = target.symbol() else { return Err(Bail::InstTarget) };
                let decl = symbol.declarations()[0];
                return self.canon_inst(t, decl, tc, depth);
            }
            // A widened object literal keeps the literal's symbol but not the ObjectLiteral flag.
            if of.intersects(ObjectFlags::ObjectLiteral)
                || of.intersects(ObjectFlags::Anonymous)
                    && !of.intersects(ObjectFlags::Instantiated)
                    && t.symbol().is_some_and(|s| s.flags().intersects(SymbolFlags::ObjectLiteral))
            {
                return self.canon_object_literal(t, depth);
            }
            if of.intersects(ObjectFlags::Anonymous | ObjectFlags::Mapped) {
                if let Some(c) = self.canon_declared_anonymous(t) {
                    return Ok(c);
                }
                let fun = t.symbol().and_then(|s| s.declarations().first().copied()).is_some_and(|d| {
                    ast::is_function_expression_or_arrow_function(d) || ast::is_method_declaration(d)
                });
                if std::env::var_os("TSRS_PUBLISH_DETAIL").is_some() {
                    let what = match t.symbol() {
                        Some(s) => format!(
                            "fun={fun} {:?} {} cached={}",
                            s.flags(),
                            s.declarations().first().map_or("-".to_string(), |d| d.kind_string().to_string()),
                            self.cached_symbol_type(s) == Some(t),
                        ),
                        None => format!("nosymbol {of:?}"),
                    };
                    *DETAIL
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .get_or_insert_with(Default::default)
                        .entry(what)
                        .or_insert(0) += 1;
                }
                return Err(if fun { Bail::AnonFunction } else { Bail::AnonOther });
            }
            return Err(Bail::OtherObject);
        }
        Err(if flags.intersects(TypeFlags::TypeParameter) {
            Bail::TypeParameter
        } else if flags.intersects(TypeFlags::Conditional) {
            Bail::Conditional
        } else if flags.intersects(TypeFlags::Index) {
            Bail::Index
        } else if flags.intersects(TypeFlags::IndexedAccess) {
            Bail::IndexedAccess
        } else if flags.intersects(TypeFlags::TemplateLiteral | TypeFlags::StringMapping) {
            Bail::Template
        } else if flags.intersects(TypeFlags::Substitution) {
            Bail::Substitution
        } else if flags.intersects(TypeFlags::UniqueESSymbol) {
            Bail::UniqueSymbol
        } else {
            Bail::Other
        })
    }

    /// `t` = `target` (canonically `tc`, declared at `decl`) instantiated by `t.mapper()`: the target's outer type
    /// parameters (by symbol) and what the mapper maps them to.
    fn canon_inst(&mut self, t: P<Type>, decl: P<Node>, tc: CNode, depth: u32) -> Result<CNode, Bail> {
        let of = t.object_flags();
        let Some(outer) =
            self.type_node_links.try_get(decl).and_then(|l| l.outer_type_parameters())
        else {
            return Err(Bail::InstTarget);
        };
        let Some(mapper) = t.mapper() else { return Err(Bail::InstMapper) };
        let mut sources = Vec::with_capacity(outer.len());
        let mut args = Vec::with_capacity(outer.len());
        for &tp in outer {
            if tp.as_type_parameter().is_this_type() {
                return Err(Bail::InstThis);
            }
            let Some(tps) = tp.symbol() else { return Err(Bail::InstThis) };
            if !self.sym_ok(tps) || self.cached_declared_type(tps) != Some(tp) {
                return Err(Bail::InstThis);
            }
            let Some(mapped) = self.pure_map(mapper, tp) else {
                detail(|| format!("inst-mapper {} {:?} {}", mapper_kind(mapper), of, decl.kind_string()));
                return Err(Bail::InstMapper);
            };
            sources.push(tps);
            args.push(self.canon(mapped, depth + 1)?);
        }
        Ok(CNode::Inst { target: Arc::new(tc), sources: sources.into_boxed_slice(), args: args.into_boxed_slice() })
    }

    fn canon_object_literal(&mut self, t: P<Type>, depth: u32) -> Result<CNode, Bail> {
        let of = t.object_flags();
        if of.intersects(ObjectFlags::FreshLiteral | ObjectFlags::JsxAttributes | ObjectFlags::ReverseMapped) {
            return Err(Bail::ObjLitShape);
        }
        let ot = t.as_object_type();
        if ot.members().is_none() && !ot.properties().is_empty()
            || !ot.signatures().is_empty()
            || !ot.index_infos().is_empty()
        {
            return Err(Bail::ObjLitShape);
        }
        let symbol = t.symbol();
        if symbol.is_some_and(|s| !self.sym_ok(s)) {
            return Err(Bail::ObjLitShape);
        }
        let properties = self.get_properties_of_type(t);
        let mut props = Vec::with_capacity(properties.len());
        for &p in properties {
            let pf = p.flags();
            let cf = p.check_flags();
            if !pf.intersects(SymbolFlags::Transient)
                || !pf.intersects(SymbolFlags::Property)
                || !(cf - CheckFlags::Readonly).is_empty()
            {
                return Err(Bail::ObjLitProp);
            }
            let Some(links) = self.value_symbol_links.try_get_if_id_assigned(p) else { return Err(Bail::ObjLitProp) };
            let Some(pt) = links.resolved_type.get() else { return Err(Bail::ObjLitProp) };
            if links.name_type().is_some() {
                return Err(Bail::ObjLitProp);
            }
            let target = links.target();
            let parent = p.parent();
            if parent.is_some_and(|s| !self.sym_ok(s))
                || target.is_some_and(|s| !self.sym_ok(s))
            {
                return Err(Bail::ObjLitProp);
            }
            props.push(CProp {
                name: p.name(),
                flags: pf - SymbolFlags::Transient,
                check_flags: cf,
                declarations: p.declarations().into(),
                value_declaration: p.value_declaration(),
                parent,
                target,
                t: self.canon(pt, depth + 1)?,
            });
        }
        let keep = ObjectFlags::ObjectLiteral
            | ObjectFlags::ObjectLiteralPatternWithComputedProperties
            | ObjectFlags::JSLiteral
            | ObjectFlags::ArrayLiteral
            | ObjectFlags::ContainsWideningType
            | ObjectFlags::ContainsObjectOrArrayLiteral
            | ObjectFlags::NonInferrableType
            | ObjectFlags::ContainsSpread
            | ObjectFlags::ObjectRestType;
        Ok(CNode::ObjLit { symbol, object_flags: of & keep, props: props.into_boxed_slice() })
    }

    fn rebuild_list(&mut self, cs: &[CRef], depth: u32) -> Option<Vec<P<Type>>> {
        cs.iter().map(|c| self.rebuild(c, depth + 1)).collect()
    }

    fn rebuild_alias(&mut self, alias: &Option<CAlias>, depth: u32) -> Option<Option<P<TypeAlias>>> {
        let Some(a) = alias else { return Some(None) };
        let args = self.rebuild_list(&a.args, depth)?;
        Some(Some(P::new(TypeAlias {
            symbol: std::cell::Cell::new(Some(a.symbol)),
            type_arguments: tsrs_core::ThinSliceCell::new(alloc_vec(args)),
        })))
    }

    pub(crate) fn rebuild(&mut self, c: &CRef, depth: u32) -> Option<P<Type>> {
        let key = Arc::as_ptr(c).addr();
        if let Some(&t) = self.publish.as_ref().and_then(|s| s.rebuild_memo.get(&key)) {
            return Some(t);
        }
        if depth > 120 {
            return None;
        }
        let t = self.rebuild_worker(c, depth)?;
        self.publish_state().rebuild_memo.insert(key, t);
        Some(t)
    }

    fn rebuild_worker(&mut self, c: &CNode, depth: u32) -> Option<P<Type>> {
        Some(match c {
            CNode::Prefix(id) => *self.prefix_types.get(*id as usize - 1)?,
            CNode::Str(s) => self.get_string_literal_type(s),
            CNode::Num(n) => self.get_number_literal_type(*n),
            CNode::Big(b) => self.get_big_int_literal_type(*b),
            CNode::Declared(s) => self.get_declared_type_of_symbol(*s),
            CNode::TypeOf(s) => self.get_type_of_symbol(*s),
            CNode::TypeNode(n) => self.get_type_from_type_node(*n),
            CNode::Ref(s, args) => {
                let target = self.get_declared_type_of_symbol(*s);
                target.try_as_interface_type()?;
                let args = self.rebuild_list(args, depth)?;
                self.create_type_reference(target, &args)
            }
            CNode::Tuple { infos, readonly, args } => {
                let infos: Vec<TupleElementInfo> = infos
                    .iter()
                    .map(|&(flags, labeled_declaration)| TupleElementInfo { flags, labeled_declaration })
                    .collect();
                let target = self.get_tuple_target_type(&infos, *readonly);
                target.try_as_interface_type()?;
                let args = self.rebuild_list(args, depth)?;
                self.create_type_reference(target, &args)
            }
            CNode::Union { types, alias, origin } => {
                let types = self.rebuild_list(types, depth)?;
                let alias = self.rebuild_alias(alias, depth)?;
                let origin = match origin {
                    Some(o) => Some(self.rebuild(o, depth + 1)?),
                    None => None,
                };
                let alias = match alias {
                    Some(a) => AliasArg::Some(a),
                    None => AliasArg::None,
                };
                self.get_union_type_ex(&types, UnionReduction::None, alias, origin)
            }
            CNode::Intersection { types, alias } => {
                let types = self.rebuild_list(types, depth)?;
                let alias = match self.rebuild_alias(alias, depth)? {
                    Some(a) => AliasArg::Some(a),
                    None => AliasArg::None,
                };
                self.get_intersection_type_ex(&types, IntersectionFlags::None, alias)
            }
            CNode::Inst { target, sources, args } => {
                let target = self.rebuild(target, depth + 1)?;
                let sources: Vec<P<Type>> = sources.iter().map(|&s| self.get_declared_type_of_symbol(s)).collect();
                let args = self.rebuild_list(args, depth)?;
                let mapper = new_type_mapper(alloc_vec(sources), alloc_vec(args));
                self.instantiate_type(target, Some(mapper))
            }
            CNode::ObjLit { symbol, object_flags, props } => {
                let mut symbols = Vec::with_capacity(props.len());
                for p in props.iter() {
                    let pt = self.rebuild(&p.t, depth + 1)?;
                    let s = self.new_symbol_ex(p.flags, p.name, p.check_flags);
                    s.set_declarations_static(alloc_vec(p.declarations.to_vec()));
                    s.set_parent(p.parent);
                    s.set_value_declaration(p.value_declaration);
                    let links = self.value_symbol_links.get(s);
                    links.resolved_type.set(Some(pt));
                    links.set_target(p.target);
                    symbols.push(s);
                }
                let members = crate::utilities::create_symbol_table(&symbols)
                    .unwrap_or_else(SymbolTable::new);
                let t = self.new_anonymous_type(*symbol, Some(members), &[], &[], &[]);
                t.object_flags.set(t.object_flags_lazy() | *object_flags);
                t
            }
        })
    }
}

impl Checker {
    /// `mapper.map(tp)` where it can be had without instantiating: the array kinds, and merged and composite mappers
    /// whose intermediate results are type parameters or types without type variables.
    fn pure_map(&mut self, mapper: P<TypeMapper>, tp: P<Type>) -> Option<P<Type>> {
        match mapper.data() {
            TypeMapperData::Simple { source, target } => Some(if source == tp { target } else { tp }),
            TypeMapperData::Array { sources, targets } => {
                Some(sources.iter().position(|&s| s == tp).map_or(tp, |i| targets[i]))
            }
            TypeMapperData::ArrayToSingle { sources, target } => Some(if sources.contains(&tp) { target } else { tp }),
            TypeMapperData::Merged { m1, m2 } => {
                let t1 = self.pure_map(m1, tp)?;
                self.pure_instantiate(t1, m2)
            }
            TypeMapperData::Composite { m1, m2 } => {
                let t1 = self.pure_map(m1, tp)?;
                if t1 != tp { self.pure_instantiate(t1, m2) } else { self.pure_map(m2, tp) }
            }
            _ => None,
        }
    }

    /// `instantiate_type(t, m)` where it needs no instantiation: a type parameter by lookup, a type without type
    /// variables to itself (`could_contain_type_variables` only memoizes a flag).
    fn pure_instantiate(&mut self, t: P<Type>, m: P<TypeMapper>) -> Option<P<Type>> {
        if t.flags().intersects(TypeFlags::TypeParameter) {
            return self.pure_map(m, t);
        }
        (!self.could_contain_type_variables(t)).then_some(t)
    }
}

static DETAIL: Mutex<Option<FxHashMap<String, u64>>> = Mutex::new(None);

fn detail(what: impl FnOnce() -> String) {
    if std::env::var_os("TSRS_PUBLISH_DETAIL").is_some() {
        *DETAIL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_or_insert_with(Default::default)
            .entry(what())
            .or_insert(0) += 1;
    }
}

fn mapper_kind(m: P<TypeMapper>) -> &'static str {
    match m.data() {
        TypeMapperData::Simple { .. } => "simple",
        TypeMapperData::Array { .. } => "array",
        TypeMapperData::ArrayToSingle { .. } => "array-to-single",
        TypeMapperData::Deferred { .. } => "deferred",
        TypeMapperData::Function { .. } => "function",
        TypeMapperData::Merged { .. } => "merged",
        TypeMapperData::Composite { .. } => "composite",
        TypeMapperData::Inference { .. } => "inference",
    }
}

// Shared relation results (`TSRS_SHARE_RELATIONS=1`, off by default: a measured negative result, see
// notes/perf-fast-publish-once.md).
//
// The key is (canonical id of the source, canonical id of the target, relation, intersection state). A canonical id
// is a 128-bit hash of the type's canonical form (`CNode`), so two checkers' types with the same id are the same type
// up to type ids: same binder symbols and nodes, same construction-time types, same structure. A relation result is
// a function of the two types, the relation and the intersection state, except where a limit or the stack shaped it
// (`relation_limit_events`, reported diagnostics, a variance probe in progress), and those results are never
// published (relater_2.rs `recursive_type_related_to`). Racing writers therefore write the same bits; the first
// insert stays.

pub(crate) fn share_relations() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !tsrs_core::compat::go_compatible_history()
            && !std::env::var("TSRS_MAX_MEMORY").is_ok_and(|v| !v.is_empty() && v != "0")
            && matches!(std::env::var("TSRS_SHARE_RELATIONS").ok().as_deref(), Some("1" | "on" | "keyonly"))
    })
}

/// Relations are shared at relater stack depth at most this (`TSRS_SHARE_RELATIONS_DEPTH`, default 0: the outermost
/// comparison, whose hit saves the whole walk below it). Every shared lookup computes two canonical ids.
pub(crate) fn share_relations_depth() -> usize {
    static D: OnceLock<usize> = OnceLock::new();
    *D.get_or_init(|| std::env::var("TSRS_SHARE_RELATIONS_DEPTH").ok().and_then(|v| v.parse().ok()).unwrap_or(0))
}

type RelKey = (u128, u128, u32);

struct RelStats {
    keys: AtomicU64,
    noncanonical: AtomicU64,
    lookups: AtomicU64,
    hits: AtomicU64,
    published: AtomicU64,
    /// Why a type in a relation key had no canonical form (distinct types, not keys).
    bails: [AtomicU64; BAILS],
}

fn rel_stats() -> &'static RelStats {
    static S: OnceLock<RelStats> = OnceLock::new();
    S.get_or_init(|| RelStats {
        keys: AtomicU64::new(0),
        noncanonical: AtomicU64::new(0),
        lookups: AtomicU64::new(0),
        hits: AtomicU64::new(0),
        published: AtomicU64::new(0),
        bails: std::array::from_fn(|_| AtomicU64::new(0)),
    })
}

struct RelStore {
    shards: Box<[Mutex<FxHashMap<RelKey, u32>>]>,
}

fn rel_store() -> &'static RelStore {
    static S: OnceLock<RelStore> = OnceLock::new();
    S.get_or_init(|| RelStore { shards: (0..SHARDS).map(|_| Mutex::new(FxHashMap::default())).collect() })
}

fn rel_shard(k: &RelKey) -> &'static Mutex<FxHashMap<RelKey, u32>> {
    &rel_store().shards[(k.0 as usize ^ (k.1 as usize).rotate_left(17)) % SHARDS]
}

/// `TSRS_SHARE_RELATIONS=keyonly`: compute the keys, never touch the store (measures the id's own cost).
fn key_only() -> bool {
    static K: OnceLock<bool> = OnceLock::new();
    *K.get_or_init(|| std::env::var("TSRS_SHARE_RELATIONS").ok().as_deref() == Some("keyonly"))
}

pub(crate) fn shared_relation_lookup(k: RelKey) -> Option<RelationComparisonResult> {
    if key_only() {
        return None;
    }
    let s = rel_stats();
    s.lookups.fetch_add(1, Ordering::Relaxed);
    let bits = *rel_shard(&k).lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&k)?;
    s.hits.fetch_add(1, Ordering::Relaxed);
    Some(RelationComparisonResult::from_bits_retain(bits))
}

pub(crate) fn shared_relation_publish(k: RelKey, r: RelationComparisonResult) {
    if key_only() {
        return;
    }
    let mut m = rel_shard(&k).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let std::collections::hash_map::Entry::Vacant(e) = m.entry(k) {
        e.insert(r.bits());
        rel_stats().published.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn print_relation_stats() {
    if !share_relations() || std::env::var("TSRS_PUBLISH_STATS").ok().as_deref() != Some("1") {
        return;
    }
    let s = rel_stats();
    let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
    eprintln!(
        "relations: keys={} noncanonical={} lookups={} hits={} published={}",
        n(&s.keys),
        n(&s.noncanonical),
        n(&s.lookups),
        n(&s.hits),
        n(&s.published)
    );
    for i in 0..BAILS {
        if n(&s.bails[i]) > 0 {
            eprintln!("relations: noncanonical type {} = {}", BAIL_NAMES[i], n(&s.bails[i]));
        }
    }
}

impl Checker {
    /// The canonical id of `t` (memoized), None when some part of it has no canonical form.
    pub(crate) fn canon_id(&mut self, t: P<Type>) -> Option<u128> {
        let id = self.canon_id_or_bail(t);
        if let Err(b) = id {
            rel_stats().bails[b as usize].fetch_add(1, Ordering::Relaxed);
        }
        id.ok()
    }

    fn canon_id_or_bail(&mut self, t: P<Type>) -> Result<u128, Bail> {
        if let Some(&id) = self.publish.as_ref().and_then(|s| s.ids.get(&t)) {
            return id;
        }
        self.publish_state().ids_mode = true;
        let r = self.canon(t, 0);
        self.publish_state().ids_mode = false;
        let id = match r {
            Ok(c) => {
                let st = self.publish_state();
                Ok(hash_node(&c, &mut st.node_hashes))
            }
            Err(b) => Err(b),
        };
        self.publish_state().ids.insert(t, id);
        id
    }

    pub(crate) fn shared_relation_key(
        &mut self,
        source: P<Type>,
        target: P<Type>,
        relation: u8,
        intersection_state: u32,
    ) -> Option<RelKey> {
        let s = rel_stats();
        s.keys.fetch_add(1, Ordering::Relaxed);
        let k = (|| Some((self.canon_id(source)?, self.canon_id(target)?, ((relation as u32) << 24) | intersection_state)))();
        if k.is_none() {
            s.noncanonical.fetch_add(1, Ordering::Relaxed);
        }
        k
    }
}

/// A symbol's identity for canonical ids: its address, or for a checker's merged symbol its first declaration's.
fn sym_id(s: P<Symbol>) -> u128 {
    if s.flags().intersects(SymbolFlags::Transient) {
        return (1u128 << 64) | s.declarations()[0].addr() as u128;
    }
    s.addr() as u128
}

fn hash_node(c: &CRef, memo: &mut FxHashMap<usize, u128>) -> u128 {
    let key = Arc::as_ptr(c).addr();
    if let Some(&h) = memo.get(&key) {
        return h;
    }
    let mut b: Vec<u8> = Vec::with_capacity(64);
    let mut push = |b: &mut Vec<u8>, x: u128| b.extend_from_slice(&x.to_le_bytes());
    let mut list = |b: &mut Vec<u8>, cs: &[CRef], memo: &mut FxHashMap<usize, u128>| {
        b.extend_from_slice(&(cs.len() as u32).to_le_bytes());
        for c in cs {
            let h = hash_node(c, memo);
            b.extend_from_slice(&h.to_le_bytes());
        }
    };
    let alias = |b: &mut Vec<u8>, a: &Option<CAlias>, memo: &mut FxHashMap<usize, u128>| match a {
        None => b.push(0),
        Some(a) => {
            b.push(1);
            b.extend_from_slice(&sym_id(a.symbol).to_le_bytes());
            b.extend_from_slice(&(a.args.len() as u32).to_le_bytes());
            for c in a.args.iter() {
                let h = hash_node(c, memo);
                b.extend_from_slice(&h.to_le_bytes());
            }
        }
    };
    match &**c {
        CNode::Prefix(id) => {
            b.push(1);
            push(&mut b, *id as u128);
        }
        CNode::Str(s) => {
            b.push(2);
            b.extend_from_slice(s.as_bytes());
        }
        CNode::Num(n) => {
            b.push(3);
            b.extend_from_slice(&n.0.to_bits().to_le_bytes());
        }
        CNode::Big(x) => {
            b.push(4);
            b.extend_from_slice(format!("{x:?}").as_bytes());
        }
        CNode::Declared(s) => {
            b.push(5);
            push(&mut b, sym_id(*s));
        }
        CNode::TypeOf(s) => {
            b.push(6);
            push(&mut b, sym_id(*s));
        }
        CNode::TypeNode(n) => {
            b.push(7);
            push(&mut b, n.addr() as u128);
        }
        CNode::Ref(s, args) => {
            b.push(8);
            push(&mut b, sym_id(*s));
            list(&mut b, args, memo);
        }
        CNode::Tuple { infos, readonly, args } => {
            b.push(9);
            b.push(*readonly as u8);
            for (f, d) in infos.iter() {
                b.extend_from_slice(&f.bits().to_le_bytes());
                b.extend_from_slice(&(d.map_or(0, |d| d.addr()) as u64).to_le_bytes());
            }
            list(&mut b, args, memo);
        }
        CNode::Union { types, alias: a, origin } => {
            b.push(10);
            list(&mut b, types, memo);
            alias(&mut b, a, memo);
            // The origin changes how a union prints, not what it relates to.
            let _ = origin;
        }
        CNode::Intersection { types, alias: a } => {
            b.push(11);
            list(&mut b, types, memo);
            alias(&mut b, a, memo);
        }
        CNode::Inst { target, sources, args } => {
            b.push(12);
            let h = hash_node(target, memo);
            push(&mut b, h);
            for s in sources.iter() {
                b.extend_from_slice(&sym_id(*s).to_le_bytes());
            }
            list(&mut b, args, memo);
        }
        CNode::ObjLit { symbol, object_flags, props } => {
            b.push(13);
            b.extend_from_slice(&symbol.map_or(0, sym_id).to_le_bytes());
            b.extend_from_slice(&object_flags.bits().to_le_bytes());
            for p in props.iter() {
                b.extend_from_slice(p.name.as_bytes());
                b.push(0);
                b.extend_from_slice(&p.flags.bits().to_le_bytes());
                b.extend_from_slice(&p.check_flags.bits().to_le_bytes());
                b.extend_from_slice(&p.target.map_or(0, sym_id).to_le_bytes());
                b.extend_from_slice(&(p.value_declaration.map_or(0, |d| d.addr()) as u64).to_le_bytes());
                let h = hash_node(&p.t, memo);
                b.extend_from_slice(&h.to_le_bytes());
            }
        }
    }
    let h = xxhash_rust::xxh3::xxh3_128(&b);
    memo.insert(key, h);
    h
}
