//! K1-K4 for arm 0 (derived from arm C's by lab/tools/derive-arm0.mjs). The same shapes, sizes and order of operations as every other arm (lab/README.md).

use tsrs_core::arena::Region;
use tsrs_core::{OwnedCell, P, ThinSlice};
use crate::slice::*;
use common::{Kind, Rng, Sizes, node_flags, symbol_flags, type_flags};
use rustc_hash::FxHashMap;
use std::cell::Cell;
use std::sync::Arc;

// ---- K1: build ---------------------------------------------------------------------------------------------------

fn build_expr(rng: &mut Rng, depth: u32, names: u32, pos: &mut u32) -> P<Node> {
    let n = if depth == 0 || rng.below(4) == 0 {
        if rng.below(5) == 0 {
            new_token(Kind::TOKENS[rng.below(3) as usize])
        } else {
            new_identifier(rng.below(names))
        }
    } else if rng.below(3) == 0 {
        let callee = build_expr(rng, depth - 1, names, pos);
        let argc = rng.below(4);
        let mut args = Vec::with_capacity(argc as usize);
        for _ in 0..argc {
            args.push(build_expr(rng, depth - 1, names, pos));
        }
        let list = new_node_list(&args);
        let rare = (rng.below(50) == 0).then(|| CallExpressionRare {
            question_dot_token: Some(new_token(Kind::QuestionDotToken)),
            type_arguments: Some(new_node_list(&[new_identifier(rng.below(names))])),
        });
        new_call(callee, list, rare)
    } else {
        let l = build_expr(rng, depth - 1, names, pos);
        let op = new_token(Kind::TOKENS[rng.below(3) as usize]);
        let r = build_expr(rng, depth - 1, names, pos);
        new_binary(l, op, r)
    };
    *pos += 3;
    n.set_loc(*pos - 3, *pos);
    n
}

/// Parent fix-up (tsrs `SetParentInChildren`), then binder-style writes: flags, symbols, the frozen table.
fn bind(root: P<Node>) -> P<SymbolTable> {
    let mut symbols: FxHashMap<u32, P<Symbol>> = FxHashMap::default();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        for_each_child(n, |c| {
            c.set_parent(Some(n));
            stack.push(c);
        });
        n.set_flags(n.flags() | node_flags::BOUND);
        if let Some(id) = n.payload::<Identifier>() {
            let s = *symbols.entry(id.name).or_insert_with(|| {
                let s = P::new(Symbol {
                    flags: OwnedCell::new(0),
                    check_flags_and_kind: OwnedCell::new(0),
                    id: 0.into(),
                    name: id.name,
                    declaration: OwnedCell::new(None),
                });
                s.flags.set(symbol_flags::VARIABLE);
                s.declaration.set(Some(n));
                s
            });
            s.flags.set(s.flags.get() | symbol_flags::REFERENCED);
            id.symbol.set(Some(s));
            n.set_flags(n.flags() | node_flags::HAS_SYMBOL);
        }
    }
    SymbolTable::freeze(symbols.into_iter().collect())
}

pub fn build_file(seed: u64, sizes: Sizes) -> P<FileData> {
    let mut rng = Rng::new(seed);
    let mut pos = 0;
    let mut stmts = Vec::with_capacity(sizes.statements as usize);
    for _ in 0..sizes.statements {
        stmts.push(build_expr(&mut rng, sizes.depth, sizes.names, &mut pos));
    }
    let root = new_block(new_node_list(&stmts));
    let table = bind(root);
    P::new(FileData { root, table })
}

/// Builds `files` files on `threads` threads (each in its own thread arena: never freed, so `'static` is true).
pub fn k1_build(sizes: Sizes) -> Vec<P<FileData>> {
    let per = sizes.files.div_ceil(sizes.threads);
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..sizes.threads)
            .map(|t| {
                s.spawn(move || {
                    (t * per..((t + 1) * per).min(sizes.files)).map(|f| build_file(u64::from(f), sizes)).collect::<Vec<_>>()
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    })
}

pub fn checksum_files(files: &[P<FileData>]) -> u64 {
    files.iter().map(|f| u64::from(f.root.flags()) + f.table.lookup(0).map_or(0, |s| u64::from(s.name))).sum()
}

// ---- K2: read ----------------------------------------------------------------------------------------------------

#[inline(never)]
pub fn read_file(f: P<FileData>) -> u64 {
    let mut sum = 0u64;
    let mut stack = vec![f.root];
    while let Some(n) = stack.pop() {
        // Parent climb.
        let mut depth = 0u64;
        let mut p = n.parent();
        while let Some(q) = p {
            depth += 1;
            p = q.parent();
        }
        sum = sum.wrapping_add(depth);
        match n.kind() {
            Kind::Identifier => {
                let id = n.payload::<Identifier>().unwrap();
                if let Some(s) = id.symbol.get() {
                    sum = sum.wrapping_add(u64::from(s.flags.get() & 0xff));
                }
                if let Some(s) = f.table.lookup(id.name) {
                    sum = sum.wrapping_add(u64::from(s.name));
                }
            }
            Kind::BinaryExpression => {
                let b = n.payload::<BinaryExpression>().unwrap();
                sum = sum.wrapping_add(b.operator_token.kind() as u64);
            }
            Kind::CallExpression => {
                let c = n.payload::<CallExpression>().unwrap();
                sum = sum.wrapping_add(c.arguments.nodes().len() as u64);
                if let Some(r) = n.rare_tail::<CallExpression>() {
                    sum = sum.wrapping_add(u64::from(r.question_dot_token.is_some()));
                }
            }
            Kind::Block => sum = sum.wrapping_add(1),
            _ => sum = sum.wrapping_add(u64::from(n.end() & 1)),
        }
        for_each_child(n, |c| stack.push(c));
    }
    sum
}

pub fn k2_read(files: &[P<FileData>], sizes: Sizes) -> u64 {
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..sizes.threads)
            .map(|t| {
                s.spawn(move || {
                    let mut sum = 0u64;
                    for pass in 0..sizes.read_passes {
                        for i in 0..files.len() {
                            let f = files[(i + (t + pass) as usize) % files.len()];
                            sum = sum.wrapping_add(read_file(f));
                        }
                    }
                    sum
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).fold(0, u64::wrapping_add)
    })
}

// ---- K3: instantiate ---------------------------------------------------------------------------------------------

pub struct Checker {
    next_id: Cell<u32>,
    type_params: Vec<P<Type>>,
    sources: ThinSlice<P<Type>>,
    primitives: Vec<P<Type>>,
    unions: Vec<P<Type>>,
    links: LinkStore<Type, TypeLinks>,
    scratch: Vec<P<Type>>,
}

impl Checker {
    pub fn new(sizes: Sizes, rng: &mut Rng) -> Checker {
        let mut id = 0;
        let mut mk = |flags, tag| {
            id += 1;
            new_type(flags, id, tag)
        };
        let type_params: Vec<_> =
            (0..sizes.type_params).map(|_| mk(type_flags::TYPE_PARAMETER, TypeTag::TypeParameter)).collect();
        let primitives: Vec<_> = (0..16).map(|_| mk(type_flags::PRIMITIVE, TypeTag::Intrinsic)).collect();
        let mut c = Checker {
            next_id: Cell::new(id + 1),
            sources: ThinSlice::new(tsrs_core::alloc_slice(&type_params)),
            type_params,
            primitives,
            unions: Vec::new(),
            links: LinkStore::default(),
            scratch: Vec::new(),
        };
        for _ in 0..32 {
            let k = 2 + rng.below(6);
            let members: Vec<_> = (0..k)
                .map(|j| {
                    if j % 2 == 0 {
                        c.type_params[rng.below(sizes.type_params) as usize]
                    } else {
                        c.primitives[rng.below(16) as usize]
                    }
                })
                .collect();
            let u = new_union(c.id(), &members, None);
            c.unions.push(u);
        }
        c
    }

    fn id(&self) -> u32 {
        let i = self.next_id.get();
        self.next_id.set(i + 1);
        i
    }

    fn new_mapper(&self, targets: &'static [P<Type>]) -> P<TypeMapper> {
        P::new_recycled(TypeMapper { sources: self.sources, targets: Cell::new(targets) })
    }

    /// As in the checker after notes/fix-arena-recycle-uaf.md: the list arrives as a raw slice.
    fn recycle_mapper_with_targets(&self, m: P<TypeMapper>, targets: *const [P<Type>]) {
        // SAFETY: the list and the mapper are dead (nothing kept them); the list is not a reference parameter.
        unsafe {
            tsrs_core::free_slice_ptr(targets);
            tsrs_core::free!(m);
        }
    }

    #[inline]
    fn map(&self, m: P<TypeMapper>, t: P<Type>) -> P<Type> {
        if t.flags.get() & type_flags::TYPE_PARAMETER != 0 {
            let src = m.sources.get();
            let tgt = m.targets.get();
            for (i, &s) in src.iter().enumerate() {
                if s == t {
                    return tgt[i];
                }
            }
        }
        t
    }

    fn new_context(&self, m: P<TypeMapper>, n: usize) -> P<InferenceContext> {
        let ctx = P::new_recycled(InferenceContext { inferences: Default::default(), mapper: Cell::new(Some(m)) });
        for (slot, &tp) in ctx.inferences.iter().zip(&self.type_params[..n]) {
            let info = P::new_recycled(InferenceInfo {
                type_parameter: Cell::new(Some(tp)),
                candidates: Cell::new(&[]),
                is_fixed: Cell::new(false),
            });
            slot.set(Some(info));
        }
        ctx
    }

    fn recycle_context(&self, ctx: P<InferenceContext>) {
        for info in ctx.inferences.iter().filter_map(Cell::take) {
            let c: *const [P<Type>] = info.candidates.get();
            // SAFETY: the info and its candidate list are dead.
            unsafe {
                tsrs_core::free_slice_ptr(c);
                tsrs_core::free!(info);
            }
        }
        if let Some(m) = ctx.mapper.take() {
            let t: *const [P<Type>] = m.targets.get();
            self.recycle_mapper_with_targets(m, t);
        }
        // SAFETY: the context is dead.
        unsafe { tsrs_core::free!(ctx) };
    }

    pub fn instantiate_once(&mut self, rng: &mut Rng) -> u64 {
        let u = self.unions[rng.below(self.unions.len() as u32) as usize];
        let targets: Vec<P<Type>> =
            (0..self.type_params.len()).map(|_| self.primitives[rng.below(16) as usize]).collect();
        let list = tsrs_core::alloc_slice_recycled(&targets);
        let m = self.new_mapper(list);
        let ctx = self.new_context(m, MAX_INFERENCES.min(self.type_params.len()));
        for info in ctx.inferences.iter().filter_map(Cell::get) {
            let cand = tsrs_core::alloc_slice_recycled(&targets[..1]);
            info.candidates.set(cand);
        }
        let members = u.as_union().unwrap().types.get();
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        for &t in members {
            scratch.push(self.map(m, t));
        }
        let origin = (rng.below(8) == 0).then_some(u);
        let r = new_union(self.id(), &scratch, origin);
        self.scratch = scratch;
        let links = self.links.get(u);
        links.resolved.set(Some(r));
        links.count.set(links.count.get() + 1);
        self.recycle_context(ctx);
        u64::from(r.id) ^ u64::from(links.count.get())
    }
}

pub fn k3_instantiate(sizes: Sizes) -> u64 {
    let mut rng = Rng::new(3);
    let mut c = Checker::new(sizes, &mut rng);
    let mut sum = 0u64;
    for _ in 0..sizes.instantiations {
        sum = sum.wrapping_add(c.instantiate_once(&mut rng));
    }
    sum
}

// ---- K4: lifecycle -----------------------------------------------------------------------------------------------

/// A file version in its own region (today: `Region` frees itself when its last clone drops; safe to drop).
pub struct FileVersion {
    _region: Region,
    pub data: P<FileData>,
}

impl FileVersion {
    fn build(seed: u64, sizes: Sizes) -> FileVersion {
        let region = Region::new_scratch(64 << 10);
        let data = {
            let _s = region.enter();
            build_file(seed, sizes)
        };
        FileVersion { _region: region, data }
    }
}

pub fn k4_lifecycle(sizes: Sizes) -> u64 {
    let file_sizes = Sizes { statements: sizes.statements / 8, ..sizes };
    let mut rng = Rng::new(4);
    let mut slots: Vec<Arc<FileVersion>> =
        (0..sizes.program_files).map(|i| Arc::new(FileVersion::build(u64::from(i), file_sizes))).collect();
    let mut sum = 0u64;
    for cycle in 0..sizes.cycles {
        let mut old = Vec::new();
        for _ in 0..sizes.changed_files {
            let i = rng.below(sizes.program_files) as usize;
            let v = Arc::new(FileVersion::build(u64::from(cycle) << 16 | i as u64, file_sizes));
            old.push(std::mem::replace(&mut slots[i], v));
        }
        let program: Vec<Arc<FileVersion>> = slots.clone();
        let checker_region = Region::new_scratch(64 << 10);
        sum = sum.wrapping_add({
            let _s = checker_region.enter();
            let mut s = 0u64;
            let mut crng = Rng::new(u64::from(cycle));
            let mut checker = Checker::new(Sizes { type_params: 6, ..sizes }, &mut crng);
            for f in &program {
                s = s.wrapping_add(read_file(f.data));
                s = s.wrapping_add(checker.instantiate_once(&mut crng));
                let scratch = Region::new_scratch(64 << 10);
                s = s.wrapping_add({
                    let _sc = scratch.enter_scratch();
                    let mut ck = Checker::new(Sizes { type_params: 4, ..sizes }, &mut crng);
                    (0..4).fold(0u64, |a, _| a.wrapping_add(ck.instantiate_once(&mut crng)))
                });
                drop(scratch);
            }
            s
        });
        drop(checker_region);
        drop(program);
        drop(old);
    }
    drop(slots);
    sum
}

pub fn run(kernel: &str, sizes: Sizes) -> u64 {
    match kernel {
        "K1" => checksum_files(&k1_build(sizes)),
        "K2" => {
            let files = k1_build(Sizes { threads: 8.min(sizes.files), ..sizes });
            k2_read(&files, sizes)
        }
        "K3" => k3_instantiate(sizes),
        "K4" => k4_lifecycle(sizes),
        "K0" => {
            let files = k1_build(Sizes { threads: 8.min(sizes.files), ..sizes });
            checksum_files(&files)
        }
        _ => panic!("kernel"),
    }
}
