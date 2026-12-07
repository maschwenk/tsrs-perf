//! Sharing-potential trace (`--features tsrs_checker/share-trace`, then `TSRS_SHARE_TRACE=<path>`; a measurement
//! build only, notes/design-shared-results.md).
//!
//! One line per computed type of a variable, parameter or property symbol (`getTypeOfVariableOrParameterOrProperty`
//! on a links miss) and per inferred return type of a declared signature: the checker (its address), the file it was
//! checking, the declaration (its address, shared by every checker), its name and file, start and end in
//! nanoseconds from the first record of the process, the nesting depth of these spans in the checker, the types the
//! span created, and whether the result is made only of declaration-anchored types (`anchored_size`): intrinsic and
//! literal types, references to declared interfaces and classes, unions and intersections of those, with any alias.
//! Those are the results another checker could rebuild from a description without running the computation.

#[cfg(feature = "share-trace")]
pub use imp::*;

#[cfg(feature = "share-trace")]
mod imp {
    use crate::*;
    use std::fmt::Write as _;
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    fn path() -> Option<&'static str> {
        static PATH: OnceLock<Option<String>> = OnceLock::new();
        PATH.get_or_init(|| std::env::var("TSRS_SHARE_TRACE").ok().filter(|v| !v.is_empty()))
            .as_deref()
    }

    fn epoch() -> Instant {
        static EPOCH: OnceLock<Instant> = OnceLock::new();
        *EPOCH.get_or_init(Instant::now)
    }

    static OUT: Mutex<String> = Mutex::new(String::new());

    thread_local! {
        static DEPTH: Cell<u32> = const { Cell::new(0) };
    }

    #[derive(Clone, Copy)]
    pub struct Span {
        start: Option<Instant>,
        types: u32,
        depth: u32,
    }

    pub fn begin(c: &Checker) -> Span {
        if path().is_none() {
            return Span { start: None, types: 0, depth: 0 };
        }
        let _ = epoch();
        let depth = DEPTH.with(|d| {
            let v = d.get();
            d.set(v + 1);
            v
        });
        Span { start: Some(Instant::now()), types: c.type_count, depth }
    }

    /// Size of `t` as a description over declaration-anchored types, or None (module docs). Bounded by `budget`.
    fn anchored_size(c: &mut Checker, t: P<Type>, budget: &mut u32) -> Option<u32> {
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        let alias_size = match t.alias() {
            Some(alias) => {
                let mut n = 0;
                for &a in alias.type_arguments() {
                    n += anchored_size(c, a, budget)?;
                }
                n
            }
            None => 0,
        };
        let flags = t.flags();
        if flags.intersects(TypeFlags::Intrinsic | TypeFlags::Literal | TypeFlags::UniqueESSymbol)
            || flags.intersects(TypeFlags::EnumLiteral) && !flags.intersects(TypeFlags::Union)
        {
            return Some(1 + alias_size);
        }
        if flags.intersects(TypeFlags::UnionOrIntersection) {
            let mut n = 1 + alias_size;
            for &m in t.types() {
                n += anchored_size(c, m, budget)?;
            }
            return Some(n);
        }
        if flags.intersects(TypeFlags::Object) {
            let of = t.object_flags();
            if of.intersects(ObjectFlags::ClassOrInterface) {
                return Some(1 + alias_size);
            }
            if of.intersects(ObjectFlags::Reference)
                && let Some(target) = t.target()
                && target.object_flags().intersects(ObjectFlags::ClassOrInterface)
                && !target.object_flags().intersects(ObjectFlags::Tuple)
                && target.symbol().is_some()
            {
                let mut n = 1 + alias_size;
                for &a in c.get_type_arguments(t) {
                    n += anchored_size(c, a, budget)?;
                }
                return Some(n);
            }
        }
        None
    }

    pub fn end(
        c: &mut Checker,
        span: Span,
        declaration: P<Node>,
        name: &str,
        kind: char,
        result: P<Type>,
    ) {
        let Some(start) = span.start else {
            return;
        };
        let end = Instant::now();
        DEPTH.with(|d| d.set(span.depth));
        let created = c.type_count.wrapping_sub(span.types);
        let mut budget = 4096;
        let anchored = anchored_size(c, result, &mut budget).map_or(-1, |n| n as i64);
        let file = ast::get_source_file_of_node(declaration).map_or("?", |f| f.get().file_name());
        let checking = c.checking_file.map_or(0, P::addr);
        let line = {
            let mut s = String::with_capacity(160);
            let _ = writeln!(
                s,
                "{:x}\t{:x}\t{:x}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                std::ptr::from_ref(c) as usize,
                checking,
                declaration.addr(),
                kind,
                name,
                file,
                start.duration_since(epoch()).as_nanos(),
                end.duration_since(epoch()).as_nanos(),
                span.depth,
                created,
                anchored
            );
            s
        };
        OUT.lock().unwrap().push_str(&line);
    }

    /// Records which file a checker starts checking, so the trace can be cut by file (`checking_file` addresses).
    pub fn file_start(c: &Checker, file: P<SourceFile>) {
        if path().is_none() {
            return;
        }
        let _ = epoch();
        let now = Instant::now().duration_since(epoch()).as_nanos();
        let line = format!(
            "{:x}\t{:x}\tFILE\t{}\t{}\n",
            std::ptr::from_ref(c) as usize,
            file.addr(),
            file.file_name(),
            now
        );
        OUT.lock().unwrap().push_str(&line);
    }

    impl Checker {
        /// Writes the trace when `TSRS_SHARE_TRACE` is set (call at exit).
        pub fn share_trace_finish() {
            if let Some(p) = path() {
                let out = std::mem::take(&mut *OUT.lock().unwrap());
                std::fs::write(p, out).expect("TSRS_SHARE_TRACE");
            }
        }
    }
}

#[cfg(not(feature = "share-trace"))]
impl crate::Checker {
    /// Writes the trace (share-trace builds only; a no-op here).
    pub fn share_trace_finish() {}
}
