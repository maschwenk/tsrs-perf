//! K1-K4 for arm A: arm C's kernels with the allocation context passed explicitly and the brands spelled out. No
//! `unsafe` in this file: the lifecycle (K4) frees file versions and scratch through owners and scopes.

use crate::mem::{AtomicP, Build, Cx, FileRegion, PSlice, Ptr, Region};
use crate::slice::*;
use common::{Kind, Rng, Sizes, node_flags, symbol_flags, type_flags};
use rustc_hash::FxHashMap;
use std::cell::Cell;
use std::sync::Arc;

// ---- K1: build ---------------------------------------------------------------------------------------------------

fn build_expr<'a>(cx: Cx<'a>, b: Build<'a>, rng: &mut Rng, depth: u32, names: u32, pos: &mut u32) -> N<'a> {
    let n = if depth == 0 || rng.below(4) == 0 {
        if rng.below(5) == 0 {
            new_token(cx, Kind::TOKENS[rng.below(3) as usize])
        } else {
            new_identifier(cx, rng.below(names))
        }
    } else if rng.below(3) == 0 {
        let callee = build_expr(cx, b, rng, depth - 1, names, pos);
        let argc = rng.below(4);
        let mut args = Vec::with_capacity(argc as usize);
        for _ in 0..argc {
            args.push(build_expr(cx, b, rng, depth - 1, names, pos));
        }
        let list = new_node_list(cx, &args);
        let rare = (rng.below(50) == 0).then(|| CallExpressionRare {
            question_dot_token: Some(new_token(cx, Kind::QuestionDotToken)),
            type_arguments: Some(new_node_list(cx, &[new_identifier(cx, rng.below(names))])),
        });
        new_call(cx, callee, list, rare)
    } else {
        let l = build_expr(cx, b, rng, depth - 1, names, pos);
        let op = new_token(cx, Kind::TOKENS[rng.below(3) as usize]);
        let r = build_expr(cx, b, rng, depth - 1, names, pos);
        new_binary(cx, l, op, r)
    };
    *pos += 3;
    n.set_loc(b, *pos - 3, *pos);
    n
}

fn bind<'a>(cx: Cx<'a>, b: Build<'a>, root: N<'a>) -> Ptr<'a, SymbolTable<'a>> {
    let mut symbols: FxHashMap<u32, Ptr<'a, Symbol<'a>>> = FxHashMap::default();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        for_each_child(n, |c| {
            c.set_parent(b, Some(n));
            stack.push(c);
        });
        n.set_flags(b, n.flags() | node_flags::BOUND);
        if let Some(id) = n.payload::<Identifier>() {
            let s = *symbols.entry(id.name).or_insert_with(|| {
                let s = cx.alloc(Symbol {
                    flags: crate::mem::AtomicField::new(0),
                    check_flags_and_kind: crate::mem::AtomicField::new(0),
                    id: crate::mem::AtomicField::new(0),
                    name: id.name,
                    declaration: AtomicP::new(None),
                });
                s.flags.set(b, symbol_flags::VARIABLE);
                s.declaration.set(b, Some(n));
                s
            });
            s.flags.or(b, symbol_flags::REFERENCED);
            id.symbol.set(b, Some(s));
            n.set_flags(b, n.flags() | node_flags::HAS_SYMBOL);
        }
    }
    SymbolTable::freeze(cx, symbols.into_iter().collect())
}

pub fn build_file<'a>(cx: Cx<'a>, b: Build<'a>, seed: u64, sizes: Sizes) -> Ptr<'a, FileData<'a>> {
    let mut rng = Rng::new(seed);
    let mut pos = 0;
    let mut stmts = Vec::with_capacity(sizes.statements as usize);
    for _ in 0..sizes.statements {
        stmts.push(build_expr(cx, b, &mut rng, sizes.depth, sizes.names, &mut pos));
    }
    let root = new_block(cx, new_node_list(cx, &stmts));
    let table = bind(cx, b, root);
    cx.alloc(FileData { root, table })
}

/// Batch: each thread builds in its own immortal arena (`Cx<'static>`), as arm C.
pub fn k1_build(sizes: Sizes) -> Vec<Ptr<'static, FileData<'static>>> {
    let per = sizes.files.div_ceil(sizes.threads);
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..sizes.threads)
            .map(|t| {
                s.spawn(move || {
                    let (cx, b) = (Cx::leaked(), Build::leaked());
                    (t * per..((t + 1) * per).min(sizes.files))
                        .map(|f| build_file(cx, b, u64::from(f), sizes))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    })
}

pub fn checksum_files(files: &[Ptr<'_, FileData<'_>>]) -> u64 {
    files.iter().map(|f| u64::from(f.root.flags()) + f.table.lookup(0).map_or(0, |s| u64::from(s.name))).sum()
}

// ---- K2: read ----------------------------------------------------------------------------------------------------

#[inline(never)]
pub fn read_file(f: Ptr<'_, FileData<'_>>) -> u64 {
    let mut sum = 0u64;
    let mut stack = vec![f.root];
    while let Some(n) = stack.pop() {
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

pub fn k2_read(files: &[Ptr<'static, FileData<'static>>], sizes: Sizes) -> u64 {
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

pub struct Checker<'a> {
    cx: Cx<'a>,
    next_id: Cell<u32>,
    type_params: Vec<T<'a>>,
    sources: PSlice<'a, T<'a>>,
    primitives: Vec<T<'a>>,
    unions: Vec<T<'a>>,
    mappers: Pool<'a, TypeMapper<'a>>,
    infos: Pool<'a, InferenceInfo<'a>>,
    contexts: Pool<'a, InferenceContext<'a>>,
    lists: ListPool<'a>,
    links: LinkStore<'a, Type<'a>, TypeLinks<'a>>,
    scratch: Vec<T<'a>>,
}

impl<'a> Checker<'a> {
    pub fn new(cx: Cx<'a>, sizes: Sizes, rng: &mut Rng) -> Checker<'a> {
        let mut id = 0;
        let mut mk = |flags, tag| {
            id += 1;
            new_type(cx, flags, id, tag)
        };
        let type_params: Vec<_> =
            (0..sizes.type_params).map(|_| mk(type_flags::TYPE_PARAMETER, TypeTag::TypeParameter)).collect();
        let primitives: Vec<_> = (0..16).map(|_| mk(type_flags::PRIMITIVE, TypeTag::Intrinsic)).collect();
        let mut c = Checker {
            cx,
            next_id: Cell::new(id + 1),
            sources: cx.slice(&type_params),
            type_params,
            primitives,
            unions: Vec::new(),
            mappers: Pool::default(),
            infos: Pool::default(),
            contexts: Pool::default(),
            lists: ListPool::default(),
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
            let u = new_union(cx, c.id(), &members, None);
            c.unions.push(u);
        }
        c
    }

    fn id(&self) -> u32 {
        let i = self.next_id.get();
        self.next_id.set(i + 1);
        i
    }

    fn new_mapper(&self, targets: TypeList<'a>) -> Ptr<'a, TypeMapper<'a>> {
        if let Some(m) = self.mappers.pop() {
            m.targets.set(Some(targets));
            return m;
        }
        self.cx.alloc(TypeMapper { sources: self.sources, targets: Cell::new(Some(targets)) })
    }

    fn recycle_mapper_with_targets(&self, m: Ptr<'a, TypeMapper<'a>>) {
        if let Some(t) = m.targets.take() {
            self.lists.give(t);
        }
        self.mappers.give(m);
    }

    #[inline]
    fn map(&self, m: Ptr<'a, TypeMapper<'a>>, t: T<'a>) -> T<'a> {
        if t.flags.get() & type_flags::TYPE_PARAMETER != 0 {
            let src = m.sources.get();
            let tgt = m.targets.get().unwrap().get();
            for (i, &s) in src.iter().enumerate() {
                if s == t {
                    return tgt[i].get().unwrap();
                }
            }
        }
        t
    }

    fn new_context(&self, m: Ptr<'a, TypeMapper<'a>>, n: usize) -> Ptr<'a, InferenceContext<'a>> {
        let ctx = self
            .contexts
            .pop()
            .unwrap_or_else(|| self.cx.alloc(InferenceContext { inferences: Default::default(), mapper: Cell::new(None) }));
        ctx.mapper.set(Some(m));
        for (slot, &tp) in ctx.inferences.iter().zip(&self.type_params[..n]) {
            let info = self.infos.pop().unwrap_or_else(|| {
                self.cx.alloc(InferenceInfo {
                    type_parameter: Cell::new(None),
                    candidates: Cell::new(None),
                    is_fixed: Cell::new(false),
                })
            });
            info.type_parameter.set(Some(tp));
            info.is_fixed.set(false);
            slot.set(Some(info));
        }
        ctx
    }

    fn recycle_context(&self, ctx: Ptr<'a, InferenceContext<'a>>) {
        for info in ctx.inferences.iter().filter_map(Cell::take) {
            if let Some(c) = info.candidates.take() {
                self.lists.give(c);
            }
            self.infos.give(info);
        }
        if let Some(m) = ctx.mapper.take() {
            self.recycle_mapper_with_targets(m);
        }
        self.contexts.give(ctx);
    }

    pub fn instantiate_once(&mut self, rng: &mut Rng) -> u64 {
        let u = self.unions[rng.below(self.unions.len() as u32) as usize];
        let targets: Vec<T<'a>> = (0..self.type_params.len()).map(|_| self.primitives[rng.below(16) as usize]).collect();
        let list = self.lists.take(self.cx, &targets);
        let m = self.new_mapper(list);
        let ctx = self.new_context(m, MAX_INFERENCES.min(self.type_params.len()));
        for info in ctx.inferences.iter().filter_map(Cell::get) {
            let cand = self.lists.take(self.cx, &targets[..1]);
            info.candidates.set(Some(cand));
        }
        let members = u.payload::<UnionType>().unwrap().types.get();
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        for &t in members {
            scratch.push(self.map(m, t));
        }
        let origin = (rng.below(8) == 0).then_some(u);
        let r = new_union(self.cx, self.id(), &scratch, origin);
        self.scratch = scratch;
        let links = self.links.get(self.cx, u);
        links.resolved.set(Some(r));
        links.count.set(links.count.get() + 1);
        self.recycle_context(ctx);
        u64::from(r.id) ^ u64::from(links.count.get())
    }
}

pub fn k3_instantiate(sizes: Sizes) -> u64 {
    let mut rng = Rng::new(3);
    let mut c = Checker::new(Cx::leaked(), sizes, &mut rng);
    let mut sum = 0u64;
    for _ in 0..sizes.instantiations {
        sum = sum.wrapping_add(c.instantiate_once(&mut rng));
    }
    sum
}

// ---- K4: lifecycle -----------------------------------------------------------------------------------------------

/// A file version: an owner whose `Drop` frees it. Every view borrows the owner, so no `unsafe` here.
pub type FileVersion = FileRegion<FileDataFamily>;

fn build_version(seed: u64, sizes: Sizes) -> FileVersion {
    FileRegion::build(|cx, b| build_file(cx, b, seed, sizes))
}

pub fn k4_lifecycle(sizes: Sizes) -> u64 {
    let file_sizes = Sizes { statements: sizes.statements / 8, ..sizes };
    let mut rng = Rng::new(4);
    let mut slots: Vec<Arc<FileVersion>> =
        (0..sizes.program_files).map(|i| Arc::new(build_version(u64::from(i), file_sizes))).collect();
    let mut sum = 0u64;
    for cycle in 0..sizes.cycles {
        let mut old = Vec::new();
        for _ in 0..sizes.changed_files {
            let i = rng.below(sizes.program_files) as usize;
            let v = Arc::new(build_version(u64::from(cycle) << 16 | i as u64, file_sizes));
            old.push(std::mem::replace(&mut slots[i], v));
        }
        let program: Vec<Arc<FileVersion>> = slots.clone();
        sum = sum.wrapping_add(Region::scope(|cx| {
            let mut s = 0u64;
            let mut crng = Rng::new(u64::from(cycle));
            let mut checker = Checker::new(cx, Sizes { type_params: 6, ..sizes }, &mut crng);
            for f in &program {
                s = s.wrapping_add(read_file(f.view()));
                s = s.wrapping_add(checker.instantiate_once(&mut crng));
                s = s.wrapping_add(Region::scope(|scx| {
                    let mut ck = Checker::new(scx, Sizes { type_params: 4, ..sizes }, &mut crng);
                    (0..4).fold(0u64, |a, _| a.wrapping_add(ck.instantiate_once(&mut crng)))
                }));
            }
            s
        }));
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
