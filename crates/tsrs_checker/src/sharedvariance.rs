//! Research prototype, not for merging: variances shared between the checkers of a program
//! (`TSRS_SHARED_VARIANCE`; off unless set, and only where `TSRS_SHARED_RESULTS` is on for the checker).
//!
//! Port of the October branch `perf/heavy-files-variance-share` (notes/perf-heavy-files.md), which was rejected
//! because a measurement's unreliable / unmeasurable marks depend on what its checker related before. `--fast`
//! now accepts history-dependent output, so this measures what the table buys and how often a shared answer differs
//! from a local measurement.
//!
//! A checker that measures a generic's variances with an empty variance stack claims the declaration, measures, and
//! publishes the result if the measurement read no transient state older than itself (the flow memo's taint frame)
//! and added no diagnostic. Another checker that needs the same declaration with an empty variance stack waits while
//! it is claimed and uses the published result. A checker that waits holds no claim, and a checker inside a claimed
//! measurement never asks the table (`Track::variance_depth`), so no checker waits for one that waits.
//!
//! `TSRS_SHARED_VARIANCE=1` uses the table, `=shadow` measures locally whenever the table has an answer and counts
//! the declarations where the two differ. `TSRS_SHARED_VARIANCE_STATS=1` prints totals at exit,
//! `TSRS_SHARED_VARIANCE_LOG=1` prints each shadow difference.

use crate::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SharedVarianceMode {
    Off,
    On,
    Shadow,
}

pub(crate) fn env_mode() -> SharedVarianceMode {
    static MODE: OnceLock<SharedVarianceMode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("TSRS_SHARED_VARIANCE").as_deref() {
        Ok("1" | "on") => SharedVarianceMode::On,
        Ok("shadow") => SharedVarianceMode::Shadow,
        _ => SharedVarianceMode::Off,
    })
}

fn flag(name: &str, cell: &'static OnceLock<bool>) -> bool {
    *cell.get_or_init(|| std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0"))
}

fn stats_on() -> bool {
    static STATS: OnceLock<bool> = OnceLock::new();
    flag("TSRS_SHARED_VARIANCE_STATS", &STATS)
}

/// `TSRS_SHARED_VARIANCE_NOWAIT=1`: a checker that finds the declaration being measured by another measures it
/// itself instead of waiting (first publisher wins).
fn no_wait() -> bool {
    static NOWAIT: OnceLock<bool> = OnceLock::new();
    flag("TSRS_SHARED_VARIANCE_NOWAIT", &NOWAIT)
}

fn log_on() -> bool {
    static LOG: OnceLock<bool> = OnceLock::new();
    flag("TSRS_SHARED_VARIANCE_LOG", &LOG)
}

static LOOKUPS: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);
static WAITS: AtomicU64 = AtomicU64::new(0);
static PUBLISHED: AtomicU64 = AtomicU64::new(0);
static NOT_PUBLISHED: AtomicU64 = AtomicU64::new(0);
static SHADOW_SAME: AtomicU64 = AtomicU64::new(0);
static SHADOW_DIFF: AtomicU64 = AtomicU64::new(0);

fn count(c: &AtomicU64) {
    if stats_on() || env_mode() == SharedVarianceMode::Shadow {
        // Relaxed: a statistic, read once at exit after the checker threads are joined.
        c.fetch_add(1, Ordering::Relaxed);
    }
}

/// (program address, first declaration address, number of type parameters).
type Key = (usize, usize, usize);

enum Slot {
    Measuring,
    Done(Box<[VarianceFlags]>),
}

struct Table {
    slots: Mutex<FxHashMap<Key, Slot>>,
    published: Condvar,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| Table {
        slots: Mutex::new(FxHashMap::default()),
        published: Condvar::new(),
    })
}

/// Empties the table; `sharedresults::join` calls it when a new program takes the shared store.
pub(crate) fn clear() {
    if let Ok(mut slots) = table().slots.lock() {
        slots.clear();
    }
}

pub(crate) enum SharedVariance {
    Found(Box<[VarianceFlags]>),
    Claimed(Claim),
    /// Shadow mode: measure locally and compare with this.
    Compare(Box<[VarianceFlags]>),
    Measure,
}

pub(crate) struct Claim {
    key: Key,
    published: bool,
}

impl Claim {
    pub(crate) fn publish(mut self, variances: &[VarianceFlags]) {
        let t = table();
        t.slots.lock().unwrap().insert(self.key, Slot::Done(variances.into()));
        self.published = true;
        count(&PUBLISHED);
        t.published.notify_all();
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        let t = table();
        if let Ok(mut slots) = t.slots.lock() {
            slots.remove(&self.key);
        }
        count(&NOT_PUBLISHED);
        t.published.notify_all();
    }
}

impl Checker {
    pub(crate) fn shared_variance_mode(&self) -> SharedVarianceMode {
        if self.shared_results == crate::sharedresults::SharedResultsMode::Off {
            SharedVarianceMode::Off
        } else {
            env_mode()
        }
    }

    pub(crate) fn shared_variance_lookup(
        &self,
        symbol: P<Symbol>,
        params: usize,
        mode: SharedVarianceMode,
    ) -> SharedVariance {
        let Some(&declaration) = symbol.declarations().first() else {
            return SharedVariance::Measure;
        };
        let key =
            (std::ptr::from_ref(self.program).cast::<()>() as usize, declaration.addr(), params);
        count(&LOOKUPS);
        let t = table();
        let mut slots = t.slots.lock().unwrap();
        let mut waited = false;
        loop {
            match slots.get(&key) {
                Some(Slot::Done(v)) => {
                    count(&HITS);
                    if mode == SharedVarianceMode::Shadow {
                        return SharedVariance::Compare(v.clone());
                    }
                    return SharedVariance::Found(v.clone());
                }
                Some(Slot::Measuring) => {
                    if mode == SharedVarianceMode::Shadow || no_wait() {
                        return SharedVariance::Measure;
                    }
                    if !waited {
                        count(&WAITS);
                        waited = true;
                    }
                    slots = t.published.wait(slots).unwrap();
                }
                None => {
                    slots.insert(key, Slot::Measuring);
                    return SharedVariance::Claimed(Claim { key, published: false });
                }
            }
        }
    }

    pub(crate) fn shared_variance_compare(
        &mut self,
        symbol: P<Symbol>,
        shared: &[VarianceFlags],
        local: &[VarianceFlags],
    ) {
        if shared == local {
            count(&SHADOW_SAME);
        } else {
            count(&SHADOW_DIFF);
            if log_on() {
                eprintln!(
                    "tsrs: shared variance: {} shared {:?} local {:?}",
                    symbol.name(),
                    shared,
                    local
                );
            }
        }
    }

    /// Prints the process totals when `TSRS_SHARED_VARIANCE_STATS` is set (call at exit).
    pub fn shared_variance_finish() {
        if !stats_on() {
            return;
        }
        // Relaxed: read at exit, after the checker threads that counted were joined.
        let g = |c: &AtomicU64| c.load(Ordering::Relaxed);
        eprintln!(
            "tsrs: shared variance: {} lookups, {} hits, {} waits, {} published, {} not published, shadow {} same {} different",
            g(&LOOKUPS),
            g(&HITS),
            g(&WAITS),
            g(&PUBLISHED),
            g(&NOT_PUBLISHED),
            g(&SHADOW_SAME),
            g(&SHADOW_DIFF)
        );
    }
}
