//! Names for type constructors in the creation-time identity experiment. Zero propagates
//! through a constructor if one of its semantic inputs is unknown. Eligible fast-mode comparisons use these names to index exact operand certificates.

use crate::types::{Type, TypeAlias};
use tsrs_ast::{Node, NodeFlags, Symbol, SymbolFlags};
use tsrs_core::ptr::P;

#[derive(Clone, Copy)]
#[repr(u64)]
pub enum Tag {
    Builtin = 1,
    StringLiteral,
    NumberLiteral,
    BigIntLiteral,
    EnumLiteral,
    FreshLiteral,
    UniqueSymbol,
    DeclaredClassOrInterface,
    ThisType,
    DeclaredTypeParameter,
    SymbolType,
    TypeNode,
    Reference,
    TupleTarget,
    TupleParameter,
    Union,
    Intersection,
    Index,
    IndexedAccess,
    TemplateLiteral,
    StringMapping,
    Substitution,
    ObjectInstantiation,
    MappedParameter,
    DeferredReference,
    Alias,
    DeclaredSignature,
    ReturnOnlySignature,
    MergedClassOrInterface,
}

#[inline]
fn fold(a: u64, b: u64) -> u64 {
    let m = u128::from(a ^ 0xa076_1d64_78bd_642f) * u128::from(b ^ 0xe703_7ed1_a0b4_28db);
    m as u64 ^ (m >> 64) as u64
}

pub fn hash_of<T: std::hash::Hash>(v: &T) -> u64 {
    use std::hash::Hasher;
    let mut h = rustc_hash::FxHasher::default();
    v.hash(&mut h);
    h.finish()
}

#[derive(Clone, Copy)]
pub struct Ident(u64);

impl Ident {
    pub(crate) const NONE: Self = Self(0);

    #[inline]
    pub(crate) fn new(tag: Tag) -> Self {
        Self(fold(tag as u64, 0x9e37_79b9_7f4a_7c15))
    }

    #[inline]
    pub(crate) fn u64(self, value: u64) -> Self {
        if self.0 == 0 {
            return self;
        }
        // A fold to zero also declines to name the type.
        Self(fold(self.0, value))
    }

    #[inline]
    pub(crate) fn ty(self, t: P<Type>) -> Self {
        let child = t.ident();
        if child == 0 { Self(0) } else { self.u64(child) }
    }

    #[inline]
    pub(crate) fn types(mut self, ts: &[P<Type>]) -> Self {
        self = self.u64(ts.len() as u64);
        for &t in ts {
            if self.0 == 0 {
                break;
            }
            self = self.ty(t);
        }
        self
    }

    // A union's local sort can break ties with a type number. Summing a mix of
    // each member makes the digest independent of that order. Arity is part of the key.
    #[inline]
    fn members(self, ts: &[P<Type>]) -> Self {
        let mut sum = 0u64;
        for &t in ts {
            let h = t.ident();
            if h == 0 {
                return Self(0);
            }
            sum = sum.wrapping_add(fold(0x517c_c1b7_2722_0a95, h));
        }
        self.u64(ts.len() as u64).u64(sum)
    }

    pub(crate) fn union(
        self,
        types: &[P<Type>],
        origin: Option<P<Type>>,
        alias: Option<P<TypeAlias>>,
    ) -> Self {
        // An origin can be a partially resolved keyof or an uninterned expression recording
        // how the constituents were reduced. The reduced result alone is not its cache key.
        if origin.is_some() {
            return Self(0);
        }
        self.members(types).alias(alias)
    }

    #[inline]
    pub(crate) fn str(self, s: &str) -> Self {
        self.u64(xxhash_rust::xxh3::xxh3_64(s.as_bytes()))
    }

    pub(crate) fn symbol(self, s: P<Symbol>) -> Self {
        if self.0 == 0 || s.flags().intersects(SymbolFlags::Transient) {
            return Self(0);
        }
        // Only the binder's symbol can use this declaration as its name. Synthesized
        // symbols can borrow a declaration while holding a different mapper or member set.
        let &[d] = s.declarations() else {
            return Self(0);
        };
        let role = if d.symbol() == Some(s) {
            1
        } else if d.local_symbol() == Some(s) {
            2
        } else {
            return Self(0);
        };
        self.u64(role).node(d)
    }

    pub(crate) fn node(self, n: P<Node>) -> Self {
        if self.0 == 0 || n.flags().intersects(NodeFlags::Synthesized) || n.end() <= n.pos() {
            return Self(0);
        }
        let (Some(start), Some(end)) = (n.pos().source_offset(), n.end().source_offset()) else {
            return Self(0);
        };
        let Some(file) = tsrs_ast::get_source_file_of_node(n) else {
            return Self(0);
        };
        self.str(file.path().as_str())
            .u64(n.kind() as u64)
            .u64(u64::from(start))
            .u64(u64::from(end))
    }

    #[inline]
    pub(crate) fn opt_symbol(self, s: Option<P<Symbol>>) -> Self {
        s.map_or(Self(0), |s| self.symbol(s))
    }

    #[inline]
    pub(crate) fn alias(self, alias: Option<P<TypeAlias>>) -> Self {
        if self.0 == 0 {
            return self;
        }
        match alias {
            None => self.u64(0),
            Some(a) => {
                self.u64(Tag::Alias as u64).opt_symbol(a.symbol.get()).types(a.type_arguments.get())
            }
        }
    }
}

impl crate::checker::Checker {
    #[inline]
    pub(crate) fn tid(&self, tag: Tag) -> Ident {
        if self.type_ident { Ident::new(tag) } else { Ident(0) }
    }

    #[inline]
    #[cfg_attr(
        not(feature = "identity-audit"),
        expect(
            clippy::unused_self,
            reason = "audit builds validate the assignment in this checker"
        )
    )]
    pub(crate) fn set_tid(&self, t: P<Type>, ident: Ident) {
        if ident.0 != 0 {
            #[cfg(feature = "identity-audit")]
            self.ident_audit.borrow_mut().assign(t, ident.0);
            t.set_ident(ident.0);
        }
    }

    pub(crate) fn name_builtin(&mut self, t: P<Type>, name: &'static str) {
        if self.type_ident && t.ident() == 0 {
            self.set_tid(t, Ident::new(Tag::Builtin).str(name));
            self.builtin_proofs.insert(t.id.0, name);
        }
    }

    // Merging builds a private Symbol in each checker. Its binder declarations are
    // shared. Require every declaration's actual binder owner to merge to this
    // symbol before accepting the entire, order-independent set as its identity.
    pub(crate) fn class_ident(&self, s: P<Symbol>) -> Ident {
        if !self.type_ident {
            return Ident::NONE;
        }
        let original = Ident::new(Tag::DeclaredClassOrInterface).symbol(s);
        if original.0 != 0 {
            return original;
        }
        let declarations = s.declarations();
        if declarations.is_empty() {
            return Ident::NONE;
        }
        let owns =
            |binder: P<Symbol>| binder == s || self.merged_symbols.get(&binder).copied() == Some(s);
        let mut members = Vec::with_capacity(declarations.len());
        for &d in declarations {
            let role = if d.symbol().is_some_and(owns) {
                1
            } else if d.local_symbol().is_some_and(owns) {
                2
            } else {
                return Ident::NONE;
            };
            let name = Ident::new(Tag::MergedClassOrInterface).u64(role).node(d);
            if name.0 == 0 {
                return Ident::NONE;
            }
            members.push(name.0);
        }
        members.sort_unstable();
        members.iter().fold(
            Ident::new(Tag::MergedClassOrInterface).u64(members.len() as u64),
            |name, &member| name.u64(member),
        )
    }

    pub fn identity_audit_finish() {
        #[cfg(feature = "identity-audit")]
        audit::finish();
        crate::shared_answers::print_stats();
    }
}

#[cfg(feature = "identity-audit")]
pub mod audit {
    use super::*;
    use rustc_hash::FxHashMap;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    pub fn add(counter: &AtomicU64, value: u64) {
        // These statistics publish no data. Worker joins synchronize final reporting.
        counter.fetch_add(value, Relaxed);
    }

    pub fn total(counter: &AtomicU64) -> u64 {
        // Reporting starts after the checkers have finished updating their counters.
        counter.load(Relaxed)
    }

    static COLLISIONS: AtomicU64 = AtomicU64::new(0);
    static SPLITS: AtomicU64 = AtomicU64::new(0);
    static CHECKED: AtomicU64 = AtomicU64::new(0);
    static OUTER: AtomicU64 = AtomicU64::new(0);
    static OUTER_BOTH: AtomicU64 = AtomicU64::new(0);
    static MISSES: AtomicU64 = AtomicU64::new(0);
    static MISSES_BOTH: AtomicU64 = AtomicU64::new(0);
    const GROUPS: &[&str] = &[
        "unbound_parameter",
        "fresh_literal",
        "signature",
        "anonymous",
        "mapped",
        "reference",
        "union",
        "intersection",
        "conditional",
        "other",
    ];
    static UNKNOWN: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
    static CLASH: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

    // Inspect only the inputs already on a type. Never force a lazy argument or member.
    fn group(t: P<Type>, depth: u8) -> usize {
        use crate::types::{ObjectFlags as O, TypeFlags as F};
        let flags = t.flags();
        let object = t.object_flags_lazy();
        if flags.intersects(F::TypeParameter) {
            return 0;
        }
        if flags.intersects(F::Object) {
            if object.intersects(O::ObjectLiteral) {
                return 1;
            }
            if object.intersects(O::SingleSignatureType) {
                return 2;
            }
            if object.intersects(O::Mapped | O::ReverseMapped) {
                return 4;
            }
            if object.intersects(O::Reference) {
                if depth > 0
                    && let Some(r) = t.try_as_type_reference()
                {
                    if let Some(target) = r.target.get()
                        && target != t
                        && target.ident() == 0
                    {
                        return group(target, depth - 1);
                    }
                    if let Some(args) = r.resolved_type_arguments.get()
                        && let Some(&a) = args.iter().find(|a| a.ident() == 0)
                    {
                        return group(a, depth - 1);
                    }
                }
                return 5;
            }
            return 3;
        }
        if flags.intersects(F::Union | F::Intersection) {
            if depth > 0
                && let Some(&a) = t.types().iter().find(|a| a.ident() == 0)
            {
                return group(a, depth - 1);
            }
            return if flags.intersects(F::Union) { 6 } else { 7 };
        }
        if flags.intersects(F::Conditional) {
            return 8;
        }
        9
    }

    #[derive(Default)]
    pub struct Audit {
        reverse: FxHashMap<u64, u32>,
    }

    impl Audit {
        pub fn assign(&mut self, t: P<Type>, h: u64) {
            if t.ident() != 0 && t.ident() != h {
                add(&SPLITS, 1);
            }
            if let Some(existing) = self.reverse.insert(h, t.id.0)
                && existing != t.id.0
            {
                add(&COLLISIONS, 1);
                add(&CLASH[group(t, 0)], 1);
            }
        }
    }

    // Compare the identity built from the incoming arguments with the one returned by
    // the checker's own interner. The release binary omits this second construction.
    pub fn hit(t: P<Type>, expected: Ident) {
        add(&CHECKED, 1);
        if t.ident() != expected.0 {
            add(&SPLITS, 1);
        }
    }

    pub fn relation(source: P<Type>, target: P<Type>, miss: bool) {
        let both = u64::from(source.ident() != 0 && target.ident() != 0);
        add(&OUTER, 1);
        add(&OUTER_BOTH, both);
        if miss {
            add(&MISSES, 1);
            add(&MISSES_BOTH, both);
            for t in [source, target] {
                if t.ident() == 0 {
                    add(&UNKNOWN[group(t, 6)], 1);
                }
            }
        }
    }

    pub fn finish() {
        for (i, label) in GROUPS.iter().enumerate() {
            eprintln!("IDENTITY_GROUP {label} {} {}", total(&UNKNOWN[i]), total(&CLASH[i]));
        }
        eprintln!(
            "IDENTITY_AUDIT outer={} both={} misses={} keyed_misses={} collisions={} splits={} hits_checked={}",
            total(&OUTER),
            total(&OUTER_BOTH),
            total(&MISSES),
            total(&MISSES_BOTH),
            total(&COLLISIONS),
            total(&SPLITS),
            total(&CHECKED)
        );
    }
}
