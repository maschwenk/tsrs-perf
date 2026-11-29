//! tsrs-only: history marks for certified default mode (notes/certified-purity.md).
//!
//! Default mode must print what typescript-go prints with its four checkers in Go's file order. tsgo's output depends
//! on its own check history only through a few mechanisms: limits and cut-offs whose result is cached (instantiation
//! depth and count, the base-constraint depth guard, the flow depth limit, the relation budget), circularity
//! resolution, the variance recursion guard, type-id tie-breaks, and the places where tsrs's canonical history
//! (`tsrs_core::compat`) deliberately differs from Go's. Each of those calls `mark` when it fires. A program checked
//! with the fast engine (any assignment, any checker count, work stealing) in which no certifying mark fired has
//! met none of them, so its diagnostics are the history-free ones that tsgo prints too; when a mark fired, the
//! driver checks the program again with Go's history (`tsrs_execute` `certified.rs`).
//!
//! The set is tested, not proven, and today it is a stand-in that fails both ways (notes/certified-purity.md): its
//! classes fire on every catalog project although their output equals tsgo's, and a mark raised by the fast run
//! cannot see a limit that only Go's check order reaches. The counters are process-wide atomics touched only when
//! an event fires.

use std::sync::atomic::{AtomicU64, Ordering};

/// One class of history-dependent event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Mark {
    /// 100 nested instantiations or 5M instantiations in one expression (TS2589 / TS5115 path).
    InstantiationLimit,
    /// A nested check's instantiation count that Go would have kept reached the 5M limit
    /// (`end_instantiation_count` discards it outside Go history).
    InstantiationCountShadow,
    /// TS2590: a union or intersection too complex to represent.
    TooComplex,
    /// The relation budget ran out (`overflow`), or a relation reported excessive complexity.
    RelationOverflow,
    /// The flow depth limit (TS2563) disabled flow analysis.
    FlowDepthLimit,
    /// `push_type_resolution` found a circularity.
    ResolutionCycle,
    /// The base-constraint depth guard cut a computation (10/50 levels, or 100 conditional levels).
    BaseConstraintCut,
    /// A cycle of base types (canonical cycle entry may differ from Go's).
    BaseTypeCycle,
    /// `get_variances` was asked recursively for a type it is computing.
    VarianceRecursion,
    /// The type-id order (creation order, so check history) decided a deeply-nested test: occurrences with a lower id
    /// than the previous one were skipped and the answer would differ had they counted.
    NonMonotoneTypeId,
    /// Both sides of a relation were deeply nested, so it was assumed related (`ExpandingFlags::Both`).
    DeeplyNestedCut,
    /// A merged interface with declarations in more than one file reached its check site.
    InterfaceAcrossFiles,
}

const COUNT: usize = Mark::InterfaceAcrossFiles as usize + 1;

const NAMES: [&str; COUNT] = [
    "instantiation_limit",
    "instantiation_count_shadow",
    "too_complex",
    "relation_overflow",
    "flow_depth_limit",
    "resolution_cycle",
    "base_constraint_cut",
    "base_type_cycle",
    "variance_recursion",
    "non_monotone_type_id",
    "deeply_nested_cut",
    "interface_across_files",
];

static COUNTS: [AtomicU64; COUNT] = [const { AtomicU64::new(0) }; COUNT];

/// Records one event of class `m`.
#[cold]
#[inline(never)]
pub fn mark(m: Mark) {
    // Relaxed: read only after every checker thread has been joined.
    COUNTS[m as usize].fetch_add(1, Ordering::Relaxed);
}

/// Per-class counts since the last `reset`, by class name.
pub fn counts() -> Vec<(&'static str, u64)> {
    NAMES.iter().zip(&COUNTS).map(|(&n, c)| (n, c.load(Ordering::Relaxed))).collect()
}

/// The classes the certificate rests on. A class left out here is counted but does not force the fallback.
/// `TSRS_PURITY_IGNORE=<name>,...` drops classes for the soundness experiments.
pub fn certifying(name: &str) -> bool {
    match std::env::var("TSRS_PURITY_IGNORE") {
        Ok(list) => !list.split(',').any(|n| n == name),
        Err(_) => true,
    }
}

/// Whether any certifying mark fired.
pub fn fired() -> bool {
    counts().iter().any(|&(n, c)| c > 0 && certifying(n))
}

/// Clears every counter (before a check whose certificate is wanted).
pub fn reset() {
    for c in &COUNTS {
        c.store(0, Ordering::Relaxed);
    }
}
