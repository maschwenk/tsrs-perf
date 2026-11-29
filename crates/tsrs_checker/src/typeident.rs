//! Names for type constructors in the creation-time identity experiment. Zero propagates
//! through a constructor if one of its semantic inputs is unknown. Only fast-mode consumers read these names.

use crate::types::{Type, TypeAlias};
use tsrs_ast::{Node, NodeFlags, Symbol, SymbolFlags};
use tsrs_core::ptr::P;

#[derive(Clone, Copy)]
#[repr(u64)]
pub(crate) enum Tag {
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

pub(crate) fn hash_of<T: std::hash::Hash>(v: &T) -> u64 {
    use std::hash::Hasher;
    let mut h = rustc_hash::FxHasher::default();
    v.hash(&mut h);
    h.finish()
}

#[derive(Clone, Copy)]
pub(crate) struct Ident(u64, u8);

impl Ident {
    pub(crate) const NONE: Self = Self(0, 0);

    pub(crate) fn known(self) -> bool {
        self.0 != 0
    }

    #[inline]
    pub(crate) fn new(tag: Tag) -> Self {
        Self(fold(tag as u64, 0x9e37_79b9_7f4a_7c15), 1)
    }

    #[inline]
    pub(crate) fn u64(self, value: u64) -> Self {
        if self.0 == 0 {
            return self;
        }
        // A fold to zero also declines to name the type.
        Self(fold(self.0, value), self.1)
    }

    #[inline]
    pub(crate) fn ty(self, t: P<Type>) -> Self {
        let child = t.ident();
        if self.0 == 0 || child == 0 {
            return Self::NONE;
        }
        let mut result = self.u64(child);
        result.1 = result.1.max(t.constructor_height.get().saturating_add(1));
        result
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
    fn members(mut self, ts: &[P<Type>]) -> Self {
        let mut sum = 0u64;
        for &t in ts {
            let h = t.ident();
            if h == 0 {
                return Self(0, 0);
            }
            self.1 = self.1.max(t.constructor_height.get().saturating_add(1));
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
            return Self(0, 0);
        }
        self.members(types).alias(alias)
    }

    #[inline]
    pub(crate) fn str(self, s: &str) -> Self {
        self.u64(xxhash_rust::xxh3::xxh3_64(s.as_bytes()))
    }

    pub(crate) fn symbol(self, s: P<Symbol>) -> Self {
        if self.0 == 0 || s.flags().intersects(SymbolFlags::Transient) {
            return Self(0, 0);
        }
        // Only the binder's symbol can use this declaration as its name. Synthesized
        // symbols can borrow a declaration while holding a different mapper or member set.
        let &[d] = s.declarations() else {
            return Self(0, 0);
        };
        let role = if d.symbol() == Some(s) {
            1
        } else if d.local_symbol() == Some(s) {
            2
        } else {
            return Self(0, 0);
        };
        self.u64(role).node(d)
    }

    pub(crate) fn node(self, n: P<Node>) -> Self {
        if self.0 == 0 || n.flags().intersects(NodeFlags::Synthesized) || n.end() <= n.pos() {
            return Self(0, 0);
        }
        let (Some(start), Some(end)) = (n.pos().source_offset(), n.end().source_offset()) else {
            return Self(0, 0);
        };
        let Some(file) = tsrs_ast::get_source_file_of_node(n) else {
            return Self(0, 0);
        };
        self.str(file.path().as_str())
            .u64(n.kind() as u64)
            .u64(u64::from(start))
            .u64(u64::from(end))
    }

    #[inline]
    pub(crate) fn opt_symbol(self, s: Option<P<Symbol>>) -> Self {
        s.map_or(Self(0, 0), |s| self.symbol(s))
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
        if self.type_ident { Ident::new(tag) } else { Ident::NONE }
    }

    #[inline]
    pub(crate) fn set_tid(&self, t: P<Type>, ident: Ident) {
        if ident.0 != 0 {
            #[cfg(feature = "identity-audit")]
            self.ident_audit.borrow_mut().assign(t, ident.0);
            t.set_ident(ident.0);
            t.constructor_height.set(ident.1);
        }
    }

    pub(crate) fn name_builtin(&self, t: P<Type>, name: &str) {
        if self.type_ident && t.ident() == 0 {
            self.set_tid(t, Ident::new(Tag::Builtin).str(name));
        }
    }

    pub fn identity_audit_finish() {
        #[cfg(feature = "identity-audit")]
        audit::finish();
    }
}

#[cfg(feature = "identity-audit")]
pub(crate) mod audit {
    use super::*;
    use rustc_hash::FxHashMap;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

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
    pub(crate) struct Audit {
        reverse: FxHashMap<u64, u32>,
    }

    impl Audit {
        pub(crate) fn assign(&mut self, t: P<Type>, h: u64) {
            if t.ident() != 0 && t.ident() != h {
                SPLITS.fetch_add(1, Relaxed);
            }
            if let Some(existing) = self.reverse.insert(h, t.id.0)
                && existing != t.id.0
            {
                COLLISIONS.fetch_add(1, Relaxed);
                CLASH[group(t, 0)].fetch_add(1, Relaxed);
            }
        }
    }

    // Compare the identity built from the incoming arguments with the one returned by
    // the checker's own interner. The release binary omits this second construction.
    pub(crate) fn hit(t: P<Type>, expected: Ident) {
        CHECKED.fetch_add(1, Relaxed);
        if t.ident() != expected.0 {
            SPLITS.fetch_add(1, Relaxed);
        }
    }

    pub(crate) fn relation(source: P<Type>, target: P<Type>, miss: bool) {
        let both = u64::from(source.ident() != 0 && target.ident() != 0);
        OUTER.fetch_add(1, Relaxed);
        OUTER_BOTH.fetch_add(both, Relaxed);
        if miss {
            MISSES.fetch_add(1, Relaxed);
            MISSES_BOTH.fetch_add(both, Relaxed);
            for t in [source, target] {
                if t.ident() == 0 {
                    UNKNOWN[group(t, 6)].fetch_add(1, Relaxed);
                }
            }
        }
    }

    pub(crate) fn finish() {
        for (i, label) in GROUPS.iter().enumerate() {
            eprintln!(
                "IDENTITY_GROUP {label} {} {}",
                UNKNOWN[i].load(Relaxed),
                CLASH[i].load(Relaxed)
            );
        }
        eprintln!(
            "IDENTITY_AUDIT outer={} both={} misses={} keyed_misses={} collisions={} splits={} hits_checked={}",
            OUTER.load(Relaxed),
            OUTER_BOTH.load(Relaxed),
            MISSES.load(Relaxed),
            MISSES_BOTH.load(Relaxed),
            COLLISIONS.load(Relaxed),
            SPLITS.load(Relaxed),
            CHECKED.load(Relaxed)
        );
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Nesting {
    Legacy,
    OriginOnly,
    Levels,
    Steps,
    WrittenSteps,
    WrittenLevels,
    WrittenLocal,
    KnownSteps,
    NamedOrder,
}

impl Nesting {
    pub(crate) fn configured() -> Self {
        if !tsrs_core::fast::enabled() {
            return Self::Legacy;
        }
        match std::env::var("TSRS_NESTING").as_deref() {
            Ok("legacy") => Self::Legacy,
            Ok("origin") => Self::OriginOnly,
            Ok("levels") => Self::Levels,
            Ok("written-steps") => Self::WrittenSteps,
            Ok("written-levels") => Self::WrittenLevels,
            Ok("written-local") => Self::WrittenLocal,
            Ok("known-steps") => Self::KnownSteps,
            Ok("named-order") => Self::NamedOrder,
            _ => Self::Steps,
        }
    }

    // A growing instantiation adds constructors to its arguments. Compare this
    // stable height at consecutive occurrences of the same recursion origin.
    // Unnamed types have height zero. Equal heights use the stable type name to break the tie.
    #[inline]
    pub(crate) fn counts(self, t: P<Type>, previous: Option<P<Type>>) -> bool {
        if matches!(self, Self::KnownSteps | Self::NamedOrder)
            && (t.ident() == 0 || previous.is_some_and(|p| p.ident() == 0))
        {
            return previous.is_none_or(|p| t.id >= p.id);
        }
        match self {
            Self::Legacy | Self::OriginOnly | Self::WrittenLocal => {
                previous.is_none_or(|p| t.id >= p.id)
            }
            Self::Levels
            | Self::Steps
            | Self::WrittenSteps
            | Self::WrittenLevels
            | Self::KnownSteps
            | Self::NamedOrder => match previous {
                Some(p) => {
                    (t.constructor_height.get(), t.ident())
                        >= (p.constructor_height.get(), p.ident())
                }
                None => matches!(self, Self::Levels | Self::WrittenLevels | Self::NamedOrder),
            },
        }
    }
}

#[derive(Default)]
pub struct WrittenReferences(rustc_hash::FxHashMap<u64, Vec<WrittenType>>);

#[derive(Eq, PartialEq)]
struct WrittenType {
    declarations: Vec<usize>,
    keywords: Vec<crate::Kind>,
}

fn declaration_set(s: P<Symbol>) -> Vec<usize> {
    let mut result: Vec<_> = s.declarations().iter().map(|d| d.addr()).collect();
    result.sort_unstable();
    result
}

impl crate::Checker {
    // Compute only forms whose syntax determines the exact constructor inputs.
    // A hash selects candidates; the bound generic and every keyword must agree.
    // Merging builds a private Symbol in each checker. Its binder declarations are
    // shared. Require every declaration's actual binder owner to merge to this
    // symbol before accepting the entire, order-independent set as its identity.
    pub(crate) fn class_ident(&self, s: P<Symbol>) -> Ident {
        if !self.type_ident {
            return Ident::NONE;
        }
        let original = Ident::new(Tag::DeclaredClassOrInterface).symbol(s);
        if original.known() {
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
            if !name.known() {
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

    fn argument_keyword(n: P<Node>) -> crate::Kind {
        if n.kind() == crate::Kind::LiteralType {
            n.as_literal_type_node().literal.kind()
        } else {
            n.kind()
        }
    }

    fn keyword_type(&self, k: crate::Kind) -> Option<P<Type>> {
        use crate::Kind as K;
        Some(match k {
            K::AnyKeyword => self.any_type,
            K::UnknownKeyword => self.unknown_type,
            K::StringKeyword => self.string_type,
            K::NumberKeyword => self.number_type,
            K::BigIntKeyword => self.bigint_type,
            K::BooleanKeyword => self.boolean_type,
            K::TrueKeyword => self.regular_true_type,
            K::FalseKeyword => self.regular_false_type,
            K::SymbolKeyword => self.es_symbol_type,
            K::VoidKeyword => self.void_type,
            K::UndefinedKeyword => self.undefined_type,
            K::NullKeyword => self.null_type,
            K::NeverKeyword => self.never_type,
            K::ObjectKeyword => self.non_primitive_type,
            _ => return None,
        })
    }

    pub fn collect_written_references(
        program: &'static dyn crate::Program,
    ) -> Option<std::sync::Arc<WrittenReferences>> {
        if !matches!(
            Nesting::configured(),
            Nesting::WrittenSteps | Nesting::WrittenLevels | Nesting::WrittenLocal
        ) {
            return None;
        }
        // Resolving a written name can populate checker links. Isolate those links
        // from the checkers that will produce diagnostics. All lasting entries are
        // exact descriptions of syntax in this program.
        let mut scan = crate::new_checker(program);
        let mut result = WrittenReferences::default();
        let mut nodes = Vec::new();
        for &file in program.source_files() {
            nodes.push(file.as_node());
            while let Some(node) = nodes.pop() {
                node.for_each_child_static(&mut |child| {
                    nodes.push(child);
                    false
                });
                if node.kind() != crate::Kind::TypeReference {
                    continue;
                }
                let args = node.type_arguments();
                if args.is_empty()
                    || !args.iter().all(|n| scan.keyword_type(Self::argument_keyword(*n)).is_some())
                {
                    continue;
                }
                let Some(symbol) = scan.resolve_entity_name(
                    node.as_type_reference_node().type_name,
                    SymbolFlags::Type,
                    true,
                    false,
                    None,
                ) else {
                    continue;
                };
                let symbol = scan.get_merged_symbol(symbol);
                if !symbol.flags().intersects(SymbolFlags::Class | SymbolFlags::Interface) {
                    continue;
                }
                let target = scan.class_ident(symbol);
                if target.0 == 0 {
                    continue;
                }
                let mut name = Ident::new(Tag::Reference).u64(target.0).u64(args.len() as u64);
                for &arg in args {
                    name = name.ty(scan.keyword_type(Self::argument_keyword(arg)).unwrap());
                }
                if name.0 == 0 {
                    continue;
                }
                let bucket = result.0.entry(name.0).or_default();
                let written = WrittenType {
                    declarations: declaration_set(symbol),
                    keywords: args.iter().map(|&n| Self::argument_keyword(n)).collect(),
                };
                if !bucket.contains(&written) {
                    bucket.push(written);
                }
            }
        }
        if std::env::var_os("TSRS_WRITTEN_TRACE").is_some() {
            eprintln!(
                "WRITTEN_REFERENCES names={} merged={}",
                result.0.len(),
                result.0.values().flatten().filter(|w| w.declarations.len() > 1).count()
            );
        }
        Some(std::sync::Arc::new(result))
    }

    pub fn set_written_references(&mut self, names: std::sync::Arc<WrittenReferences>) {
        self.written_references = Some(names);
    }

    pub(crate) fn written_reference(&self, name: Ident, target: P<Type>, args: &[P<Type>]) -> bool {
        let Some(bucket) = self.written_references.as_ref().and_then(|m| m.0.get(&name.0)) else {
            return false;
        };
        let Some(symbol) = target.symbol() else {
            return false;
        };
        let declarations = declaration_set(symbol);
        bucket.iter().any(|w| {
            w.declarations == declarations
                && w.keywords.len() == args.len()
                && w.keywords.iter().zip(args).all(|(&k, &arg)| self.keyword_type(k) == Some(arg))
        })
    }
}
