//! tsrs-only: limit events (notes/determinism-limit-events.md).
//!
//! A limit event is any place where the checker gives up or cuts a computation short because of how it got there,
//! not because of what it is computing: an instantiation stack 100 deep, an expression's 5M instantiation budget, a
//! too-complex union (TS2590), a type resolution that meets itself, a base constraint cut at a repeated recursion
//! identity, a relation that ran out of depth or budget, a variance or inference circularity, a flow walk 2000 deep.
//! Such a result depends on the call stack and on what the checker had cached before, so under canonical history
//! (`--fast`) it must not outlive the computation that cut it: every shared cache and link that a cut can poison
//! records `Checker::limit_events()` before computing and skips its store when `Checker::limit_since(mark)` says
//! the mark moved (the rule that `too_complex_since` introduced for TS2590 alone, issue #218).
//!
//! The same count is the purity certificate for the certified-purity driver: a check in which no event fired anywhere
//! computed every result exactly as a fresh checker would, whatever the schedule. `total()` and `snapshot()` read the
//! process-wide counts after the check phase; `Checker::limit_events_by_file` attributes them to the file being
//! checked when they fired.
//!
//! Recording happens only on the rare limit paths (a relaxed atomic add and two plain adds), and a cache pays one
//! `u32` load and compare per computation it would store, which it already paid for TS2590.

use std::sync::atomic::{AtomicU64, Ordering};

/// The kinds of limit event. `DeeplyNested` and `InferenceCycle` are counted for the record only, and
/// `InstantiationDepth` does not move the cache mark (`history_dependent`, `marks`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum LimitEvent {
    /// TS2590: a union or cross product too complex to represent (`report_too_complex`).
    TooComplex,
    /// TS2589/TS5115 from the instantiation stack reaching 100 (`instantiate_type_with_alias_worker`).
    InstantiationDepth,
    /// TS2589 from an expression's 5M instantiation budget.
    InstantiationCount,
    /// `push_type_resolution` found its target already on the resolution stack.
    ResolutionCycle,
    /// `get_resolved_base_constraint` stopped at a nesting limit (Go: 10 levels plus a repeated recursion identity, or 50).
    BaseConstraintCut,
    /// The relater's 100-level stack backstop or its relation budget (TS2859 on overflow).
    RelationOverflow,
    /// `get_variances_worker` met a variance computation already in progress.
    VarianceCycle,
    /// Inference stopped at duplicate recursion identities on both sides (`InferencePriority::CIRCULARITY`). Counted
    /// for the record only: the stacks it measures belong to one inference walk, which starts empty, so the cut is a
    /// function of the types inferred from, not of the caller (it is frequent: thousands per project).
    InferenceCycle,
    /// The flow walk reached `FLOW_DEPTH_LIMIT` (TS2563) and disabled flow analysis.
    FlowDepth,
    /// The relater assumed two deeply nested types related (`is_deeply_nested_on_stack` at depth 3 on both sides, or a
    /// conditional type 10 deep). Counted for the record only: Go caches these Maybe results by design and they are
    /// frequent, so they do not move `Checker::limit_events()`; the elaboration text they change is the census's A4
    /// row, which is fixed by recursion identity, not by refusing to cache.
    DeeplyNested,
    /// A cached base constraint was read where Go's identity rule would have cut it had it not been cached: ten or
    /// more levels down, with its recursion identity already on the stack. No cut happened, but in another order of
    /// work the type is first computed here and cut (TanStack/router, open-history-dependence.md section 1), so the
    /// event is history dependent though nothing is cut. Does not mark.
    PotentialBaseConstraintCut,
}

pub const KINDS: usize = 11;

impl LimitEvent {
    pub const ALL: [LimitEvent; KINDS] = [
        LimitEvent::TooComplex,
        LimitEvent::InstantiationDepth,
        LimitEvent::InstantiationCount,
        LimitEvent::ResolutionCycle,
        LimitEvent::BaseConstraintCut,
        LimitEvent::RelationOverflow,
        LimitEvent::VarianceCycle,
        LimitEvent::InferenceCycle,
        LimitEvent::FlowDepth,
        LimitEvent::DeeplyNested,
        LimitEvent::PotentialBaseConstraintCut,
    ];

    pub fn name(self) -> &'static str {
        match self {
            LimitEvent::TooComplex => "too_complex",
            LimitEvent::InstantiationDepth => "instantiation_depth",
            LimitEvent::InstantiationCount => "instantiation_count",
            LimitEvent::ResolutionCycle => "resolution_cycle",
            LimitEvent::BaseConstraintCut => "base_constraint_cut",
            LimitEvent::RelationOverflow => "relation_overflow",
            LimitEvent::VarianceCycle => "variance_cycle",
            LimitEvent::InferenceCycle => "inference_cycle",
            LimitEvent::FlowDepth => "flow_depth",
            LimitEvent::DeeplyNested => "deeply_nested",
            LimitEvent::PotentialBaseConstraintCut => "potential_base_constraint_cut",
        }
    }

    /// Whether the event's outcome can depend on the checker's history: what it computed before and from where it
    /// asked. Every kind but `InferenceCycle` and `DeeplyNested`. `total()` counts these: zero means the check met no
    /// limit whose cut a fresh checker could have made differently (the certified-purity driver's test).
    pub fn history_dependent(self) -> bool {
        !matches!(self, LimitEvent::DeeplyNested | LimitEvent::InferenceCycle)
    }

    /// Whether the event moves the cache mark (`Checker::limit_events`), so that under canonical history the caches
    /// guarded by `Checker::limit_since` do not keep what was computed through it. `InstantiationDepth` is history
    /// dependent but does not mark: refusing to cache the 99 instantiations above every depth cut turns an infinitely
    /// expanding type into millions of cuts (`recursiveMappedTypes`: 0.06 s to 6.6 s, notes/determinism-limit-events.md).
    pub fn marks(self) -> bool {
        self.history_dependent()
            && !matches!(
                self,
                LimitEvent::InstantiationDepth | LimitEvent::PotentialBaseConstraintCut
            )
    }
}

static COUNTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// Process-wide count of events of `kind` in every checker so far.
pub fn count(kind: LimitEvent) -> u64 {
    COUNTS[kind as usize].load(Ordering::Relaxed)
}

/// Process-wide counts of every kind, in `LimitEvent::ALL` order.
pub fn snapshot() -> [u64; KINDS] {
    std::array::from_fn(|i| COUNTS[i].load(Ordering::Relaxed))
}

/// Process-wide count of the history-dependent events (`LimitEvent::history_dependent`), exact at any time. Zero after
/// a check means no checker met a limit whose cut depended on what it had computed before.
pub fn total() -> u64 {
    LimitEvent::ALL.iter().filter(|k| k.history_dependent()).map(|&k| count(k)).sum()
}

/// `TSRS_LIMIT_EVENTS=1`: print the process-wide counts on stderr (`report`).
pub fn report_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("TSRS_LIMIT_EVENTS").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// Prints one line per kind and the history-dependent total on stderr, if `TSRS_LIMIT_EVENTS` is set.
pub fn report() {
    if !report_enabled() {
        return;
    }
    let counts = snapshot();
    let mut line = String::from("limit events:");
    for (k, n) in LimitEvent::ALL.iter().zip(counts) {
        line.push_str(&format!(" {}={n}", k.name()));
    }
    line.push_str(&format!(" history_dependent_total={}", total()));
    if std::env::var("TSRS_LIMIT_EVENTS").is_ok_and(|v| v == "cold") {
        line.push_str(&format!(" potential_cold_cuts={}", potential_cold_cuts()));
    }
    eprintln!("{line}");
}

/// Adds `n` events of `kind` to the process-wide count. History-dependent kinds are added per event (they are rare);
/// the record-only ones once per checked file, so their counts are exact only after the check phase.
#[cold]
#[inline(never)]
pub(crate) fn publish(kind: LimitEvent, n: u32) {
    if n != 0 {
        COUNTS[kind as usize].fetch_add(u64::from(n), Ordering::Relaxed);
    }
}

/// `TSRS_LIMIT_EVENTS=cold`: per checker, the depth an uncached base-constraint computation of each type reaches
/// (`Checker::get_resolved_base_constraint_probed`). A measurement aid, off otherwise.
#[derive(Default)]
pub struct ColdDepthProbe {
    pub(crate) depths: rustc_hash::FxHashMap<tsrs_core::P<crate::types::Type>, u8>,
    pub(crate) nested: u8,
}

impl ColdDepthProbe {
    pub(crate) fn new_if_enabled() -> Option<Box<ColdDepthProbe>> {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let on = *ON.get_or_init(|| std::env::var("TSRS_LIMIT_EVENTS").is_ok_and(|v| v == "cold"));
        on.then(Box::default)
    }
}

static POTENTIAL_COLD: AtomicU64 = AtomicU64::new(0);

/// Requests whose base constraint, computed cold from there, would reach Go's ten levels (`ColdDepthProbe`).
pub fn potential_cold_cuts() -> u64 {
    POTENTIAL_COLD.load(Ordering::Relaxed)
}

pub(crate) fn note_potential_cold_cut() {
    POTENTIAL_COLD.fetch_add(1, Ordering::Relaxed);
}
