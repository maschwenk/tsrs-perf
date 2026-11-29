//! Share definitive relation answers within one checker pool. The 64-bit pair indexes the
//! table. Before using an answer, compare exact, bounded constructor descriptions. A type
//! whose description cannot be recovered without running the checker always misses.
use crate::*;
use rustc_hash::FxHashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

type Proof = Arc<[u64]>;
#[derive(Clone, Copy, Hash, Eq, PartialEq)]
pub(crate) struct Pair(u64, u64, u8, u32);

#[derive(Clone)]
struct Answer {
    checker: u32,
    source: Proof,
    target: Proof,
    bits: u32,
}

#[derive(Default)]
pub struct SharedAnswers {
    shards: [Mutex<FxHashMap<Pair, Answer>>; 32],
    #[cfg(feature = "identity-audit")]
    potential: [Mutex<FxHashMap<Pair, (u32, u32)>>; 32],
}

#[derive(Default)]
pub(crate) struct Local {
    store: Option<Arc<SharedAnswers>>,
    proofs: FxHashMap<u32, Option<Proof>>,
    pub(crate) epoch: u64,
    pub(crate) depth: u32,
}

pub(crate) struct Ticket {
    key: Pair,
    source: P<Type>,
    target: P<Type>,
    epoch: u64,
    diagnostics: u32,
    #[cfg(feature = "identity-audit")]
    potential: Option<u64>,
}

#[cfg(feature = "identity-audit")]
thread_local! { static LOCAL_WORK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }
#[cfg(feature = "identity-audit")]
static TOTAL_WORK: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "identity-audit")]
static POTENTIAL_WORK: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "identity-audit")]
static POTENTIAL_HITS: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "identity-audit")]
static POTENTIAL_DIFFER: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "identity-audit")]
fn count_uncertified_operands() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("TSRS_ANSWER_POTENTIAL").is_some())
}

#[cfg(feature = "identity-audit")]
pub(crate) fn count_recursive_work() {
    LOCAL_WORK.set(LOCAL_WORK.get() + 1);
    TOTAL_WORK.fetch_add(1, Relaxed);
}

#[cfg(feature = "identity-audit")]
impl Drop for Ticket {
    fn drop(&mut self) {
        if let Some(start) = self.potential {
            POTENTIAL_HITS.fetch_add(1, Relaxed);
            POTENTIAL_WORK.fetch_add(LOCAL_WORK.get() - start + 1, Relaxed);
        }
    }
}

static PUBLISHED: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);
static REJECTED: AtomicU64 = AtomicU64::new(0);
static HASH_CLASH: AtomicU64 = AtomicU64::new(0);
static DISAGREED: AtomicU64 = AtomicU64::new(0);

fn count(a: &AtomicU64) {
    #[cfg(feature = "identity-audit")]
    a.fetch_add(1, Relaxed);
    #[cfg(not(feature = "identity-audit"))]
    let _ = a;
}

impl SharedAnswers {
    fn shard(&self, key: Pair) -> &Mutex<FxHashMap<Pair, Answer>> {
        &self.shards[((key.0 ^ key.1.rotate_left(19)) as usize) & (self.shards.len() - 1)]
    }
}

impl Checker {
    pub fn use_shared_answers(&mut self, store: Arc<SharedAnswers>) {
        self.answers.store = Some(store);
    }

    #[inline]
    pub(crate) fn sharing_answers(&self) -> bool {
        self.answers.store.is_some()
    }

    // Any consulted local relation entry lacks a certificate about its earlier computation.
    // Also invalidate the enclosing attempt when a recursive comparison borrows an
    // assumption or hits a limit, including an attempt in a different nested Relater.
    #[inline]
    pub(crate) fn uncertified_relation(&mut self) {
        if self.sharing_answers() {
            self.answers.epoch = self.answers.epoch.wrapping_add(1);
        }
    }

    pub(crate) fn start_shared_answer(
        &mut self,
        s: P<Type>,
        t: P<Type>,
        relation: P<Relation>,
        intersection: IntersectionState,
    ) -> (Option<Ticket>, Option<RelationComparisonResult>) {
        if s.ident() == 0
            || t.ident() == 0
            || !self.variance_stack.is_empty()
            || !self.type_resolutions.is_empty()
        {
            return (None, None);
        }
        let kind = crate::workcensus::rel_kind(self, relation);
        if kind >= 5 {
            return (None, None);
        }
        let key = Pair(s.ident(), t.ident(), kind, intersection.bits());
        // A generous shadow census: a previously published definitive pair counts
        // even without an exact operand certificate. Always run the local comparison.
        #[cfg(feature = "identity-audit")]
        if self.answer_shadow && count_uncertified_operands() {
            let store = self.answers.store.as_ref().unwrap();
            let shard = (key.0 ^ key.1.rotate_left(19)) as usize & 31;
            let entry = store.potential[shard].lock().unwrap().get(&key).copied();
            let potential =
                entry.filter(|&(writer, _)| writer != self.id).map(|_| LOCAL_WORK.get());
            return (
                Some(Ticket {
                    key,
                    source: s,
                    target: t,
                    epoch: self.answers.epoch,
                    diagnostics: self.diagnostic_adds,
                    potential,
                }),
                None,
            );
        }
        let entry =
            self.answers.store.as_ref().unwrap().shard(key).lock().unwrap().get(&key).cloned();
        if let Some(a) = entry {
            if a.checker == self.id {
                return (None, None);
            }
            if self.proof(s).as_ref() == Some(&a.source)
                && self.proof(t).as_ref() == Some(&a.target)
            {
                count(&HITS);
                if !self.answer_shadow {
                    return (None, Some(RelationComparisonResult::from_bits_retain(a.bits)));
                }
            } else {
                count(&HASH_CLASH);
                return (None, None);
            }
        }
        (
            Some(Ticket {
                key,
                source: s,
                target: t,
                epoch: self.answers.epoch,
                diagnostics: self.diagnostic_adds,
                #[cfg(feature = "identity-audit")]
                potential: None,
            }),
            None,
        )
    }

    pub(crate) fn finish_shared_answer(&mut self, ticket: Ticket, bits: RelationComparisonResult) {
        if ticket.epoch != self.answers.epoch || ticket.diagnostics != self.diagnostic_adds {
            return;
        }
        #[cfg(feature = "identity-audit")]
        if self.answer_shadow && count_uncertified_operands() {
            let store = self.answers.store.as_ref().unwrap();
            let shard = (ticket.key.0 ^ ticket.key.1.rotate_left(19)) as usize & 31;
            let mut table = store.potential[shard].lock().unwrap();
            let saved = table.entry(ticket.key).or_insert((self.id, bits.bits()));
            if saved.1 != bits.bits() {
                POTENTIAL_DIFFER.fetch_add(1, Relaxed);
            }
            return;
        }
        let Some(source) = self.proof(ticket.source) else {
            count(&REJECTED);
            return;
        };
        let Some(target) = self.proof(ticket.target) else {
            count(&REJECTED);
            return;
        };
        let mut table = self.answers.store.as_ref().unwrap().shard(ticket.key).lock().unwrap();
        match table.entry(ticket.key) {
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(Answer { checker: self.id, source, target, bits: bits.bits() });
                count(&PUBLISHED);
            }
            std::collections::hash_map::Entry::Occupied(e) => {
                let existing = e.get();
                if source != existing.source || target != existing.target {
                    count(&HASH_CLASH);
                } else if existing.bits != bits.bits() {
                    DISAGREED.fetch_add(1, Relaxed);
                    // This is a prototype. Refuse to deliver diagnostics on a contradicted
                    // proof, including when an earlier checker had already consumed it.
                    assert!(self.answer_shadow, "inconsistent certified relation answers");
                }
            }
        }
    }

    fn proof(&mut self, t: P<Type>) -> Option<Proof> {
        if let Some(p) = self.answers.proofs.get(&t.id.0) {
            return p.clone();
        }
        let mut words = Vec::new();
        let proof = self.write_proof(t, &mut words, 0).then(|| Arc::<[u64]>::from(words));
        self.answers.proofs.insert(t.id.0, proof.clone());
        proof
    }

    // Only shared binder/AST addresses are compared as tokens; the table never dereferences
    // them and owns all other data. Lengths and tags make the encoding unambiguous.
    fn write_proof(&self, t: P<Type>, w: &mut Vec<u64>, depth: usize) -> bool {
        if t.ident() == 0 || depth > 12 || w.len() > 192 {
            return false;
        }
        let child = |w: &mut Vec<u64>, t: P<Type>| self.write_proof(t, w, depth + 1);
        w.push(u64::from(t.flags().bits()));
        w.push(u64::from(t.object_flags_lazy().intersects(ObjectFlags::FromTypeNode)));
        if let Some(a) = t.alias() {
            let Some(sym) = a.symbol.get() else {
                return false;
            };
            w.extend([1, sym.addr() as u64, a.type_arguments.get().len() as u64]);
            if !a.type_arguments.get().iter().all(|&t| child(w, t)) {
                return false;
            }
        } else {
            w.push(0);
        }
        if let Some(&code) = self.builtin_proofs.get(&t.id.0) {
            w.extend([1, code.as_ptr() as u64, code.len() as u64]);
            return true;
        }
        if let Some(s) = t.symbol() {
            if self.declared_type_links.try_get(s).is_some_and(|l| l.declared_type.get() == Some(t))
            {
                if t.object_flags_lazy().intersects(ObjectFlags::Class | ObjectFlags::Interface)
                    && (s.declarations().len() != 1 || s.declarations()[0].symbol() != Some(s))
                {
                    let declarations = s.declarations();
                    if declarations.is_empty() || declarations.len() > 24 {
                        return false;
                    }
                    let owns =
                        |owner| owner == s || self.merged_symbols.get(&owner).copied() == Some(s);
                    let mut anchors = Vec::with_capacity(declarations.len());
                    for &d in declarations {
                        let role = if d.symbol().is_some_and(owns) {
                            1
                        } else if d.local_symbol().is_some_and(owns) {
                            2
                        } else {
                            return false;
                        };
                        anchors.push((d.addr() as u64, role));
                    }
                    anchors.sort_unstable();
                    w.extend([9, anchors.len() as u64]);
                    for (node, role) in anchors {
                        w.extend([node, role]);
                    }
                    return true;
                }
                w.extend([2, s.addr() as u64]);
                return true;
            }
            if self.value_symbol_links.try_get(s).is_some_and(|l| l.resolved_type.get() == Some(t))
            {
                w.extend([3, s.addr() as u64]);
                return true;
            }
            if let [decl] = s.declarations()
                && self
                    .type_node_links
                    .try_get(*decl)
                    .is_some_and(|l| l.resolved_type.get() == Some(t))
            {
                w.extend([4, decl.addr() as u64]);
                return true;
            }
        }
        if t.flags().intersects(TypeFlags::StringLiteral | TypeFlags::NumberLiteral)
            && !t.flags().intersects(TypeFlags::EnumLiteral)
        {
            let l = t.as_literal_type();
            w.extend([5, u64::from(l.regular_type.get() == Some(t))]);
            match l.value.get() {
                Some(LiteralValue::String(s)) if s.len() <= 128 => {
                    w.push(s.len() as u64);
                    for chunk in s.as_bytes().chunks(8) {
                        let mut bytes = [0; 8];
                        bytes[..chunk.len()].copy_from_slice(chunk);
                        w.push(u64::from_le_bytes(bytes));
                    }
                    return true;
                }
                Some(LiteralValue::Number(n)) => {
                    w.push(n.0.to_bits());
                    return true;
                }
                _ => return false,
            }
        }
        if t.flags().intersects(TypeFlags::Object)
            && t.object_flags_lazy().intersects(ObjectFlags::Tuple)
        {
            let d = t.as_tuple_type();
            let elements = d.element_infos.get();
            if elements.len() > 12 {
                return false;
            }
            w.extend([6, u64::from(d.readonly.get()), elements.len() as u64]);
            for e in elements {
                w.extend([
                    u64::from(e.flags.bits()),
                    e.labeled_declaration.map_or(0, |n| n.addr() as u64),
                ]);
            }
            return true;
        }
        if t.flags().intersects(TypeFlags::TypeParameter) {
            let p = t.as_type_parameter();
            if p.is_this_type()
                && p.mapper.get().is_none()
                && let Some(parent) = p.constraint.get()
                && parent.flags().intersects(TypeFlags::Object)
                && parent
                    .object_flags_lazy()
                    .intersects(ObjectFlags::Class | ObjectFlags::Interface)
                && parent.as_interface_type().this_type.get() == Some(t)
            {
                w.push(10);
                return child(w, parent);
            }
        }
        if t.flags().intersects(TypeFlags::Object)
            && t.object_flags_lazy().intersects(ObjectFlags::Reference)
            && let Some(r) = t.try_as_type_reference()
            && let Some(target) = r.target.get()
            && target != t
        {
            if let Some(node) = r.node.get() {
                if r.mapper.get().is_some() {
                    return false;
                }
                w.extend([11, node.addr() as u64]);
                return child(w, target);
            }
            if let Some(args) = r.resolved_type_arguments.get() {
                w.extend([7, args.len() as u64]);
                return child(w, target) && args.iter().all(|&t| child(w, t));
            }
        }
        if t.flags().intersects(TypeFlags::Union) && t.as_union_type().origin().is_none() {
            w.extend([8, t.types().len() as u64]);
            return t.types().iter().all(|&t| child(w, t));
        }
        false
    }
}

pub(crate) fn print_stats() {
    #[cfg(feature = "identity-audit")]
    eprintln!(
        "IDENTITY_POTENTIAL work={} saved={} hits={} disagreed={}",
        TOTAL_WORK.load(Relaxed),
        POTENTIAL_WORK.load(Relaxed),
        POTENTIAL_HITS.load(Relaxed),
        POTENTIAL_DIFFER.load(Relaxed)
    );
    if cfg!(feature = "identity-audit") {
        eprintln!(
            "IDENTITY_SHARED published={} hits={} rejected={} shape_mismatch={} disagreed={}",
            PUBLISHED.load(Relaxed),
            HITS.load(Relaxed),
            REJECTED.load(Relaxed),
            HASH_CLASH.load(Relaxed),
            DISAGREED.load(Relaxed)
        );
    }
}
