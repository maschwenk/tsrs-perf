//! Cross-checker copy-in sharing of history-independent checker results (`TSRS_SHARED_RESULTS`).
//!
//! Shares finished conditional-type and type-alias instantiations across checker threads, copied
//! into each consumer checker's own arena and renumbered in creation order (off by default; see
//! `notes/design-copy-in-shared-results.md`).
//!
//! Nothing is shared by pointer across checker arenas: every key and every published value is a
//! canonical DAG over program-arena pointers (`P<Node>`, non-transient binder `P<Symbol>`) and
//! plain literal/flag values. A consumer materializes a published DAG through its own constructors
//! and interning maps, giving every newly created type a sequential `TypeId` in its own arena with
//! zero read-path checks on normal type accesses.
//!
//! Environment switches:
//! - `TSRS_SHARED_RESULTS=0|1|shadow` (default `0`, off).
//!   In `shadow` mode, every shared hit also computes the result locally from scratch and panics
//!   if the materialized type differs from the local result.
//! - `TSRS_SHARED_RESULTS_STATS=1`: print process totals on stderr at exit.
//! - `TSRS_SHARED_RESULTS_MIN_WORK=<n>`: minimum `(types_created + instantiations_done)` required
//!   to publish a result (default `2`).
//! - `TSRS_SHARED_RESULTS_DTS_ONLY=1`: restrict shared roots and referenced declarations to `.d.ts`
//!   files (default `0`, allowing any non-transient binder/AST declaration).
//! - `TSRS_SHARED_RESULTS_CATS=cond|alias|both`: select which categories participate (default `both`).

use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Instant;

use rustc_hash::{FxHashMap, FxHasher};
use tsrs_core::ThinSliceCell;

use crate::*;

const NUM_SHARDS: usize = 64;
const BLOOM_WORDS: usize = 64; // 4096 bits = 512 bytes
const MAX_ENTRIES_PER_SHARD: usize = 4096;
const MAX_ENCODE_NODES: usize = 256;
const MAX_ENCODE_DEPTH: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SharedResultsMode {
    Off,
    On,
    Shadow,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct SharedResultsConfig {
    mode: SharedResultsMode,
    stats: bool,
    min_work: u32,
    dts_only: bool,
    enable_cond: bool,
    enable_alias: bool,
}

fn config() -> SharedResultsConfig {
    static CFG: OnceLock<SharedResultsConfig> = OnceLock::new();
    *CFG.get_or_init(|| {
        let mode = match std::env::var("TSRS_SHARED_RESULTS").as_deref() {
            Ok("1" | "on") => SharedResultsMode::On,
            Ok("shadow") => SharedResultsMode::Shadow,
            _ => SharedResultsMode::Off,
        };
        let stats = mode != SharedResultsMode::Off
            && std::env::var("TSRS_SHARED_RESULTS_STATS").is_ok_and(|v| !v.is_empty() && v != "0");
        let min_work = std::env::var("TSRS_SHARED_RESULTS_MIN_WORK")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2);
        let dts_only =
            std::env::var("TSRS_SHARED_RESULTS_DTS_ONLY").is_ok_and(|v| !v.is_empty() && v != "0");
        let (enable_cond, enable_alias) = match std::env::var("TSRS_SHARED_RESULTS_CATS").as_deref()
        {
            Ok("cond") => (true, false),
            Ok("alias") => (false, true),
            _ => (true, true),
        };
        SharedResultsConfig { mode, stats, min_work, dts_only, enable_cond, enable_alias }
    })
}

pub(crate) fn env_mode() -> SharedResultsMode {
    config().mode
}

// Process-wide telemetry (Relaxed; printed once at process exit).
static COND_LOOKUPS: AtomicU64 = AtomicU64::new(0);
static COND_BLOOM_SKIPS: AtomicU64 = AtomicU64::new(0);
static COND_KEY_FAILS: AtomicU64 = AtomicU64::new(0);
static COND_HITS: AtomicU64 = AtomicU64::new(0);
static COND_MISSES: AtomicU64 = AtomicU64::new(0);
static COND_PUBLISHES: AtomicU64 = AtomicU64::new(0);

static ALIAS_LOOKUPS: AtomicU64 = AtomicU64::new(0);
static ALIAS_BLOOM_SKIPS: AtomicU64 = AtomicU64::new(0);
static ALIAS_KEY_FAILS: AtomicU64 = AtomicU64::new(0);
static ALIAS_HITS: AtomicU64 = AtomicU64::new(0);
static ALIAS_MISSES: AtomicU64 = AtomicU64::new(0);
static ALIAS_PUBLISHES: AtomicU64 = AtomicU64::new(0);

static PUB_SKIP_LOW_WORK: AtomicU64 = AtomicU64::new(0);
static PUB_SKIP_IMPURE: AtomicU64 = AtomicU64::new(0);
static PUB_SKIP_RESULT_UNCANON: AtomicU64 = AtomicU64::new(0);
static PUB_SKIP_KEY_UNCANON: AtomicU64 = AtomicU64::new(0);
static PUB_SKIP_DUPLICATE: AtomicU64 = AtomicU64::new(0);
static PUB_SKIP_FULL: AtomicU64 = AtomicU64::new(0);

// Reject-reason counters for canonicalization diagnostics.
static UNCANON_INTRINSIC: AtomicU64 = AtomicU64::new(0);
static UNCANON_TRANSIENT_SYM: AtomicU64 = AtomicU64::new(0);
static UNCANON_OBJECT_ANON: AtomicU64 = AtomicU64::new(0);
static UNCANON_OBJECT_ANON_NOSYM: AtomicU64 = AtomicU64::new(0);
static UNCANON_OBJECT_ANON_TRANSIENT: AtomicU64 = AtomicU64::new(0);
static UNCANON_OBJECT_ANON_FUNC: AtomicU64 = AtomicU64::new(0);
static UNCANON_OBJECT_ANON_INST: AtomicU64 = AtomicU64::new(0);
static UNCANON_OBJECT_ANON_OTHER: AtomicU64 = AtomicU64::new(0);
static UNCANON_OBJECT_FLAGS: AtomicU64 = AtomicU64::new(0);
static UNCANON_DEFERRED_REF: AtomicU64 = AtomicU64::new(0);
static UNCANON_CONDITIONAL: AtomicU64 = AtomicU64::new(0);
static UNCANON_OTHER_KIND: AtomicU64 = AtomicU64::new(0);
static UNCANON_DTS_FILTER: AtomicU64 = AtomicU64::new(0);
static UNCANON_LIMIT_OR_CYCLE: AtomicU64 = AtomicU64::new(0);
static UNCANON_CACHED_HIT: AtomicU64 = AtomicU64::new(0);

static SAVED_INSTS: AtomicU64 = AtomicU64::new(0);
static SAVED_TYPES: AtomicU64 = AtomicU64::new(0);
static HIT_COPIED_NODES: AtomicU64 = AtomicU64::new(0);
static SHADOW_CHECKS: AtomicU64 = AtomicU64::new(0);

static NS_KEY_ENCODE: AtomicU64 = AtomicU64::new(0);
static NS_LOOKUP_LOCK: AtomicU64 = AtomicU64::new(0);
static NS_MATERIALIZE: AtomicU64 = AtomicU64::new(0);
static NS_PUBLISH: AtomicU64 = AtomicU64::new(0);

#[inline]
fn bump(stats: bool, c: &AtomicU64, n: u64) {
    if stats {
        // Relaxed: telemetry counter only read once at process exit after worker threads join.
        c.fetch_add(n, Ordering::Relaxed);
    }
}

#[inline]
fn load(c: &AtomicU64) -> u64 {
    // Relaxed: called at process exit after all checker threads have joined.
    c.load(Ordering::Relaxed)
}

/// Per-checker state allocated only when `TSRS_SHARED_RESULTS` is enabled (`None` when off).
pub(crate) struct CheckerSharedState {
    pub(crate) mode: SharedResultsMode,
    pub(crate) store: &'static SharedResults,
    pub(crate) materializing: u32,
    pub(crate) uncanon: FxHashSet<P<Type>>,
    guard_stack: Vec<PublishGuard>,
    shadow_stack: Vec<P<Type>>,
}

impl CheckerSharedState {
    pub(crate) fn new_for_program(program: &'static dyn Program) -> Option<Box<Self>> {
        let mode = env_mode();
        if mode == SharedResultsMode::Off {
            return None;
        }
        let store = program.shared_results()?;
        Some(Box::new(Self {
            mode,
            store,
            materializing: 0,
            uncanon: FxHashSet::default(),
            guard_stack: Vec::new(),
            shadow_stack: Vec::new(),
        }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum ShareCat {
    Cond,
    Alias,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct CanonId(u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum CanonIntrinsic {
    Any,
    Unknown,
    String,
    Number,
    BigInt,
    Boolean,
    ESSymbol,
    Void,
    Never,
    Undefined,
    Null,
    NonPrimitive,
    RegularFalse,
    False,
    RegularTrue,
    True,
    UndefinedWidening,
    NullWidening,
    Missing,
    Optional,
    EmptyObject,
    EmptyTypeLiteral,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct CanonAlias {
    symbol: P<Symbol>,
    type_arguments: Box<[CanonId]>,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum CanonNode {
    Intrinsic(CanonIntrinsic),
    StringLiteral { value: Box<str>, fresh: bool },
    NumberLiteral { bits: u64, fresh: bool },
    BigIntLiteral { negative: bool, base10: Box<str>, fresh: bool },
    EnumLiteral { symbol: P<Symbol>, fresh: bool },
    DeclaredEnum(P<Symbol>),
    UniqueESSymbol(P<Symbol>),
    DeclaredTypeParam(P<Symbol>),
    ThisTypeParam(P<Symbol>),
    DeclaredInterface(P<Symbol>),
    TupleTarget { element_infos: Box<[(ElementFlags, Option<P<Node>>)]>, readonly: bool },
    TypeReference { target: CanonId, args: Box<[CanonId]>, alias: Option<CanonAlias> },
    Union { types: Box<[CanonId]>, alias: Option<CanonAlias> },
    Intersection { types: Box<[CanonId]>, alias: Option<CanonAlias> },
    Index { target: CanonId, flags: IndexFlags },
    IndexedAccess { object: CanonId, index: CanonId, flags: AccessFlags, alias: Option<CanonAlias> },
    TemplateLiteral { texts: Box<[Box<str>]>, types: Box<[CanonId]> },
    StringMapping { symbol: P<Symbol>, target: CanonId },
    TypeNodeObject(P<Node>),
    InstantiatedObject { decl: P<Node>, args: Box<[CanonId]>, alias: Option<CanonAlias> },
    SymbolValueType(P<Symbol>),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum KeyRoot {
    Cond { root_node: P<Node>, for_constraint: bool },
    Alias { symbol: P<Symbol> },
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct CanonKey {
    root: KeyRoot,
    alias: Option<CanonAlias>,
    args: Box<[CanonId]>,
    nodes: Box<[CanonNode]>,
}

struct CanonEntry {
    root: CanonId,
    nodes: Box<[CanonNode]>,
    producer_insts: u32,
    producer_types: u32,
}

/// Program-scoped store of finished, history-independent checker results.
pub struct SharedResults {
    bloom: [AtomicU64; BLOOM_WORDS],
    shards: [RwLock<FxHashMap<CanonKey, Arc<CanonEntry>>>; NUM_SHARDS],
}

impl Default for SharedResults {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedResults {
    pub fn new() -> Self {
        Self {
            bloom: std::array::from_fn(|_| AtomicU64::new(0)),
            shards: std::array::from_fn(|_| RwLock::new(FxHashMap::default())),
        }
    }

    #[inline]
    fn root_bloom_pos(root_ptr_key: u64) -> (usize, u64) {
        let mut h = FxHasher::default();
        root_ptr_key.hash(&mut h);
        let bit = (h.finish() as usize) & (BLOOM_WORDS * 64 - 1);
        (bit >> 6, 1u64 << (bit & 63))
    }

    #[inline]
    fn bloom_may_contain(&self, root_ptr_key: u64) -> bool {
        let (word, mask) = Self::root_bloom_pos(root_ptr_key);
        // Relaxed: advisory Bloom filter only; misses fall back to local evaluation, and hits acquire shard RwLock.
        self.bloom[word].load(Ordering::Relaxed) & mask != 0
    }

    #[inline]
    fn bloom_insert(&self, root_ptr_key: u64) {
        let (word, mask) = Self::root_bloom_pos(root_ptr_key);
        // Relaxed: set after shard RwLock release; consumers always synchronize through the shard RwLock on lookup.
        self.bloom[word].fetch_or(mask, Ordering::Relaxed);
    }

    #[inline]
    fn key_shard(key: &CanonKey) -> usize {
        let mut h = FxHasher::default();
        key.hash(&mut h);
        (h.finish() as usize) & (NUM_SHARDS - 1)
    }

    fn get(&self, key: &CanonKey) -> Option<Arc<CanonEntry>> {
        let shard = Self::key_shard(key);
        let guard = self.shards[shard].read().unwrap();
        guard.get(key).cloned()
    }

    fn insert(&self, root_ptr_key: u64, key: CanonKey, entry: Arc<CanonEntry>) -> InsertOutcome {
        let shard = Self::key_shard(&key);
        let mut guard = self.shards[shard].write().unwrap();
        if guard.contains_key(&key) {
            return InsertOutcome::Duplicate;
        }
        if guard.len() >= MAX_ENTRIES_PER_SHARD {
            return InsertOutcome::Full;
        }
        guard.insert(key, entry);
        drop(guard);
        self.bloom_insert(root_ptr_key);
        InsertOutcome::Inserted
    }
}

enum InsertOutcome {
    Inserted,
    Duplicate,
    Full,
}

fn node_is_dts(node: P<Node>) -> bool {
    ast::get_source_file_of_node(node).is_some_and(|sf| sf.is_declaration_file())
}

fn symbol_is_dts(sym: P<Symbol>) -> bool {
    sym.value_declaration().or_else(|| sym.declarations().first().copied()).is_some_and(node_is_dts)
}

#[derive(Clone, Copy)]
enum UncanonReason {
    Intrinsic,
    TransientSym,
    ObjectAnon,
    ObjectFlags,
    DeferredRef,
    Conditional,
    OtherKind,
    DtsFilter,
    LimitOrCycle,
    Cached,
}

fn record_uncanon(stats: bool, r: UncanonReason) {
    if !stats {
        return;
    }
    let counter = match r {
        UncanonReason::Intrinsic => &UNCANON_INTRINSIC,
        UncanonReason::TransientSym => &UNCANON_TRANSIENT_SYM,
        UncanonReason::ObjectAnon => &UNCANON_OBJECT_ANON,
        UncanonReason::ObjectFlags => &UNCANON_OBJECT_FLAGS,
        UncanonReason::DeferredRef => &UNCANON_DEFERRED_REF,
        UncanonReason::Conditional => &UNCANON_CONDITIONAL,
        UncanonReason::OtherKind => &UNCANON_OTHER_KIND,
        UncanonReason::DtsFilter => &UNCANON_DTS_FILTER,
        UncanonReason::LimitOrCycle => &UNCANON_LIMIT_OR_CYCLE,
        UncanonReason::Cached => &UNCANON_CACHED_HIT,
    };
    // Relaxed: telemetry counter only read once at process exit after worker threads join.
    counter.fetch_add(1, Ordering::Relaxed);
}

struct Encoder {
    nodes: Vec<CanonNode>,
    hashes: Vec<u64>,
    seen: FxHashMap<P<Type>, CanonId>,
    visiting: Vec<P<Type>>,
    dts_only: bool,
    for_key: bool,
    fail: Option<UncanonReason>,
}

impl Encoder {
    fn new(dts_only: bool, for_key: bool) -> Self {
        Self {
            nodes: Vec::with_capacity(16),
            hashes: Vec::with_capacity(16),
            seen: FxHashMap::default(),
            visiting: Vec::new(),
            dts_only,
            for_key,
            fail: None,
        }
    }

    fn fail(&mut self, r: UncanonReason) -> Option<CanonId> {
        if self.fail.is_none() {
            self.fail = Some(r);
        }
        None
    }

    fn push_node(&mut self, t: P<Type>, node: CanonNode, structural_hash: u64) -> Option<CanonId> {
        if self.nodes.len() >= MAX_ENCODE_NODES {
            return self.fail(UncanonReason::LimitOrCycle);
        }
        let id = CanonId(self.nodes.len() as u32);
        self.nodes.push(node);
        self.hashes.push(structural_hash);
        self.seen.insert(t, id);
        Some(id)
    }

    fn encode_alias(
        &mut self,
        c: &mut Checker,
        alias: Option<P<TypeAlias>>,
        depth: usize,
    ) -> Result<Option<CanonAlias>, ()> {
        let Some(a) = alias else {
            return Ok(None);
        };
        let Some(sym) = a.symbol() else {
            return Ok(None);
        };
        if sym.flags().intersects(SymbolFlags::Transient) {
            self.fail(UncanonReason::TransientSym);
            return Err(());
        }
        if self.dts_only && !symbol_is_dts(sym) {
            self.fail(UncanonReason::DtsFilter);
            return Err(());
        }
        let raw_args = a.type_arguments();
        let mut args = Vec::with_capacity(raw_args.len());
        for &arg in raw_args {
            let Some(id) = self.encode_type(c, arg, depth + 1) else {
                return Err(());
            };
            args.push(id);
        }
        Ok(Some(CanonAlias { symbol: sym, type_arguments: args.into_boxed_slice() }))
    }

    fn hash_alias(&self, alias: Option<&CanonAlias>, h: &mut FxHasher) {
        if let Some(a) = alias {
            1u8.hash(h);
            a.symbol.hash(h);
            a.type_arguments.len().hash(h);
            for &id in &a.type_arguments {
                self.hashes[id.0 as usize].hash(h);
            }
        } else {
            0u8.hash(h);
        }
    }

    fn encode_type(&mut self, c: &mut Checker, t: P<Type>, depth: usize) -> Option<CanonId> {
        if let Some(&id) = self.seen.get(&t) {
            return Some(id);
        }
        if c.shared_results_state.as_ref().is_some_and(|s| s.uncanon.contains(&t)) {
            return self.fail(UncanonReason::Cached);
        }
        if depth >= MAX_ENCODE_DEPTH || self.nodes.len() >= MAX_ENCODE_NODES {
            return self.fail(UncanonReason::LimitOrCycle);
        }
        if self.visiting.contains(&t) {
            return self.fail(UncanonReason::LimitOrCycle);
        }

        // Fast-path exact checker singletons first (avoids misclassifying `boolean`,
        // `silent_never_type`, `error_type`, `wildcard_type`, `empty_object_type`, etc.).
        if let Some(intr) = match_singleton_intrinsic(c, t) {
            let mut h = FxHasher::default();
            0u8.hash(&mut h);
            intr.hash(&mut h);
            return self.push_node(t, CanonNode::Intrinsic(intr), h.finish());
        }

        self.visiting.push(t);
        let prev_fail = self.fail;
        self.fail = None;
        let res = self.encode_type_inner(c, t, depth);
        self.visiting.pop();
        if res.is_none() {
            if !matches!(self.fail, Some(UncanonReason::LimitOrCycle))
                && let Some(s) = c.shared_results_state.as_mut()
            {
                s.uncanon.insert(t);
            }
            if prev_fail.is_some() {
                self.fail = prev_fail;
            }
        }
        res
    }

    fn encode_type_inner(&mut self, c: &mut Checker, t: P<Type>, depth: usize) -> Option<CanonId> {
        match t.data() {
            TypeData::Intrinsic(_) => {
                // Any intrinsic not matched by `match_singleton_intrinsic` (error, wildcard,
                // auto, blocked_string, unresolved, silent_never, unique_literal, etc.).
                self.fail(UncanonReason::Intrinsic)
            }
            TypeData::Literal(d) => {
                if t.alias().is_some() {
                    return self.fail(UncanonReason::OtherKind);
                }
                let fresh = is_fresh_literal_type(t);
                if t.flags().intersects(TypeFlags::EnumLiteral | TypeFlags::Enum) {
                    let Some(sym) = t.symbol() else {
                        return self.fail(UncanonReason::OtherKind);
                    };
                    if sym.flags().intersects(SymbolFlags::Transient)
                        || !sym.flags().intersects(SymbolFlags::EnumMember)
                    {
                        return self.fail(UncanonReason::TransientSym);
                    }
                    let expected = if fresh { d.regular_type() } else { Some(t) };
                    if expected.is_none()
                        || c.declared_type_links.get(sym).declared_type.get() != expected
                    {
                        return self.fail(UncanonReason::OtherKind);
                    }
                    if self.dts_only && !symbol_is_dts(sym) {
                        return self.fail(UncanonReason::DtsFilter);
                    }
                    let mut h = FxHasher::default();
                    4u8.hash(&mut h);
                    sym.hash(&mut h);
                    fresh.hash(&mut h);
                    return self.push_node(
                        t,
                        CanonNode::EnumLiteral { symbol: sym, fresh },
                        h.finish(),
                    );
                }
                if t.symbol().is_some() {
                    return self.fail(UncanonReason::OtherKind);
                }
                match d.value() {
                    Some(LiteralValue::String(s)) => {
                        let mut h = FxHasher::default();
                        1u8.hash(&mut h);
                        s.hash(&mut h);
                        fresh.hash(&mut h);
                        self.push_node(
                            t,
                            CanonNode::StringLiteral { value: Box::from(s), fresh },
                            h.finish(),
                        )
                    }
                    Some(LiteralValue::Number(n)) => {
                        let bits = n.0.to_bits();
                        let mut h = FxHasher::default();
                        2u8.hash(&mut h);
                        bits.hash(&mut h);
                        fresh.hash(&mut h);
                        self.push_node(t, CanonNode::NumberLiteral { bits, fresh }, h.finish())
                    }
                    Some(LiteralValue::BigInt(b)) => {
                        let mut h = FxHasher::default();
                        3u8.hash(&mut h);
                        b.negative.hash(&mut h);
                        b.base10_value.hash(&mut h);
                        fresh.hash(&mut h);
                        self.push_node(
                            t,
                            CanonNode::BigIntLiteral {
                                negative: b.negative,
                                base10: Box::from(b.base10_value),
                                fresh,
                            },
                            h.finish(),
                        )
                    }
                    _ => self.fail(UncanonReason::OtherKind),
                }
            }
            TypeData::UniqueESSymbol(_) => {
                if t.alias().is_some() {
                    return self.fail(UncanonReason::OtherKind);
                }
                let Some(sym) = t.symbol() else {
                    return self.fail(UncanonReason::OtherKind);
                };
                if sym.flags().intersects(SymbolFlags::Transient) {
                    return self.fail(UncanonReason::TransientSym);
                }
                if c.unique_es_symbol_types.get(&sym).copied() != Some(t) {
                    return self.fail(UncanonReason::OtherKind);
                }
                if self.dts_only && !symbol_is_dts(sym) {
                    return self.fail(UncanonReason::DtsFilter);
                }
                let mut h = FxHasher::default();
                5u8.hash(&mut h);
                sym.hash(&mut h);
                self.push_node(t, CanonNode::UniqueESSymbol(sym), h.finish())
            }
            TypeData::TypeParameter(d) => {
                if t.alias().is_some()
                    || d.target.get().is_some()
                    || d.mapper.get().is_some()
                    || d.is_distributed.get()
                {
                    return self.fail(UncanonReason::OtherKind);
                }
                let Some(sym) = t.symbol() else {
                    return self.fail(UncanonReason::OtherKind);
                };
                if sym.flags().intersects(SymbolFlags::Transient) {
                    return self.fail(UncanonReason::TransientSym);
                }
                if self.dts_only && !symbol_is_dts(sym) {
                    return self.fail(UncanonReason::DtsFilter);
                }
                if d.is_this_type.get() {
                    if !sym.flags().intersects(SymbolFlags::Class | SymbolFlags::Interface)
                        || c.declared_type_links
                            .get(sym)
                            .declared_type
                            .get()
                            .and_then(|dt| dt.as_interface_type().this_type())
                            != Some(t)
                    {
                        return self.fail(UncanonReason::OtherKind);
                    }
                    let mut h = FxHasher::default();
                    6u8.hash(&mut h);
                    sym.hash(&mut h);
                    self.push_node(t, CanonNode::ThisTypeParam(sym), h.finish())
                } else {
                    // Reject cloned type parameters (e.g. `clone_type_parameter`) whose symbol
                    // matches a declared type parameter but whose identity is distinct.
                    if !sym.flags().intersects(SymbolFlags::TypeParameter)
                        || c.declared_type_links.get(sym).declared_type.get() != Some(t)
                    {
                        return self.fail(UncanonReason::OtherKind);
                    }
                    let mut h = FxHasher::default();
                    7u8.hash(&mut h);
                    sym.hash(&mut h);
                    self.push_node(t, CanonNode::DeclaredTypeParam(sym), h.finish())
                }
            }
            TypeData::Interface(_) => {
                if t.alias().is_some()
                    || t.object_flags().intersects(
                        ObjectFlags::Tuple
                            | ObjectFlags::IsClassInstanceClone
                            | ObjectFlags::Instantiated
                            | ObjectFlags::FreshLiteral,
                    )
                {
                    return self.fail(UncanonReason::ObjectFlags);
                }
                let Some(sym) = t.symbol() else {
                    return self.fail(UncanonReason::ObjectAnon);
                };
                if sym.flags().intersects(SymbolFlags::Transient)
                    || !sym.flags().intersects(SymbolFlags::Class | SymbolFlags::Interface)
                {
                    return self.fail(UncanonReason::TransientSym);
                }
                if c.declared_type_links.get(sym).declared_type.get() != Some(t) {
                    return self.fail(UncanonReason::ObjectFlags);
                }
                if self.dts_only && !symbol_is_dts(sym) {
                    return self.fail(UncanonReason::DtsFilter);
                }
                let mut h = FxHasher::default();
                8u8.hash(&mut h);
                sym.hash(&mut h);
                self.push_node(t, CanonNode::DeclaredInterface(sym), h.finish())
            }
            TypeData::Tuple(d) => {
                if t.alias().is_some() {
                    return self.fail(UncanonReason::OtherKind);
                }
                let infos = d.element_infos();
                let mut enc_infos = Vec::with_capacity(infos.len());
                let mut h = FxHasher::default();
                9u8.hash(&mut h);
                let readonly = d.is_readonly();
                readonly.hash(&mut h);
                for info in infos {
                    if let Some(decl) = info.labeled_declaration
                        && self.dts_only
                        && !node_is_dts(decl)
                    {
                        return self.fail(UncanonReason::DtsFilter);
                    }
                    info.flags.hash(&mut h);
                    info.labeled_declaration.hash(&mut h);
                    enc_infos.push((info.flags, info.labeled_declaration));
                }
                self.push_node(
                    t,
                    CanonNode::TupleTarget {
                        element_infos: enc_infos.into_boxed_slice(),
                        readonly,
                    },
                    h.finish(),
                )
            }
            TypeData::TypeReference(d) => {
                if d.node.get().is_some() {
                    return self.fail(UncanonReason::DeferredRef);
                }
                let bad_flags = ObjectFlags::FreshLiteral
                    | ObjectFlags::ArrayLiteral
                    | ObjectFlags::ObjectLiteral
                    | ObjectFlags::IsClassInstanceClone
                    | ObjectFlags::SingleSignatureType
                    | ObjectFlags::ReverseMapped
                    | ObjectFlags::EvolvingArray
                    | ObjectFlags::FromTypeNode;
                if t.object_flags().intersects(bad_flags) {
                    return self.fail(UncanonReason::ObjectFlags);
                }
                let Some(target_ty) = d.target.get() else {
                    return self.fail(UncanonReason::OtherKind);
                };
                let Some(raw_args) = d.resolved_type_arguments.get() else {
                    return self.fail(UncanonReason::DeferredRef);
                };
                let target = self.encode_type(c, target_ty, depth + 1)?;
                let mut args = Vec::with_capacity(raw_args.len());
                for &arg in raw_args {
                    args.push(self.encode_type(c, arg, depth + 1)?);
                }
                let alias = self.encode_alias(c, t.alias(), depth + 1).ok()?;
                let mut h = FxHasher::default();
                10u8.hash(&mut h);
                self.hashes[target.0 as usize].hash(&mut h);
                args.len().hash(&mut h);
                for &a in &args {
                    self.hashes[a.0 as usize].hash(&mut h);
                }
                self.hash_alias(alias.as_ref(), &mut h);
                self.push_node(
                    t,
                    CanonNode::TypeReference { target, args: args.into_boxed_slice(), alias },
                    h.finish(),
                )
            }
            TypeData::Union(d) => {
                if d.origin().is_some() {
                    return self.fail(UncanonReason::OtherKind);
                }
                if let Some(sym) = t.symbol() {
                    if !sym.flags().intersects(SymbolFlags::Transient)
                        && sym.flags().intersects(SymbolFlags::Enum)
                        && t.alias().is_none()
                        && c.declared_type_links.get(sym).declared_type.get() == Some(t)
                    {
                        if self.dts_only && !symbol_is_dts(sym) {
                            return self.fail(UncanonReason::DtsFilter);
                        }
                        let mut h = FxHasher::default();
                        11u8.hash(&mut h);
                        sym.hash(&mut h);
                        return self.push_node(t, CanonNode::DeclaredEnum(sym), h.finish());
                    }
                    return self.fail(UncanonReason::OtherKind);
                }
                let raw_types = d.types();
                if raw_types.len() > MAX_ENCODE_NODES {
                    return self.fail(UncanonReason::LimitOrCycle);
                }
                let mut types = Vec::with_capacity(raw_types.len());
                for &u in raw_types {
                    types.push(self.encode_type(c, u, depth + 1)?);
                }
                if self.for_key {
                    // Canonicalize union constituent order by structural hash so two checkers
                    // with different TypeId tie-breakers produce identical lookup keys.
                    types.sort_by_key(|id| self.hashes[id.0 as usize]);
                }
                let alias = self.encode_alias(c, t.alias(), depth + 1).ok()?;
                let mut h = FxHasher::default();
                12u8.hash(&mut h);
                types.len().hash(&mut h);
                for &u in &types {
                    self.hashes[u.0 as usize].hash(&mut h);
                }
                self.hash_alias(alias.as_ref(), &mut h);
                self.push_node(
                    t,
                    CanonNode::Union { types: types.into_boxed_slice(), alias },
                    h.finish(),
                )
            }
            TypeData::Intersection(d) => {
                if t.symbol().is_some() {
                    return self.fail(UncanonReason::OtherKind);
                }
                let raw_types = d.types();
                if raw_types.len() > MAX_ENCODE_NODES {
                    return self.fail(UncanonReason::LimitOrCycle);
                }
                let mut types = Vec::with_capacity(raw_types.len());
                for &u in raw_types {
                    types.push(self.encode_type(c, u, depth + 1)?);
                }
                let alias = self.encode_alias(c, t.alias(), depth + 1).ok()?;
                let mut h = FxHasher::default();
                13u8.hash(&mut h);
                types.len().hash(&mut h);
                for &u in &types {
                    self.hashes[u.0 as usize].hash(&mut h);
                }
                self.hash_alias(alias.as_ref(), &mut h);
                self.push_node(
                    t,
                    CanonNode::Intersection { types: types.into_boxed_slice(), alias },
                    h.finish(),
                )
            }
            TypeData::Index(d) => {
                if t.alias().is_some() {
                    return self.fail(UncanonReason::OtherKind);
                }
                let Some(target_ty) = d.target.get() else {
                    return self.fail(UncanonReason::OtherKind);
                };
                let target = self.encode_type(c, target_ty, depth + 1)?;
                let flags = d.index_flags.get();
                let mut h = FxHasher::default();
                14u8.hash(&mut h);
                self.hashes[target.0 as usize].hash(&mut h);
                flags.hash(&mut h);
                self.push_node(t, CanonNode::Index { target, flags }, h.finish())
            }
            TypeData::IndexedAccess(d) => {
                let (Some(obj_ty), Some(idx_ty)) = (d.object_type.get(), d.index_type.get()) else {
                    return self.fail(UncanonReason::OtherKind);
                };
                let object = self.encode_type(c, obj_ty, depth + 1)?;
                let index = self.encode_type(c, idx_ty, depth + 1)?;
                let flags = d.access_flags.get();
                let alias = self.encode_alias(c, t.alias(), depth + 1).ok()?;
                let mut h = FxHasher::default();
                15u8.hash(&mut h);
                self.hashes[object.0 as usize].hash(&mut h);
                self.hashes[index.0 as usize].hash(&mut h);
                flags.hash(&mut h);
                self.hash_alias(alias.as_ref(), &mut h);
                self.push_node(
                    t,
                    CanonNode::IndexedAccess { object, index, flags, alias },
                    h.finish(),
                )
            }
            TypeData::TemplateLiteral(d) => {
                if t.alias().is_some() {
                    return self.fail(UncanonReason::OtherKind);
                }
                let raw_texts = d.texts();
                let raw_types = d.types();
                let mut types = Vec::with_capacity(raw_types.len());
                for &u in raw_types {
                    types.push(self.encode_type(c, u, depth + 1)?);
                }
                let texts: Box<[Box<str>]> = raw_texts.iter().map(|&s| Box::from(s)).collect();
                let mut h = FxHasher::default();
                16u8.hash(&mut h);
                for s in &texts {
                    s.hash(&mut h);
                }
                for &u in &types {
                    self.hashes[u.0 as usize].hash(&mut h);
                }
                self.push_node(
                    t,
                    CanonNode::TemplateLiteral { texts, types: types.into_boxed_slice() },
                    h.finish(),
                )
            }
            TypeData::StringMapping(d) => {
                if t.alias().is_some() {
                    return self.fail(UncanonReason::OtherKind);
                }
                let (Some(sym), Some(target_ty)) = (t.symbol(), d.target.get()) else {
                    return self.fail(UncanonReason::OtherKind);
                };
                if sym.flags().intersects(SymbolFlags::Transient) {
                    return self.fail(UncanonReason::TransientSym);
                }
                let target = self.encode_type(c, target_ty, depth + 1)?;
                let mut h = FxHasher::default();
                17u8.hash(&mut h);
                sym.hash(&mut h);
                self.hashes[target.0 as usize].hash(&mut h);
                self.push_node(t, CanonNode::StringMapping { symbol: sym, target }, h.finish())
            }
            TypeData::Object(_) | TypeData::Mapped(_) => self.encode_object_or_mapped(c, t, depth),
            TypeData::Conditional(_) => self.fail(UncanonReason::Conditional),
            TypeData::InstantiationExpression(_)
            | TypeData::ReverseMapped(_)
            | TypeData::EvolvingArray(_)
            | TypeData::Substitution(_) => self.fail(UncanonReason::OtherKind),
        }
    }

    fn encode_object_or_mapped(
        &mut self,
        c: &mut Checker,
        t: P<Type>,
        depth: usize,
    ) -> Option<CanonId> {
        let disallowed = ObjectFlags::ObjectLiteral
            | ObjectFlags::FreshLiteral
            | ObjectFlags::JsxAttributes
            | ObjectFlags::JSLiteral
            | ObjectFlags::ArrayLiteral
            | ObjectFlags::ReverseMapped
            | ObjectFlags::EvolvingArray
            | ObjectFlags::InstantiationExpressionType
            | ObjectFlags::SingleSignatureType
            | ObjectFlags::IsClassInstanceClone
            | ObjectFlags::ObjectRestType
            | ObjectFlags::ContainsSpread;
        let of = t.object_flags();
        if of.intersects(disallowed) {
            return self.fail(UncanonReason::ObjectFlags);
        }

        if of.intersects(ObjectFlags::Instantiated) {
            let (Some(target), Some(mapper)) = (t.object_target(), t.mapper()) else {
                bump(config().stats, &UNCANON_OBJECT_ANON_INST, 1);
                return self.fail(UncanonReason::ObjectAnon);
            };
            let Some(decl) = type_node_object_decl(c, target) else {
                bump(config().stats, &UNCANON_OBJECT_ANON_INST, 1);
                return self.fail(UncanonReason::ObjectAnon);
            };
            if self.dts_only && !node_is_dts(decl) {
                return self.fail(UncanonReason::DtsFilter);
            }
            let Some(outer_params) = c.type_node_links.get(decl).outer_type_parameters() else {
                bump(config().stats, &UNCANON_OBJECT_ANON_INST, 1);
                return self.fail(UncanonReason::ObjectAnon);
            };
            let mut args = Vec::with_capacity(outer_params.len());
            for &tp in outer_params {
                let mapped = mapper.map(c, tp);
                args.push(self.encode_type(c, mapped, depth + 1)?);
            }
            let alias = self.encode_alias(c, t.alias(), depth + 1).ok()?;
            let mut h = FxHasher::default();
            19u8.hash(&mut h);
            decl.hash(&mut h);
            args.len().hash(&mut h);
            for &a in &args {
                self.hashes[a.0 as usize].hash(&mut h);
            }
            self.hash_alias(alias.as_ref(), &mut h);
            return self.push_node(
                t,
                CanonNode::InstantiatedObject { decl, args: args.into_boxed_slice(), alias },
                h.finish(),
            );
        }

        // Uninstantiated TypeNode-backed anonymous or mapped object type.
        if let Some(decl) = type_node_object_decl(c, t) {
            if self.dts_only && !node_is_dts(decl) {
                return self.fail(UncanonReason::DtsFilter);
            }
            let mut h = FxHasher::default();
            18u8.hash(&mut h);
            decl.hash(&mut h);
            return self.push_node(t, CanonNode::TypeNodeObject(decl), h.finish());
        }

        // Uninstantiated class/module/enum constructor/namespace value type (`typeof Foo`).
        if of.intersects(ObjectFlags::Anonymous)
            && !of.intersects(ObjectFlags::Mapped)
            && t.alias().is_none()
            && let Some(sym) = t.symbol()
            && !sym.flags().intersects(SymbolFlags::Transient)
            && sym.flags().intersects(
                SymbolFlags::Class
                    | SymbolFlags::ValueModule
                    | SymbolFlags::RegularEnum
                    | SymbolFlags::ConstEnum,
            )
            && c.value_symbol_links.get(sym).resolved_type.get() == Some(t)
        {
            if self.dts_only && !symbol_is_dts(sym) {
                return self.fail(UncanonReason::DtsFilter);
            }
            let mut h = FxHasher::default();
            20u8.hash(&mut h);
            sym.hash(&mut h);
            return self.push_node(t, CanonNode::SymbolValueType(sym), h.finish());
        }

        if config().stats {
            match t.symbol() {
                None => bump(true, &UNCANON_OBJECT_ANON_NOSYM, 1),
                Some(s) if s.flags().intersects(SymbolFlags::Transient) => {
                    bump(true, &UNCANON_OBJECT_ANON_TRANSIENT, 1);
                }
                Some(s)
                    if s.flags().intersects(
                        SymbolFlags::Function | SymbolFlags::Method | SymbolFlags::Signature,
                    ) =>
                {
                    bump(true, &UNCANON_OBJECT_ANON_FUNC, 1);
                }
                Some(_) => bump(true, &UNCANON_OBJECT_ANON_OTHER, 1),
            }
        }
        self.fail(UncanonReason::ObjectAnon)
    }
}

/// If `t` is the uninstantiated type produced by `get_type_from_type_node(decl)` for a
/// `TypeLiteral | MappedType | FunctionType | ConstructorType`, returns `Some(decl)`.
fn type_node_object_decl(c: &mut Checker, t: P<Type>) -> Option<P<Node>> {
    if t.object_flags().intersects(ObjectFlags::Instantiated) {
        return None;
    }
    let sym = t.symbol()?;
    if sym.flags().intersects(SymbolFlags::Transient) {
        return None;
    }
    let decls = sym.declarations();
    if decls.len() != 1 {
        return None;
    }
    let decl = decls[0];
    if !matches!(
        decl.kind(),
        Kind::TypeLiteral | Kind::MappedType | Kind::FunctionType | Kind::ConstructorType
    ) {
        return None;
    }
    if c.type_node_links.get(decl).resolved_type.get() != Some(t) {
        return None;
    }
    Some(decl)
}

fn match_singleton_intrinsic(c: &Checker, t: P<Type>) -> Option<CanonIntrinsic> {
    if t.alias().is_some() {
        return None;
    }
    if t == c.never_type {
        Some(CanonIntrinsic::Never)
    } else if t == c.unknown_type {
        Some(CanonIntrinsic::Unknown)
    } else if t == c.any_type {
        Some(CanonIntrinsic::Any)
    } else if t == c.string_type {
        Some(CanonIntrinsic::String)
    } else if t == c.number_type {
        Some(CanonIntrinsic::Number)
    } else if t == c.boolean_type {
        Some(CanonIntrinsic::Boolean)
    } else if t == c.undefined_type {
        Some(CanonIntrinsic::Undefined)
    } else if t == c.null_type {
        Some(CanonIntrinsic::Null)
    } else if t == c.void_type {
        Some(CanonIntrinsic::Void)
    } else if t == c.bigint_type {
        Some(CanonIntrinsic::BigInt)
    } else if t == c.es_symbol_type {
        Some(CanonIntrinsic::ESSymbol)
    } else if t == c.non_primitive_type {
        Some(CanonIntrinsic::NonPrimitive)
    } else if t == c.regular_true_type {
        Some(CanonIntrinsic::RegularTrue)
    } else if t == c.regular_false_type {
        Some(CanonIntrinsic::RegularFalse)
    } else if t == c.true_type {
        Some(CanonIntrinsic::True)
    } else if t == c.false_type {
        Some(CanonIntrinsic::False)
    } else if t == c.undefined_widening_type {
        Some(CanonIntrinsic::UndefinedWidening)
    } else if t == c.null_widening_type {
        Some(CanonIntrinsic::NullWidening)
    } else if t == c.missing_type {
        Some(CanonIntrinsic::Missing)
    } else if t == c.optional_type {
        Some(CanonIntrinsic::Optional)
    } else if t == c.empty_object_type {
        Some(CanonIntrinsic::EmptyObject)
    } else if t == c.empty_type_literal_type {
        Some(CanonIntrinsic::EmptyTypeLiteral)
    } else {
        None
    }
}

/// Re-index a key's node array in canonical DFS order (following each union's already-sorted
/// constituent order), so two checkers with different traversal histories build byte-identical
/// `CanonKey`s.
fn canonicalize_key(
    root: KeyRoot,
    raw_alias: Option<CanonAlias>,
    raw_args: &[CanonId],
    raw_nodes: &[CanonNode],
) -> CanonKey {
    fn visit(
        old: CanonId,
        raw_nodes: &[CanonNode],
        remap: &mut [Option<CanonId>],
        out_nodes: &mut Vec<CanonNode>,
    ) -> CanonId {
        if let Some(id) = remap[old.0 as usize] {
            return id;
        }
        let map_alias = |a: Option<&CanonAlias>,
                         raw_nodes: &[CanonNode],
                         remap: &mut [Option<CanonId>],
                         out_nodes: &mut Vec<CanonNode>|
         -> Option<CanonAlias> {
            a.map(|a| CanonAlias {
                symbol: a.symbol,
                type_arguments: a
                    .type_arguments
                    .iter()
                    .map(|&id| visit(id, raw_nodes, remap, out_nodes))
                    .collect(),
            })
        };
        let new_node = match &raw_nodes[old.0 as usize] {
            CanonNode::Intrinsic(i) => CanonNode::Intrinsic(*i),
            CanonNode::StringLiteral { value, fresh } => {
                CanonNode::StringLiteral { value: value.clone(), fresh: *fresh }
            }
            CanonNode::NumberLiteral { bits, fresh } => {
                CanonNode::NumberLiteral { bits: *bits, fresh: *fresh }
            }
            CanonNode::BigIntLiteral { negative, base10, fresh } => CanonNode::BigIntLiteral {
                negative: *negative,
                base10: base10.clone(),
                fresh: *fresh,
            },
            CanonNode::EnumLiteral { symbol, fresh } => {
                CanonNode::EnumLiteral { symbol: *symbol, fresh: *fresh }
            }
            CanonNode::DeclaredEnum(s) => CanonNode::DeclaredEnum(*s),
            CanonNode::UniqueESSymbol(s) => CanonNode::UniqueESSymbol(*s),
            CanonNode::DeclaredTypeParam(s) => CanonNode::DeclaredTypeParam(*s),
            CanonNode::ThisTypeParam(s) => CanonNode::ThisTypeParam(*s),
            CanonNode::DeclaredInterface(s) => CanonNode::DeclaredInterface(*s),
            CanonNode::TupleTarget { element_infos, readonly } => {
                CanonNode::TupleTarget { element_infos: element_infos.clone(), readonly: *readonly }
            }
            CanonNode::TypeReference { target, args, alias } => {
                let target = visit(*target, raw_nodes, remap, out_nodes);
                let args = args.iter().map(|&id| visit(id, raw_nodes, remap, out_nodes)).collect();
                let alias = map_alias(alias.as_ref(), raw_nodes, remap, out_nodes);
                CanonNode::TypeReference { target, args, alias }
            }
            CanonNode::Union { types, alias } => {
                let types =
                    types.iter().map(|&id| visit(id, raw_nodes, remap, out_nodes)).collect();
                let alias = map_alias(alias.as_ref(), raw_nodes, remap, out_nodes);
                CanonNode::Union { types, alias }
            }
            CanonNode::Intersection { types, alias } => {
                let types =
                    types.iter().map(|&id| visit(id, raw_nodes, remap, out_nodes)).collect();
                let alias = map_alias(alias.as_ref(), raw_nodes, remap, out_nodes);
                CanonNode::Intersection { types, alias }
            }
            CanonNode::Index { target, flags } => {
                let target = visit(*target, raw_nodes, remap, out_nodes);
                CanonNode::Index { target, flags: *flags }
            }
            CanonNode::IndexedAccess { object, index, flags, alias } => {
                let object = visit(*object, raw_nodes, remap, out_nodes);
                let index = visit(*index, raw_nodes, remap, out_nodes);
                let alias = map_alias(alias.as_ref(), raw_nodes, remap, out_nodes);
                CanonNode::IndexedAccess { object, index, flags: *flags, alias }
            }
            CanonNode::TemplateLiteral { texts, types } => {
                let types =
                    types.iter().map(|&id| visit(id, raw_nodes, remap, out_nodes)).collect();
                CanonNode::TemplateLiteral { texts: texts.clone(), types }
            }
            CanonNode::StringMapping { symbol, target } => {
                let target = visit(*target, raw_nodes, remap, out_nodes);
                CanonNode::StringMapping { symbol: *symbol, target }
            }
            CanonNode::TypeNodeObject(n) => CanonNode::TypeNodeObject(*n),
            CanonNode::InstantiatedObject { decl, args, alias } => {
                let args = args.iter().map(|&id| visit(id, raw_nodes, remap, out_nodes)).collect();
                let alias = map_alias(alias.as_ref(), raw_nodes, remap, out_nodes);
                CanonNode::InstantiatedObject { decl: *decl, args, alias }
            }
            CanonNode::SymbolValueType(s) => CanonNode::SymbolValueType(*s),
        };
        let new_id = CanonId(out_nodes.len() as u32);
        out_nodes.push(new_node);
        remap[old.0 as usize] = Some(new_id);
        new_id
    }

    let mut remap: Vec<Option<CanonId>> = vec![None; raw_nodes.len()];
    let mut out_nodes: Vec<CanonNode> = Vec::with_capacity(raw_nodes.len());

    let args: Box<[CanonId]> =
        raw_args.iter().map(|&id| visit(id, raw_nodes, &mut remap, &mut out_nodes)).collect();
    let alias = raw_alias.map(|a| CanonAlias {
        symbol: a.symbol,
        type_arguments: a
            .type_arguments
            .iter()
            .map(|&id| visit(id, raw_nodes, &mut remap, &mut out_nodes))
            .collect(),
    });
    CanonKey { root, alias, args, nodes: out_nodes.into_boxed_slice() }
}

enum LookupKeyState {
    NotEncoded,
    Encoded(CanonKey),
    Failed,
}

/// Snapshot of checker state taken before computing a candidate shared result, used to verify
/// runtime history-independence at publish time.
pub(crate) struct PublishGuard {
    cat: ShareCat,
    root_ptr_key: u64,
    key_root: KeyRoot,
    lookup_key: LookupKeyState,
    mark: EffectMark,
    flow_frame: crate::flowmemo::FlowFrame,
    eligible_at_entry: bool,
}

pub(crate) enum EnterOutcome {
    /// Hit in the shared store (in `On` mode); `copied` is already materialized into this arena.
    Hit(P<Type>),
    /// Hit in `Shadow` mode; `copied` was pushed onto `shadow_stack` to verify after local compute.
    ShadowHit,
    /// Missed and eligible to publish; `PublishGuard` was pushed onto `guard_stack`.
    PublishGuard,
    /// Disabled, skipped, or uncanonicalizable key; compute locally with no exit hook.
    Skip,
}

enum LookupOutcome {
    Hit { copied: P<Type> },
    Miss(Option<PublishGuard>),
}

impl Checker {
    /// Prints process-wide shared-results totals when `TSRS_SHARED_RESULTS_STATS=1` or in shadow
    /// mode (call at CLI exit).
    pub fn shared_results_finish() {
        let cfg = config();
        if !cfg.stats {
            return;
        }
        let c_look = load(&COND_LOOKUPS);
        let c_bloom = load(&COND_BLOOM_SKIPS);
        let c_kfail = load(&COND_KEY_FAILS);
        let c_hit = load(&COND_HITS);
        let c_miss = load(&COND_MISSES);
        let c_pub = load(&COND_PUBLISHES);

        let a_look = load(&ALIAS_LOOKUPS);
        let a_bloom = load(&ALIAS_BLOOM_SKIPS);
        let a_kfail = load(&ALIAS_KEY_FAILS);
        let a_hit = load(&ALIAS_HITS);
        let a_miss = load(&ALIAS_MISSES);
        let a_pub = load(&ALIAS_PUBLISHES);

        eprintln!(
            "shared-results: mode={:?} min_work={} dts_only={} cats={}/{}",
            cfg.mode, cfg.min_work, cfg.dts_only, cfg.enable_cond, cfg.enable_alias
        );
        eprintln!(
            "  cond:  lookups={c_look} bloom_skips={c_bloom} key_fails={c_kfail} hits={c_hit} misses={c_miss} publishes={c_pub}"
        );
        eprintln!(
            "  alias: lookups={a_look} bloom_skips={a_bloom} key_fails={a_kfail} hits={a_hit} misses={a_miss} publishes={a_pub}"
        );
        eprintln!(
            "  pub_skips: low_work={} impure={} key_uncanon={} result_uncanon={} dup={} full={}",
            load(&PUB_SKIP_LOW_WORK),
            load(&PUB_SKIP_IMPURE),
            load(&PUB_SKIP_KEY_UNCANON),
            load(&PUB_SKIP_RESULT_UNCANON),
            load(&PUB_SKIP_DUPLICATE),
            load(&PUB_SKIP_FULL),
        );
        eprintln!(
            "  uncanon: cached={} intr={} transient_sym={} obj_anon={} (nosym={} trans={} func={} inst={} other={}) obj_flags={} def_ref={} cond={} other={} dts={} limit={}",
            load(&UNCANON_CACHED_HIT),
            load(&UNCANON_INTRINSIC),
            load(&UNCANON_TRANSIENT_SYM),
            load(&UNCANON_OBJECT_ANON),
            load(&UNCANON_OBJECT_ANON_NOSYM),
            load(&UNCANON_OBJECT_ANON_TRANSIENT),
            load(&UNCANON_OBJECT_ANON_FUNC),
            load(&UNCANON_OBJECT_ANON_INST),
            load(&UNCANON_OBJECT_ANON_OTHER),
            load(&UNCANON_OBJECT_FLAGS),
            load(&UNCANON_DEFERRED_REF),
            load(&UNCANON_CONDITIONAL),
            load(&UNCANON_OTHER_KIND),
            load(&UNCANON_DTS_FILTER),
            load(&UNCANON_LIMIT_OR_CYCLE),
        );
        eprintln!(
            "  work_saved: insts={} types={} copied_nodes={} shadow_checks={}",
            load(&SAVED_INSTS),
            load(&SAVED_TYPES),
            load(&HIT_COPIED_NODES),
            load(&SHADOW_CHECKS),
        );
        eprintln!(
            "  time_ms: key_encode={:.2} lookup_lock={:.2} materialize={:.2} publish={:.2}",
            load(&NS_KEY_ENCODE) as f64 / 1e6,
            load(&NS_LOOKUP_LOCK) as f64 / 1e6,
            load(&NS_MATERIALIZE) as f64 / 1e6,
            load(&NS_PUBLISH) as f64 / 1e6,
        );
    }

    #[inline]
    fn can_use_shared_results_now(&self) -> bool {
        self.base_types_depth == 0
            && self.members_resolving == 0
            && self.instantiation_stack.len() < 20
            && self.instantiation_count < 1_000_000
            && self.variance_type_parameter.is_none()
            && self.serialization_level == 0
            && self.inline_level == 0
            && self.skip_direct_inference_nodes.is_empty()
            && self.shared_results_state.as_ref().is_some_and(|s| s.materializing == 0)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn shared_results_enter_cond(
        &mut self,
        root: P<ConditionalRoot>,
        type_arguments: &[P<Type>],
        alias: Option<P<TypeAlias>>,
        for_constraint: bool,
    ) -> EnterOutcome {
        let cfg = config();
        if !cfg.enable_cond {
            return EnterOutcome::Skip;
        }
        let Some(root_node) = root.node() else {
            return EnterOutcome::Skip;
        };
        if cfg.dts_only && !node_is_dts(root_node) {
            return EnterOutcome::Skip;
        }
        self.shared_results_enter_common(
            ShareCat::Cond,
            root_node.pack(),
            KeyRoot::Cond { root_node, for_constraint },
            type_arguments,
            alias,
            cfg,
        )
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn shared_results_enter_alias(
        &mut self,
        symbol: P<Symbol>,
        type_arguments: &[P<Type>],
        alias: Option<P<TypeAlias>>,
    ) -> EnterOutcome {
        let cfg = config();
        if !cfg.enable_alias {
            return EnterOutcome::Skip;
        }
        if symbol.flags().intersects(SymbolFlags::Transient) {
            return EnterOutcome::Skip;
        }
        if cfg.dts_only && !symbol_is_dts(symbol) {
            return EnterOutcome::Skip;
        }
        self.shared_results_enter_common(
            ShareCat::Alias,
            symbol.pack(),
            KeyRoot::Alias { symbol },
            type_arguments,
            alias,
            cfg,
        )
    }

    fn shared_results_enter_common(
        &mut self,
        cat: ShareCat,
        root_ptr_key: u64,
        key_root: KeyRoot,
        type_arguments: &[P<Type>],
        alias: Option<P<TypeAlias>>,
        cfg: SharedResultsConfig,
    ) -> EnterOutcome {
        let shadow =
            self.shared_results_state.as_ref().is_some_and(|s| s.mode == SharedResultsMode::Shadow);
        match self.shared_results_lookup_common(
            cat,
            root_ptr_key,
            key_root,
            type_arguments,
            alias,
            cfg,
        ) {
            LookupOutcome::Hit { copied } => {
                if shadow {
                    self.shared_results_state.as_mut().unwrap().shadow_stack.push(copied);
                    EnterOutcome::ShadowHit
                } else {
                    EnterOutcome::Hit(copied)
                }
            }
            LookupOutcome::Miss(Some(guard)) => {
                self.shared_results_state.as_mut().unwrap().guard_stack.push(guard);
                EnterOutcome::PublishGuard
            }
            LookupOutcome::Miss(None) => EnterOutcome::Skip,
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn shared_results_exit(
        &mut self,
        cat: ShareCat,
        token: u8,
        type_arguments: &[P<Type>],
        alias: Option<P<TypeAlias>>,
        local_result: P<Type>,
    ) -> P<Type> {
        if token == 2 {
            let copied = self.shared_results_state.as_mut().unwrap().shadow_stack.pop().unwrap();
            self.shared_results_shadow_verify(cat, copied, local_result);
            copied
        } else {
            let guard = self.shared_results_state.as_mut().unwrap().guard_stack.pop();
            self.shared_results_publish(guard, type_arguments, alias, local_result);
            local_result
        }
    }

    fn shared_results_lookup_common(
        &mut self,
        cat: ShareCat,
        root_ptr_key: u64,
        key_root: KeyRoot,
        type_arguments: &[P<Type>],
        alias: Option<P<TypeAlias>>,
        cfg: SharedResultsConfig,
    ) -> LookupOutcome {
        let Some(store) = self.shared_results_state.as_ref().map(|s| s.store) else {
            return LookupOutcome::Miss(None);
        };
        let stats = cfg.stats;
        match cat {
            ShareCat::Cond => bump(stats, &COND_LOOKUPS, 1),
            ShareCat::Alias => bump(stats, &ALIAS_LOOKUPS, 1),
        }
        let eligible = self.can_use_shared_results_now();
        let mut lookup_key = LookupKeyState::NotEncoded;
        if eligible && store.bloom_may_contain(root_ptr_key) {
            let t0 = stats.then(Instant::now);
            let encoded = self.encode_key(key_root, type_arguments, alias, cfg.dts_only);
            if let Some(t0) = t0 {
                bump(stats, &NS_KEY_ENCODE, t0.elapsed().as_nanos() as u64);
            }
            match encoded {
                Ok(key) => {
                    let t1 = stats.then(Instant::now);
                    let found = store.get(&key);
                    if let Some(t1) = t1 {
                        bump(stats, &NS_LOOKUP_LOCK, t1.elapsed().as_nanos() as u64);
                    }
                    if let Some(entry) = found {
                        match cat {
                            ShareCat::Cond => bump(stats, &COND_HITS, 1),
                            ShareCat::Alias => bump(stats, &ALIAS_HITS, 1),
                        }
                        bump(stats, &SAVED_INSTS, u64::from(entry.producer_insts));
                        bump(stats, &SAVED_TYPES, u64::from(entry.producer_types));
                        bump(stats, &HIT_COPIED_NODES, entry.nodes.len() as u64);
                        let t2 = stats.then(Instant::now);
                        let copied = self.materialize_entry(&entry);
                        if let Some(t2) = t2 {
                            bump(stats, &NS_MATERIALIZE, t2.elapsed().as_nanos() as u64);
                        }
                        return LookupOutcome::Hit { copied };
                    }
                    match cat {
                        ShareCat::Cond => bump(stats, &COND_MISSES, 1),
                        ShareCat::Alias => bump(stats, &ALIAS_MISSES, 1),
                    }
                    lookup_key = LookupKeyState::Encoded(key);
                }
                Err(reason) => {
                    match cat {
                        ShareCat::Cond => bump(stats, &COND_KEY_FAILS, 1),
                        ShareCat::Alias => bump(stats, &ALIAS_KEY_FAILS, 1),
                    }
                    record_uncanon(stats, reason);
                    lookup_key = LookupKeyState::Failed;
                }
            }
        } else if eligible {
            match cat {
                ShareCat::Cond => bump(stats, &COND_BLOOM_SKIPS, 1),
                ShareCat::Alias => bump(stats, &ALIAS_BLOOM_SKIPS, 1),
            }
        }

        if !eligible || matches!(lookup_key, LookupKeyState::Failed) {
            return LookupOutcome::Miss(None);
        }
        let guard = PublishGuard {
            cat,
            root_ptr_key,
            key_root,
            lookup_key,
            mark: self.effect_mark(),
            flow_frame: self.flow_frame_begin(),
            eligible_at_entry: true,
        };
        LookupOutcome::Miss(Some(guard))
    }

    pub(crate) fn shared_results_publish(
        &mut self,
        guard: Option<PublishGuard>,
        type_arguments: &[P<Type>],
        alias: Option<P<TypeAlias>>,
        result: P<Type>,
    ) {
        let Some(guard) = guard else {
            return;
        };
        let (taint, _height, flags) = self.flow_memo.end_transparent(guard.flow_frame);

        let Some(store) = self.shared_results_state.as_ref().map(|s| s.store) else {
            return;
        };
        let cfg = config();
        let stats = cfg.stats;

        let insts_done =
            self.total_instantiation_count.wrapping_sub(guard.mark.total_instantiation_count);
        let types_created = self.type_count.wrapping_sub(guard.mark.type_count);
        if insts_done.saturating_add(types_created) < cfg.min_work {
            bump(stats, &PUB_SKIP_LOW_WORK, 1);
            return;
        }

        let pure = guard.eligible_at_entry
            && self.can_use_shared_results_now()
            && self.diagnostic_adds == guard.mark.diagnostic_adds
            && self.too_complex_reports == guard.mark.too_complex_reports
            && self.resolution_cycles == guard.mark.resolution_cycles
            && self.members_reset_epoch == guard.mark.members_reset_epoch
            && self.union_front_cache.impure == guard.mark.impure
            && taint.is_pure()
            && flags & crate::flowmemo::FLAG_TYPE_CACHE == 0;
        if !pure {
            bump(stats, &PUB_SKIP_IMPURE, 1);
            return;
        }

        let t0 = stats.then(Instant::now);
        let key = match guard.lookup_key {
            LookupKeyState::Encoded(k) => k,
            LookupKeyState::Failed => {
                bump(stats, &PUB_SKIP_KEY_UNCANON, 1);
                return;
            }
            LookupKeyState::NotEncoded => {
                match self.encode_key(guard.key_root, type_arguments, alias, cfg.dts_only) {
                    Ok(k) => k,
                    Err(reason) => {
                        bump(stats, &PUB_SKIP_KEY_UNCANON, 1);
                        record_uncanon(stats, reason);
                        if let Some(t0) = t0 {
                            bump(stats, &NS_PUBLISH, t0.elapsed().as_nanos() as u64);
                        }
                        return;
                    }
                }
            }
        };
        let entry = match self.encode_result(result, insts_done, types_created, cfg.dts_only) {
            Ok(e) => e,
            Err(reason) => {
                bump(stats, &PUB_SKIP_RESULT_UNCANON, 1);
                record_uncanon(stats, reason);
                if let Some(t0) = t0 {
                    bump(stats, &NS_PUBLISH, t0.elapsed().as_nanos() as u64);
                }
                return;
            }
        };
        match store.insert(guard.root_ptr_key, key, Arc::new(entry)) {
            InsertOutcome::Inserted => match guard.cat {
                ShareCat::Cond => bump(stats, &COND_PUBLISHES, 1),
                ShareCat::Alias => bump(stats, &ALIAS_PUBLISHES, 1),
            },
            InsertOutcome::Duplicate => bump(stats, &PUB_SKIP_DUPLICATE, 1),
            InsertOutcome::Full => bump(stats, &PUB_SKIP_FULL, 1),
        }
        if let Some(t0) = t0 {
            bump(stats, &NS_PUBLISH, t0.elapsed().as_nanos() as u64);
        }
    }

    pub(crate) fn shared_results_shadow_verify(
        &mut self,
        cat: ShareCat,
        copied: P<Type>,
        local: P<Type>,
    ) {
        let cfg = config();
        bump(cfg.stats, &SHADOW_CHECKS, 1);
        let identical = copied == local || self.is_type_identical_to(copied, local);
        let same_alias =
            copied.alias().and_then(|a| a.symbol()) == local.alias().and_then(|a| a.symbol());
        let same_flags = copied.flags() == local.flags();
        if identical && same_alias && same_flags {
            return;
        }
        let copied_s = self.type_to_string_exported(copied);
        let local_s = self.type_to_string_exported(local);
        panic!(
            "TSRS_SHARED_RESULTS=shadow mismatch ({cat:?}): identical={identical} same_alias={same_alias} same_flags={same_flags}\n  copied: id={} flags={:?} of={:?} str={copied_s}\n  local:  id={} flags={:?} of={:?} str={local_s}",
            copied.id.0,
            copied.flags(),
            copied.object_flags(),
            local.id.0,
            local.flags(),
            local.object_flags(),
        );
    }

    fn encode_key(
        &mut self,
        root: KeyRoot,
        type_arguments: &[P<Type>],
        alias: Option<P<TypeAlias>>,
        dts_only: bool,
    ) -> Result<CanonKey, UncanonReason> {
        let mut enc = Encoder::new(dts_only, true);
        let mut raw_args = Vec::with_capacity(type_arguments.len());
        for &arg in type_arguments {
            let Some(id) = enc.encode_type(self, arg, 0) else {
                return Err(enc.fail.unwrap_or(UncanonReason::OtherKind));
            };
            raw_args.push(id);
        }
        let Ok(raw_alias) = enc.encode_alias(self, alias, 0) else {
            return Err(enc.fail.unwrap_or(UncanonReason::OtherKind));
        };
        Ok(canonicalize_key(root, raw_alias, &raw_args, &enc.nodes))
    }

    fn encode_result(
        &mut self,
        result: P<Type>,
        producer_insts: u32,
        producer_types: u32,
        dts_only: bool,
    ) -> Result<CanonEntry, UncanonReason> {
        let mut enc = Encoder::new(dts_only, false);
        let Some(root) = enc.encode_type(self, result, 0) else {
            return Err(enc.fail.unwrap_or(UncanonReason::OtherKind));
        };
        Ok(CanonEntry { root, nodes: enc.nodes.into_boxed_slice(), producer_insts, producer_types })
    }

    fn materialize_entry(&mut self, entry: &CanonEntry) -> P<Type> {
        if let Some(s) = self.shared_results_state.as_mut() {
            s.materializing += 1;
        }
        let mut out: Vec<P<Type>> = Vec::with_capacity(entry.nodes.len());
        for node in &entry.nodes {
            let t = self.materialize_node(node, &out);
            out.push(t);
        }
        if let Some(s) = self.shared_results_state.as_mut() {
            s.materializing -= 1;
        }
        out[entry.root.0 as usize]
    }

    fn materialize_alias_opt(alias: Option<&CanonAlias>, out: &[P<Type>]) -> Option<P<TypeAlias>> {
        let a = alias?;
        let args: Vec<P<Type>> = a.type_arguments.iter().map(|id| out[id.0 as usize]).collect();
        Some(P::new(TypeAlias {
            symbol: Cell::new(Some(a.symbol)),
            type_arguments: ThinSliceCell::new(alloc_vec(args)),
        }))
    }

    fn materialize_node(&mut self, node: &CanonNode, out: &[P<Type>]) -> P<Type> {
        match node {
            CanonNode::Intrinsic(i) => match i {
                CanonIntrinsic::Any => self.any_type,
                CanonIntrinsic::Unknown => self.unknown_type,
                CanonIntrinsic::String => self.string_type,
                CanonIntrinsic::Number => self.number_type,
                CanonIntrinsic::BigInt => self.bigint_type,
                CanonIntrinsic::Boolean => self.boolean_type,
                CanonIntrinsic::ESSymbol => self.es_symbol_type,
                CanonIntrinsic::Void => self.void_type,
                CanonIntrinsic::Never => self.never_type,
                CanonIntrinsic::Undefined => self.undefined_type,
                CanonIntrinsic::Null => self.null_type,
                CanonIntrinsic::NonPrimitive => self.non_primitive_type,
                CanonIntrinsic::RegularFalse => self.regular_false_type,
                CanonIntrinsic::False => self.false_type,
                CanonIntrinsic::RegularTrue => self.regular_true_type,
                CanonIntrinsic::True => self.true_type,
                CanonIntrinsic::UndefinedWidening => self.undefined_widening_type,
                CanonIntrinsic::NullWidening => self.null_widening_type,
                CanonIntrinsic::Missing => self.missing_type,
                CanonIntrinsic::Optional => self.optional_type,
                CanonIntrinsic::EmptyObject => self.empty_object_type,
                CanonIntrinsic::EmptyTypeLiteral => self.empty_type_literal_type,
            },
            CanonNode::StringLiteral { value, fresh } => {
                let t = self.get_string_literal_type(value);
                if *fresh { self.get_fresh_type_of_literal_type(t) } else { t }
            }
            CanonNode::NumberLiteral { bits, fresh } => {
                let t = self.get_number_literal_type(Number(f64::from_bits(*bits)));
                if *fresh { self.get_fresh_type_of_literal_type(t) } else { t }
            }
            CanonNode::BigIntLiteral { negative, base10, fresh } => {
                let v = jsnum::new_pseudo_big_int(base10, *negative);
                let t = self.get_big_int_literal_type(v);
                if *fresh { self.get_fresh_type_of_literal_type(t) } else { t }
            }
            CanonNode::EnumLiteral { symbol, fresh } => {
                let t = self.get_declared_type_of_enum_member(*symbol);
                if *fresh { self.get_fresh_type_of_literal_type(t) } else { t }
            }
            CanonNode::DeclaredEnum(symbol) => self.get_declared_type_of_symbol(*symbol),
            CanonNode::UniqueESSymbol(symbol) => {
                if let Some(unique_type) = self.unique_es_symbol_types.get(symbol).copied() {
                    unique_type
                } else {
                    let mut b = String::new();
                    b.push_str(ast::INTERNAL_SYMBOL_NAME_PREFIX);
                    b.push('@');
                    b.push_str(symbol.name());
                    b.push('@');
                    b.push_str(&ast::get_symbol_id(*symbol).0.to_string());
                    let unique_type = self.new_unique_es_symbol_type(*symbol, &b);
                    self.unique_es_symbol_types.insert(*symbol, unique_type);
                    unique_type
                }
            }
            CanonNode::DeclaredTypeParam(symbol) => {
                self.get_declared_type_of_type_parameter(*symbol)
            }
            CanonNode::ThisTypeParam(symbol) => self
                .get_declared_type_of_class_or_interface(*symbol)
                .as_interface_type()
                .this_type()
                .unwrap(),
            CanonNode::DeclaredInterface(symbol) => {
                self.get_declared_type_of_class_or_interface(*symbol)
            }
            CanonNode::TupleTarget { element_infos, readonly } => {
                let infos: Vec<TupleElementInfo> = element_infos
                    .iter()
                    .map(|&(flags, labeled_declaration)| TupleElementInfo {
                        flags,
                        labeled_declaration,
                    })
                    .collect();
                self.get_tuple_target_type(&infos, *readonly)
            }
            CanonNode::TypeReference { target, args, alias } => {
                let target_ty = out[target.0 as usize];
                let arg_tys: Vec<P<Type>> = args.iter().map(|id| out[id.0 as usize]).collect();
                let base = self.create_type_reference_ex(target_ty, &arg_tys, ObjectFlags::None);
                if let Some(a) = Self::materialize_alias_opt(alias.as_ref(), out) {
                    let cloned = self.clone_type_reference(base);
                    cloned.set_alias(Some(a));
                    cloned
                } else {
                    base
                }
            }
            CanonNode::Union { types, alias } => {
                let mems: Vec<P<Type>> = types.iter().map(|id| out[id.0 as usize]).collect();
                let a = Self::materialize_alias_opt(alias.as_ref(), out);
                self.get_union_type_ex(&mems, UnionReduction::None, a.into(), None)
            }
            CanonNode::Intersection { types, alias } => {
                let mems: Vec<P<Type>> = types.iter().map(|id| out[id.0 as usize]).collect();
                let a = Self::materialize_alias_opt(alias.as_ref(), out);
                // Preserve `string & {}` / `number & {}` / `bigint & {}` / pattern-template `& {}`
                // intersections created with `IntersectionFlags::NoSupertypeReduction`
                // (`get_type_from_intersection_type_node`, checker_12.rs).
                let mut flags = IntersectionFlags::None;
                if mems.len() == 2
                    && let Some(empty_index) =
                        mems.iter().position(|&t| t == self.empty_type_literal_type)
                {
                    let other = mems[1 - empty_index];
                    if other
                        .flags()
                        .intersects(TypeFlags::String | TypeFlags::Number | TypeFlags::BigInt)
                        || other.flags().intersects(TypeFlags::TemplateLiteral)
                            && self.is_pattern_literal_type(other)
                    {
                        flags = IntersectionFlags::NoSupertypeReduction;
                    }
                }
                self.get_intersection_type_ex(&mems, flags, a.into())
            }
            CanonNode::Index { target, flags } => {
                let target_ty = out[target.0 as usize];
                self.get_index_type_ex(target_ty, *flags)
            }
            CanonNode::IndexedAccess { object, index, flags, alias } => {
                let obj_ty = out[object.0 as usize];
                let idx_ty = out[index.0 as usize];
                let a = Self::materialize_alias_opt(alias.as_ref(), out);
                self.get_indexed_access_type_ex(obj_ty, idx_ty, *flags, None, a.into())
            }
            CanonNode::TemplateLiteral { texts, types } => {
                let text_refs: Vec<&str> = texts.iter().map(AsRef::as_ref).collect();
                let type_args: Vec<P<Type>> = types.iter().map(|id| out[id.0 as usize]).collect();
                self.get_template_literal_type(&text_refs, &type_args)
            }
            CanonNode::StringMapping { symbol, target } => {
                let target_ty = out[target.0 as usize];
                self.get_string_mapping_type(*symbol, target_ty)
            }
            CanonNode::TypeNodeObject(decl) => self.get_type_from_type_node(*decl),
            CanonNode::InstantiatedObject { decl, args, alias } => {
                let target = self.get_type_from_type_node(*decl);
                let outer_params = self.get_or_init_object_outer_type_parameters(target, *decl);
                let arg_tys: Vec<P<Type>> = args.iter().map(|id| out[id.0 as usize]).collect();
                debug_assert_eq!(outer_params.len(), arg_tys.len());
                let arg_slice = alloc_vec(arg_tys);
                let mapper = new_type_mapper(outer_params, arg_slice);
                let a = Self::materialize_alias_opt(alias.as_ref(), out);
                let res = self.get_object_type_instantiation(target, Some(mapper), a);
                // SAFETY: mapper was created above; recycle if it did not escape into `res`.
                unsafe {
                    if !mapper.escaped() {
                        recycle_mapper(mapper);
                    }
                }
                res
            }
            CanonNode::SymbolValueType(symbol) => self.get_type_of_symbol(*symbol),
        }
    }
}
