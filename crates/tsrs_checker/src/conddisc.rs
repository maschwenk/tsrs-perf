//! The discriminant shortcut for conditional types (`TSRS_COND_DISCRIMINANT`; on in the fast preset, off under
//! Go-compatible history; notes/perf-cond-discriminant.md).
//!
//! `getConditionalType` decides `R extends I<"b", infer P, ...> ? X : Y` by inferring `P` from `R`, instantiating the
//! extends type with the inferences (`I<"b", P_R, ...>`, a new type for every pair of `R` and `"b"`), and checking
//! that the permissive instantiation of `R` is not assignable to that of the result. When `R` is itself a reference
//! `I<"a", ...>` to the same interface or class (not a tuple), that check ends in `relateVariances`: the arguments
//! are related position by position under the declared or measured variances, and with different string literals at
//! a position whose variance is witnessed it fails whatever the inferences are. It falls back to a structural
//! comparison only when a variance is unmeasurable or unreliable, or when the target has a `void` argument at a
//! covariant position. This module decides, before inference, that none of those can happen; the caller then takes
//! the false branch exactly as the full check would.
//!
//! Effect's RPC types are the case it is for: `HandlersServices` evaluates `IsStream`, `ExtractProvides` and
//! `ExtractRequires` (`R extends Rpc<Tag, infer ...>`) for every pair of RPC and tag, 31,684 times each on t3code's
//! 178 RPCs, and all but 27 are false.
//!
//! What the shortcut skips is internal state that never reaches output: the inference context, the instantiated
//! extends type and its permissive instantiation (types, so later types get smaller ids, in the same order), and the
//! relation cache entry for a pair that only this evaluation creates. Instantiations are counted towards the TS2589
//! budget, so a statement close to five million instantiations could stay under it; the fast preset already skips
//! instantiations in three other places with that consequence (docs/USAGE.md), so under Go-compatible history,
//! whose output must be tsgo's, the shortcut is off.
//!
//! `TSRS_COND_DISCRIMINANT=0` turns it off, `=1` forces it on under Go-compatible history too, and `=shadow` takes the
//! full path every time and panics if a conditional the shortcut would have decided is not definitely false.
//! `TSRS_COND_DISCRIMINANT_STATS=1` prints the totals at exit (shadow mode prints nothing unless asked, so outputs
//! compare).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CondDiscMode {
    Off,
    On,
    Shadow,
}

fn env_mode() -> Option<CondDiscMode> {
    static MODE: OnceLock<Option<CondDiscMode>> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("TSRS_COND_DISCRIMINANT").as_deref() {
        Ok("0" | "off") => Some(CondDiscMode::Off),
        Ok("1" | "on") => Some(CondDiscMode::On),
        Ok("shadow") => Some(CondDiscMode::Shadow),
        _ => None,
    })
}

/// The mode for a checker created now: the environment's; by default on, except under Go-compatible history.
pub fn cond_disc_mode() -> CondDiscMode {
    match env_mode() {
        Some(mode) => mode,
        None if tsrs_core::compat::go_compatible_history() => CondDiscMode::Off,
        None => CondDiscMode::On,
    }
}

fn stats_on() -> bool {
    static STATS: OnceLock<bool> = OnceLock::new();
    *STATS.get_or_init(|| {
        std::env::var("TSRS_COND_DISCRIMINANT_STATS").is_ok_and(|v| !v.is_empty() && v != "0")
    })
}

static DECIDED: AtomicU64 = AtomicU64::new(0);
static SHADOW_CONFIRMED: AtomicU64 = AtomicU64::new(0);

/// Whether `t` is `void`, or a union with a `void` member.
fn may_be_void(t: P<Type>) -> bool {
    t.flags().intersects(TypeFlags::Void)
        || t.flags().intersects(TypeFlags::Union)
            && t.types().iter().any(|m| m.flags().intersects(TypeFlags::Void))
}

/// Whether `t` is a string literal type that is not an enum member.
fn is_plain_string_literal(t: P<Type>) -> bool {
    t.flags() & (TypeFlags::StringLiteral | TypeFlags::EnumLiteral) == TypeFlags::StringLiteral
}

impl Checker {
    /// Whether `check_type extends extends_type` (the extends type instantiated with the conditional's mapper, its
    /// `infer` type parameters not yet inferred) is definitely false by a discriminant argument (module docs). The
    /// caller has established that the check type is not deferred, that the evaluation is not for a constraint and
    /// that the check is not a tuple check.
    #[inline(never)]
    pub(crate) fn conditional_discriminant_false(
        &mut self,
        root: P<ConditionalRoot>,
        check_type: P<Type>,
        extends_type: P<Type>,
    ) -> bool {
        // References to the same generic interface or class, compared by variance (`structuredTypeRelatedToWorker`):
        // not tuples, not marker types, and no alias on the target (an alias would be related by its own variances
        // first).
        if !check_type.flags().intersects(TypeFlags::Object)
            || !extends_type.flags().intersects(TypeFlags::Object)
            || !check_type.object_flags().intersects(ObjectFlags::Reference)
            || !extends_type.object_flags().intersects(ObjectFlags::Reference)
        {
            return false;
        }
        let Some(target) = check_type.target() else {
            return false;
        };
        if extends_type.target() != Some(target)
            || target.object_flags().intersects(ObjectFlags::Tuple)
            || extends_type.alias().is_some()
            || self.is_marker_type(check_type)
            || self.is_marker_type(extends_type)
        {
            return false;
        }
        // Inference reads the variances first too (`inferFromTypes`). Empty means they are being measured, where the
        // relation answers `Unknown`; unmeasurable or unreliable ones allow a structural fallback.
        let variances = self.get_variances(target);
        if variances.is_empty()
            || variances.iter().any(|v| v.intersects(VarianceFlags::AllowsStructuralFallback))
        {
            return false;
        }
        let source_args = self.get_type_arguments(check_type);
        let extends_args = self.get_type_arguments(extends_type);
        if source_args.len() != extends_args.len() || variances.len() > extends_args.len() {
            return false;
        }
        let mut discriminant = false;
        for (i, &variance) in variances.iter().enumerate() {
            let (s, e) = (source_args[i], extends_args[i]);
            if variance & VarianceFlags::VarianceMask != VarianceFlags::Independent
                && is_plain_string_literal(s)
                && is_plain_string_literal(e)
                && self.get_regular_type_of_literal_type(s)
                    != self.get_regular_type_of_literal_type(e)
            {
                discriminant = true;
                break;
            }
        }
        if !discriminant {
            return false;
        }
        // The full check relates the permissive instantiations: type variables become the wildcard type, references
        // stay references to the same target (never deferred: `isGenericType` is false for them), and the two string
        // literals stay as they are. What remains is that no argument of the instantiated extends type may be `void`
        // at a covariant position (`hasCovariantVoidArgument`). An inference is a union of source arguments,
        // `unknown` without candidates, or the `infer` parameter's constraint when the inference does not satisfy it.
        if source_args.iter().any(|&a| a.flags().intersects(TypeFlags::Void)) {
            return false;
        }
        let infer_type_parameters = root.infer_type_parameters.get();
        for &tp in infer_type_parameters {
            if let Some(constraint) = self.get_constraint_of_type_parameter(tp)
                && may_be_void(constraint)
            {
                return false;
            }
        }
        for (j, &e) in extends_args.iter().enumerate() {
            let covariant = variances
                .get(j)
                .is_some_and(|&v| v & VarianceFlags::VarianceMask == VarianceFlags::Covariant);
            if !self.could_contain_type_variables(e) {
                if covariant && e.flags().intersects(TypeFlags::Void) {
                    return false;
                }
                continue;
            }
            if infer_type_parameters.contains(&e) {
                continue;
            }
            // A reference whose arguments are this conditional's `infer` parameters or free of type variables: its
            // instantiation is a reference again, so neither `void` nor generic.
            if !e.flags().intersects(TypeFlags::Object)
                || !e.object_flags().intersects(ObjectFlags::Reference)
                || is_tuple_type_ref(e)
            {
                return false;
            }
            let inner = self.get_type_arguments(e);
            for &a in inner {
                if !infer_type_parameters.contains(&a) && self.could_contain_type_variables(a) {
                    return false;
                }
            }
        }
        if stats_on() {
            // Relaxed: a statistic, read once at exit after the checker threads are joined.
            DECIDED.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    /// Shadow mode: the full evaluation of a conditional the shortcut decided reached the definitely-false branch.
    pub(crate) fn cond_discriminant_confirmed() {
        // Relaxed: a statistic, read once at exit after the checker threads are joined.
        SHADOW_CONFIRMED.fetch_add(1, Ordering::Relaxed);
    }

    /// Shadow mode: the full evaluation of a conditional the shortcut decided did not reach the definitely-false
    /// branch.
    #[cold]
    pub(crate) fn cond_discriminant_mismatch(
        &mut self,
        check_type: P<Type>,
        extends_type: P<Type>,
        outcome: &str,
    ) -> ! {
        let check = self.type_to_string_exported(check_type);
        let extends = self.type_to_string_exported(extends_type);
        panic!(
            "TSRS_COND_DISCRIMINANT=shadow: `{check} extends {extends}` was decided false by its discriminant, but the full evaluation was {outcome}"
        );
    }

    /// Prints the process totals when `TSRS_COND_DISCRIMINANT_STATS` is set (call at exit).
    pub fn cond_discriminant_finish() {
        if !stats_on() {
            return;
        }
        // Relaxed: read at exit, after the checker threads that counted were joined.
        let g = |c: &AtomicU64| c.load(Ordering::Relaxed);
        eprintln!(
            "tsrs: conditional discriminant: {} conditionals decided false, {} confirmed by the full evaluation (shadow)",
            g(&DECIDED),
            g(&SHADOW_CONFIRMED)
        );
    }
}

/// Whether a reference is to a tuple target.
fn is_tuple_type_ref(t: P<Type>) -> bool {
    t.target().is_some_and(|target| target.object_flags().intersects(ObjectFlags::Tuple))
}
