//! Cross-checker duplicate-work census (measurement only; branch hill-climb/dupwork-1129, never merged).
//!
//! `TSRS_DUPWORK=<output file>` with `-p tsrs_checker --features tsrs_checker/dupwork` and `--extendedDiagnostics`.
//! Every declaration-level computation (type of a symbol, declared type, signature of a declaration, resolved
//! members, base types, a structured relation) is timed on its miss path and keyed by an identity that is the same
//! in every checker: a declaration node of the shared AST, or a fingerprint over declaration nodes, intrinsic names
//! and literal values. Times are self times: each span excludes the spans nested in it, so the rows add up. At
//! exit the per-checker tables are merged and the report says how much of the measured checker time was spent on a
//! key some other checker also computed.

use crate::checker::Checker;
use crate::types::{ObjectFlags, Type, TypeDataTag, TypeFlags};
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};
use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use tsrs_ast as ast;
use tsrs_ast::{Node, Symbol, SourceFile};
use tsrs_core::P;

pub(crate) fn dupwork_path() -> Option<&'static str> {
    static PATH: OnceLock<Option<String>> = OnceLock::new();
    if !cfg!(feature = "dupwork") {
        return None;
    }
    PATH.get_or_init(|| std::env::var("TSRS_DUPWORK").ok().filter(|v| !v.is_empty() && v != "0"))
        .as_deref()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
#[repr(u8)]
pub enum DKind {
    TypeOfSymbol,
    InstantiatedSymbol,
    DeclaredType,
    Signature,
    MembersDeclared,
    MembersInstantiated,
    MembersUnkeyed,
    BaseTypes,
    Relation,
    RelationUnkeyed,
}

const KIND_NAMES: [&str; 10] = [
    "typeOfSymbol (declared symbol)",
    "typeOfSymbol (instantiated symbol, keyed by target only: upper bound)",
    "declaredTypeOfSymbol",
    "signatureFromDeclaration",
    "resolveStructuredTypeMembers (declared type)",
    "resolveStructuredTypeMembers (instantiation, fingerprinted)",
    "resolveStructuredTypeMembers (no fingerprint)",
    "baseTypes",
    "structuredTypeRelatedTo (fingerprinted pair)",
    "structuredTypeRelatedTo (no fingerprint)",
];

/// Origin, ordered so that max() is the most specific declaration involved.
pub const O_NONE: u8 = 0;
pub const O_LIB: u8 = 1;
pub const O_NODE_MODULES: u8 = 2;
pub const O_PROJECT: u8 = 3;
const ORIGIN_NAMES: [&str; 4] = ["none", "lib", "node_modules", "project"];

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum DKey {
    Node(P<Node>),
    Sym(P<Symbol>),
    Fp(u64),
    /// Not identifiable across checkers; one row per kind for the time.
    Unkeyed,
}

#[derive(Default, Clone, Copy)]
pub struct DStat {
    pub(crate) count: u32,
    pub(crate) self_ns: u64,
    /// Origin of the key's own declaration and the most specific origin the key involves.
    pub(crate) decl_origin: u8,
    pub(crate) involved_origin: u8,
    /// Process-wide time of the first finished computation of this key in this checker.
    pub(crate) first_ns: u64,
}

fn global_now() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

struct Frame {
    start: u64,
    child_ns: u64,
    overhead_ns: u64,
}

pub struct DupWork {
    epoch: Instant,
    stack: Vec<Frame>,
    pub(crate) stats: FxHashMap<(DKind, DKey), DStat>,
    file_origin: FxHashMap<P<SourceFile>, u8>,
    pub(crate) file_ns: u64,
    pub(crate) spans: u64,
    pair_ns: f64,
    pending_end: u64,
    /// Self time of the code under checkSourceFile that is in no span.
    pub(crate) other_ns: u64,
    in_file: bool,
}

pub struct DSpan(());

impl DupWork {
    pub(crate) fn new() -> Box<DupWork> {
        let mut d = Box::new(DupWork {
            epoch: Instant::now(),
            stack: Vec::with_capacity(256),
            stats: FxHashMap::default(),
            file_origin: FxHashMap::default(),
            file_ns: 0,
            spans: 0,
            pair_ns: 0.0,
            pending_end: 0,
            other_ns: 0,
            in_file: false,
        });
        // Calibrate the per-span cost a parent sees beyond the measured bookkeeping.
        d.begin();
        let n = 100_000u64;
        for i in 0..n {
            d.begin();
            let (incl, self_ns) = d.end();
            d.record_raw(DKind::RelationUnkeyed, DKey::Fp(i & 3), incl, self_ns, O_NONE, O_NONE);
        }
        let (incl, _) = d.end();
        d.pair_ns = incl as f64 / n as f64;
        d.stats.clear();
        d.spans = 0;
        d
    }

    #[inline]
    fn now(&self) -> u64 {
        self.epoch.elapsed().as_nanos() as u64
    }

    #[inline]
    pub(crate) fn begin(&mut self) -> DSpan {
        let start = self.now();
        self.stack.push(Frame { start, child_ns: 0, overhead_ns: 0 });
        DSpan(())
    }

    /// Returns (inclusive, self) time with the measured and calibrated bookkeeping removed.
    #[inline]
    fn end(&mut self) -> (u64, u64) {
        let now = self.now();
        self.pending_end = now;
        let f = self.stack.pop().unwrap();
        let raw = now.saturating_sub(f.start);
        let incl = raw.saturating_sub(f.overhead_ns);
        let self_ns = incl.saturating_sub(f.child_ns);
        if let Some(parent) = self.stack.last_mut() {
            parent.child_ns += incl;
            parent.overhead_ns += self.pair_ns as u64;
        }
        self.spans += 1;
        (incl, self_ns)
    }

    fn record_raw(&mut self, kind: DKind, key: DKey, _incl: u64, self_ns: u64, d: u8, i: u8) {
        let s = self.stats.entry((kind, key)).or_default();
        if s.count == 0 {
            s.first_ns = global_now();
        }
        s.count += 1;
        s.self_ns += self_ns;
        s.decl_origin = s.decl_origin.max(d);
        s.involved_origin = s.involved_origin.max(i);
        let now = self.now();
        let spent = now.saturating_sub(self.pending_end);
        if let Some(parent) = self.stack.last_mut() {
            parent.overhead_ns += spent;
        }
    }

}

fn file_origin_of(c: &Checker, sf: P<SourceFile>) -> u8 {
    if c.program.is_source_file_default_library(sf.path()) {
        O_LIB
    } else if sf.file_name().contains("/node_modules/") {
        O_NODE_MODULES
    } else {
        O_PROJECT
    }
}

fn node_origin(c: &mut Checker, node: P<Node>) -> u8 {
    let Some(sf) = ast::get_source_file_of_node(node) else { return O_NONE };
    if let Some(&o) = c.dupwork.as_ref().unwrap().file_origin.get(&sf) {
        return o;
    }
    let o = file_origin_of(c, sf);
    c.dupwork.as_mut().unwrap().file_origin.insert(sf, o);
    o
}

fn symbol_decl(s: P<Symbol>) -> Option<P<Node>> {
    s.declarations().first().copied().or_else(|| s.value_declaration())
}

/// A key for a symbol: its first declaration (shared AST), else the symbol itself (binder symbols are shared;
/// checker-created ones without declarations never repeat across checkers).
fn symbol_key(c: &mut Checker, s: P<Symbol>) -> (DKey, u8) {
    match symbol_decl(s) {
        Some(d) => (DKey::Node(d), node_origin(c, d)),
        None => (DKey::Sym(s), O_NONE),
    }
}

fn h<T: Hash>(state: &mut FxHasher, v: T) {
    v.hash(state);
}

/// Fingerprint of a type from what is the same in every checker; None when it involves a mapper or a type it
/// cannot name. Also returns the most specific origin involved.
pub(crate) fn fingerprint(c: &mut Checker, t: P<Type>, depth: u32) -> Option<(u64, u8)> {
    if depth > 8 {
        return None;
    }
    let mut st = FxHasher::default();
    let mut origin = O_NONE;
    if let Some(alias) = t.alias()
        && let Some(sym) = alias.symbol()
    {
        let d = symbol_decl(sym)?;
        h(&mut st, 1u8);
        h(&mut st, d);
        origin = origin.max(node_origin(c, d));
        for &a in alias.type_arguments() {
            let (f, o) = fingerprint(c, a, depth + 1)?;
            h(&mut st, f);
            origin = origin.max(o);
        }
        return Some((st.finish(), origin));
    }
    let flags = t.flags();
    match t.data_tag() {
        TypeDataTag::Intrinsic => {
            h(&mut st, 2u8);
            h(&mut st, flags.bits());
            h(&mut st, t.as_intrinsic_type().intrinsic_name());
            return Some((st.finish(), O_NONE));
        }
        TypeDataTag::Literal => {
            h(&mut st, 3u8);
            h(&mut st, flags.bits());
            let lt = t.as_literal_type();
            h(&mut st, lt.value());
            h(&mut st, lt.regular_type.get() == Some(t));
            if let Some(sym) = t.symbol() {
                let (k, o) = symbol_key(c, sym);
                h(&mut st, k);
                origin = origin.max(o);
            }
            return Some((st.finish(), origin));
        }
        _ => {}
    }
    if flags.intersects(TypeFlags::UnionOrIntersection) {
        h(&mut st, 4u8);
        h(&mut st, flags.intersects(TypeFlags::Union));
        let mut fps = Vec::with_capacity(t.types().len());
        for &m in t.types() {
            let (f, o) = fingerprint(c, m, depth + 1)?;
            fps.push(f);
            origin = origin.max(o);
        }
        fps.sort_unstable();
        h(&mut st, &fps);
        return Some((st.finish(), origin));
    }
    if flags.intersects(TypeFlags::TypeParameter) {
        if t.mapper().is_some() {
            return None;
        }
        let sym = t.symbol()?;
        let d = symbol_decl(sym)?;
        h(&mut st, 5u8);
        h(&mut st, d);
        return Some((st.finish(), node_origin(c, d)));
    }
    if flags.intersects(TypeFlags::Object) {
        let of = t.object_flags();
        if of.intersects(ObjectFlags::Reference) {
            let target = t.data().as_object_type()?.target.get()?;
            let r = t.data().as_type_reference()?;
            if r.node.get().is_some() {
                return None;
            }
            let args = r.resolved_type_arguments.get()?;
            h(&mut st, 6u8);
            if target == t {
                let d = symbol_decl(t.symbol()?)?;
                h(&mut st, d);
                return Some((st.finish(), node_origin(c, d)));
            }
            match target.symbol() {
                Some(sym) => {
                    let d = symbol_decl(sym)?;
                    h(&mut st, d);
                    origin = origin.max(node_origin(c, d));
                }
                None => {
                    // Tuple targets: no symbol; arity and flags.
                    h(&mut st, target.object_flags().bits());
                    h(&mut st, args.len());
                }
            }
            for &a in args {
                let (f, o) = fingerprint(c, a, depth + 1)?;
                h(&mut st, f);
                origin = origin.max(o);
            }
            return Some((st.finish(), origin));
        }
        if of.intersects(ObjectFlags::ClassOrInterface) {
            let d = symbol_decl(t.symbol()?)?;
            h(&mut st, 7u8);
            h(&mut st, d);
            return Some((st.finish(), node_origin(c, d)));
        }
        if of.intersects(ObjectFlags::Anonymous) && t.mapper().is_none() {
            let d = symbol_decl(t.symbol()?)?;
            h(&mut st, 8u8);
            h(&mut st, d);
            return Some((st.finish(), node_origin(c, d)));
        }
    }
    None
}

#[derive(Default)]
struct GlobalRow {
    /// Per checker: (count, self_ns, first_ns).
    per: Vec<(u32, u64, u64)>,
    decl_origin: u8,
    involved_origin: u8,
}

#[derive(Default)]
struct Global {
    rows: FxHashMap<(DKind, DKey), GlobalRow>,
    checkers: usize,
    file_ns: Vec<u64>,
    other_ns: Vec<u64>,
    spans: u64,
}

static GLOBAL: Mutex<Option<Global>> = Mutex::new(None);

impl Checker {
    pub fn dupwork_enabled() -> bool {
        dupwork_path().is_some()
    }

    #[inline]
    pub(crate) fn dw_on(&self) -> bool {
        cfg!(feature = "dupwork") && self.dupwork.is_some()
    }

    #[inline]
    pub(crate) fn dw_begin(&mut self) -> DSpan {
        self.dupwork.as_mut().unwrap().begin()
    }

    /// Ends a span and records it under `key()`; the key is computed after the work so it sees resolved state,
    /// and its cost is charged to the parent as overhead.
    pub(crate) fn dw_end_symbol(&mut self, _s: DSpan, kind: DKind, sym: P<Symbol>) {
        let (incl, self_ns) = self.dupwork.as_mut().unwrap().end();
        let (key, o) = symbol_key(self, sym);
        let d = self.dupwork.as_mut().unwrap();
        d.record_raw(kind, key, incl, self_ns, o, o);
    }

    pub(crate) fn dw_end_node(&mut self, _s: DSpan, kind: DKind, node: P<Node>) {
        let (incl, self_ns) = self.dupwork.as_mut().unwrap().end();
        let o = node_origin(self, node);
        let d = self.dupwork.as_mut().unwrap();
        d.record_raw(kind, DKey::Node(node), incl, self_ns, o, o);
    }

    pub(crate) fn dw_end_members(&mut self, _s: DSpan, t: P<Type>) {
        let (incl, self_ns) = self.dupwork.as_mut().unwrap().end();
        let of = t.object_flags();
        let declared = t.flags().intersects(TypeFlags::Object)
            && of.intersects(ObjectFlags::ClassOrInterface)
            && t.symbol().is_some();
        let (kind, key, dor, inv) = if declared {
            let (k, o) = symbol_key(self, t.symbol().unwrap());
            (DKind::MembersDeclared, k, o, o)
        } else {
            match fingerprint(self, t, 0) {
                Some((f, o)) => {
                    let ref_target = if t.flags().intersects(TypeFlags::Object) && of.intersects(ObjectFlags::Reference) { t.data().as_object_type().and_then(|o| o.target.get()) } else { None };
                    let dor = if let Some(s) = ref_target.and_then(|x| x.symbol()) {
                        symbol_key(self, s).1
                    } else if let Some(s) = t.alias().and_then(|a| a.symbol()) {
                        symbol_key(self, s).1
                    } else {
                        o
                    };
                    (DKind::MembersInstantiated, DKey::Fp(f), dor, o)
                }
                None => (DKind::MembersUnkeyed, DKey::Unkeyed, O_NONE, O_NONE),
            }
        };
        let d = self.dupwork.as_mut().unwrap();
        d.record_raw(kind, key, incl, self_ns, dor, inv);
    }

    pub(crate) fn dw_end_relation(&mut self, _s: DSpan, kind_bits: u8, source: P<Type>, target: P<Type>) {
        let (incl, self_ns) = self.dupwork.as_mut().unwrap().end();
        let fs = fingerprint(self, source, 0);
        let ft = fingerprint(self, target, 0);
        let (kind, key, o) = match (fs, ft) {
            (Some((a, oa)), Some((b, ob))) => {
                let mut st = FxHasher::default();
                h(&mut st, kind_bits);
                h(&mut st, a);
                h(&mut st, b);
                (DKind::Relation, DKey::Fp(st.finish()), oa.max(ob))
            }
            _ => (DKind::RelationUnkeyed, DKey::Unkeyed, O_NONE),
        };
        let d = self.dupwork.as_mut().unwrap();
        d.record_raw(kind, key, incl, self_ns, o, o);
    }

    pub(crate) fn dw_file_begin(&mut self) -> DSpan {
        let d = self.dupwork.as_mut().unwrap();
        d.in_file = true;
        d.begin()
    }

    pub(crate) fn dw_file_end(&mut self, _s: DSpan) {
        let d = self.dupwork.as_mut().unwrap();
        let (incl, self_ns) = d.end();
        d.file_ns += incl;
        d.other_ns += self_ns;
        d.in_file = false;
    }

    /// Moves this checker's table into the process-wide report (once per checker at the end).
    pub fn dupwork_collect(&mut self) {
        let Some(d) = self.dupwork.take() else { return };
        let mut guard = GLOBAL.lock().unwrap();
        let g = guard.get_or_insert_with(Global::default);
        let idx = g.checkers;
        g.checkers += 1;
        g.file_ns.push(d.file_ns);
        g.other_ns.push(d.other_ns);
        g.spans += d.spans;
        for (k, s) in &d.stats {
            let r = g.rows.entry(*k).or_default();
            if r.per.len() <= idx {
                r.per.resize(idx + 1, (0, 0, 0));
            }
            r.per[idx] = (s.count, s.self_ns, s.first_ns);
            r.decl_origin = r.decl_origin.max(s.decl_origin);
            r.involved_origin = r.involved_origin.max(s.involved_origin);
        }
    }

    pub fn dupwork_write_report() {
        let Some(path) = dupwork_path() else { return };
        let guard = GLOBAL.lock().unwrap();
        let Some(g) = guard.as_ref() else { return };
        let n = g.checkers;
        // Summary cells: (kind, decl origin, involved origin) -> totals.
        #[derive(Default, Clone, Copy)]
        struct Cell {
            keys: u64,
            keys_multi: u64,
            computations: u64,
            ns: u64,
            ns_saved_keep_max: u64,
            ns_saved_keep_min: u64,
            within_repeat: u64,
        }
        let mut cells: FxHashMap<(DKind, u8, u8), Cell> = FxHashMap::default();
        let mut holders = vec![0u64; n + 1];
        let mut per_total = vec![0u64; n];
        let mut per_saved = vec![0u64; n];
        let mut per_origin = vec![[0u64; 4]; n];
        let mut saved_first: FxHashMap<(DKind, u8, u8), u64> = FxHashMap::default();
        let mut holders_ns = vec![0u64; n + 1];
        for ((kind, key), r) in &g.rows {
            let c = cells.entry((*kind, r.decl_origin, r.involved_origin)).or_default();
            for (i, p) in r.per.iter().enumerate() {
                if p.0 > 0 {
                    per_total[i] += p.1;
                    per_origin[i][r.decl_origin as usize] += p.1;
                }
            }
            if !matches!(key, DKey::Unkeyed) && r.per.iter().filter(|p| p.0 > 0).count() > 1 {
                let keeper = r.per.iter().enumerate().filter(|(_, p)| p.0 > 0).min_by_key(|(_, p)| p.2).unwrap().0;
                for (i, p) in r.per.iter().enumerate() {
                    if p.0 > 0 && i != keeper {
                        per_saved[i] += p.1;
                        let c2 = saved_first.entry((*kind, r.decl_origin, r.involved_origin)).or_default();
                        *c2 += p.1;
                    }
                }
            }
            let present: Vec<(u32, u64)> = r.per.iter().map(|p| (p.0, p.1)).filter(|p| p.0 > 0).collect();
            let sum: u64 = present.iter().map(|p| p.1).sum();
            c.computations += present.iter().map(|p| p.0 as u64).sum::<u64>();
            c.ns += sum;
            if matches!(key, DKey::Unkeyed) {
                continue;
            }
            c.keys += 1;
            c.within_repeat += present.iter().filter(|p| p.0 > 1).count() as u64;
            if present.len() > 1 {
                c.keys_multi += 1;
                let max = present.iter().map(|p| p.1).max().unwrap();
                let min = present.iter().map(|p| p.1).min().unwrap();
                c.ns_saved_keep_max += sum - max;
                c.ns_saved_keep_min += sum - min;
            }
            holders[present.len().min(n)] += 1;
            holders_ns[present.len().min(n)] += sum;
        }
        let mut out = String::new();
        let file_total: u64 = g.file_ns.iter().sum();
        let other_total: u64 = g.other_ns.iter().sum();
        let _ = writeln!(out, "# dupwork checkers={n} spans={} check_file_ns_total={file_total} other_self_ns_total={other_total}", g.spans);
        let _ = writeln!(out, "# per-checker check_file_ns: {:?}", g.file_ns);
        for i in 0..n {
            let _ = writeln!(
                out,
                "# checker\t{i}\tspanned_ns={}\tsaved_keep_first_ns={}\tfile_ns={}\tlib_ns={}\tnode_modules_ns={}\tproject_ns={}\tnone_ns={}",
                per_total[i] + g.other_ns[i],
                per_saved[i],
                g.file_ns[i],
                per_origin[i][1],
                per_origin[i][2],
                per_origin[i][3],
                per_origin[i][0]
            );
        }
        let _ = writeln!(out, "kind\tdecl_origin\tinvolved_origin\tkeys\tkeys_in_2plus\tcomputations\tself_ns\tsaved_ns_keep_max\tsaved_ns_keep_min\tchecker_key_pairs_with_repeats\tsaved_ns_keep_first");
        let mut keys: Vec<_> = cells.keys().copied().collect();
        keys.sort();
        for k in keys {
            let c = cells[&k];
            let _ = writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                KIND_NAMES[k.0 as usize],
                ORIGIN_NAMES[k.1 as usize],
                ORIGIN_NAMES[k.2 as usize],
                c.keys,
                c.keys_multi,
                c.computations,
                c.ns,
                c.ns_saved_keep_max,
                c.ns_saved_keep_min,
                c.within_repeat,
                saved_first.get(&k).copied().unwrap_or(0)
            );
        }
        let _ = writeln!(out, "# holders (checkers computing a key): count of keys, self_ns");
        for (i, (&k, &ns)) in holders.iter().zip(holders_ns.iter()).enumerate() {
            if k > 0 {
                let _ = writeln!(out, "# holders\t{i}\t{k}\t{ns}");
            }
        }
        let _ = std::fs::write(path, out);
    }
}
