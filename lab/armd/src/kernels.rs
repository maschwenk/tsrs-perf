//! K1-K4 for arm D-lite: arm C's kernels on rows. No `unsafe`: region frees are safe (a stale id reads a reused row).

use crate::mem::{Id, OptId, Region, Slice, current};
use crate::slice::*;
use common::{Kind, Rng, Sizes, node_flags, symbol_flags, type_flags};
use rustc_hash::FxHashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

fn build_expr(rng: &mut Rng, depth: u32, names: u32, pos: &mut u32) -> N {
    let n = if depth == 0 || rng.below(4) == 0 {
        if rng.below(5) == 0 { new_token(Kind::TOKENS[rng.below(3) as usize]) } else { new_identifier(rng.below(names)) }
    } else if rng.below(3) == 0 {
        let callee = build_expr(rng, depth - 1, names, pos);
        let argc = rng.below(4);
        let mut args = Vec::with_capacity(argc as usize);
        for _ in 0..argc {
            args.push(build_expr(rng, depth - 1, names, pos));
        }
        let list = new_node_list(&args);
        let rare = (rng.below(50) == 0).then(|| {
            (Some(new_token(Kind::QuestionDotToken)), Some(new_node_list(&[new_identifier(rng.below(names))])))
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

fn bind(root: N) -> Id<SymbolTable> {
    let mut symbols: FxHashMap<u32, Id<Symbol>> = FxHashMap::default();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        for_each_child(n, |c| {
            c.set_parent(Some(n));
            stack.push(c);
        });
        n.set_flags(n.flags() | node_flags::BOUND);
        if let Some(id) = n.payload::<Identifier>() {
            let name = id.name.load(Relaxed);
            let s = *symbols.entry(name).or_insert_with(|| {
                current().alloc(|s: &Symbol| {
                    s.flags.store(symbol_flags::VARIABLE, Relaxed);
                    s.check_flags_and_kind.store(0, Relaxed);
                    s.id.store(0, Relaxed);
                    s.name.store(name, Relaxed);
                    s.declaration.set(Some(n));
                })
            });
            s.flags.fetch_or(symbol_flags::REFERENCED, Relaxed);
            id.symbol.set(Some(s));
            n.set_flags(n.flags() | node_flags::HAS_SYMBOL);
        }
    }
    SymbolTable::freeze(symbols.into_iter().collect())
}

pub fn build_file(seed: u64, sizes: Sizes) -> Id<FileData> {
    let mut rng = Rng::new(seed);
    let mut pos = 0;
    let mut stmts = Vec::with_capacity(sizes.statements as usize);
    for _ in 0..sizes.statements {
        stmts.push(build_expr(&mut rng, sizes.depth, sizes.names, &mut pos));
    }
    let root = new_block(new_node_list(&stmts));
    let table = bind(root);
    current().alloc(|f: &FileData| {
        f.root.set(root);
        f.table.set(table);
    })
}

pub fn k1_build(sizes: Sizes) -> Vec<Id<FileData>> {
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

pub fn checksum_files(files: &[Id<FileData>]) -> u64 {
    files
        .iter()
        .map(|f| u64::from(f.root.get().flags()) + f.table.get().lookup(0).map_or(0, |s| u64::from(s.name.load(Relaxed))))
        .sum()
}

#[inline(never)]
pub fn read_file(f: Id<FileData>) -> u64 {
    let mut sum = 0u64;
    let table = f.table.get();
    let mut stack = vec![f.root.get()];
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
                if let Some(id) = n.payload::<Identifier>() {
                    if let Some(s) = id.symbol.get() {
                        sum = sum.wrapping_add(u64::from(s.flags.load(Relaxed) & 0xff));
                    }
                    if let Some(s) = table.lookup(id.name.load(Relaxed)) {
                        sum = sum.wrapping_add(u64::from(s.name.load(Relaxed)));
                    }
                }
            }
            Kind::BinaryExpression => {
                if let Some(b) = n.payload::<BinaryExpression>() {
                    sum = sum.wrapping_add(b.operator_token.get().kind() as u64);
                }
            }
            Kind::CallExpression => {
                if let Some(c) = n.payload::<CallExpression>() {
                    sum = sum.wrapping_add(c.arguments.get().nodes().len() as u64);
                    if let Some(r) = n.rare_tail::<CallExpression>() {
                        sum = sum.wrapping_add(u64::from(r.question_dot_token.get().is_some()));
                    }
                }
            }
            Kind::Block => sum = sum.wrapping_add(1),
            _ => sum = sum.wrapping_add(u64::from(n.end() & 1)),
        }
        for_each_child(n, |c| stack.push(c));
    }
    sum
}

pub fn k2_read(files: &[Id<FileData>], sizes: Sizes) -> u64 {
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..sizes.threads)
            .map(|t| {
                s.spawn(move || {
                    let mut sum = 0u64;
                    for pass in 0..sizes.read_passes {
                        for i in 0..files.len() {
                            sum = sum.wrapping_add(read_file(files[(i + (t + pass) as usize) % files.len()]));
                        }
                    }
                    sum
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).fold(0, u64::wrapping_add)
    })
}

pub struct Checker {
    next_id: std::cell::Cell<u32>,
    type_params: Vec<T>,
    sources: (u32, u32),
    primitives: Vec<T>,
    unions: Vec<T>,
    mappers: Pool<TypeMapper>,
    infos: Pool<InferenceInfo>,
    contexts: Pool<InferenceContext>,
    lists: ListPool,
    links: LinkStore<Type, TypeLinks>,
    scratch: Vec<T>,
}

impl Checker {
    pub fn new(sizes: Sizes, rng: &mut Rng) -> Checker {
        let mut id = 0;
        let mut mk = |flags, tag| {
            id += 1;
            new_type(flags, id, tag)
        };
        let type_params: Vec<_> = (0..sizes.type_params).map(|_| mk(type_flags::TYPE_PARAMETER, TAG_TYPE_PARAMETER)).collect();
        let primitives: Vec<_> = (0..16).map(|_| mk(type_flags::PRIMITIVE, TAG_INTRINSIC)).collect();
        let sources = Slice::new(current(), &type_params, |c: &crate::mem::IdCell<Type>, v| c.set(v)).raw();
        let mut c = Checker {
            next_id: std::cell::Cell::new(id + 1),
            sources,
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
                    if j % 2 == 0 { c.type_params[rng.below(sizes.type_params) as usize] } else { c.primitives[rng.below(16) as usize] }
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

    fn new_mapper(&self, targets: &Slice<OptId<Type>>) -> Id<TypeMapper> {
        let m = self.mappers.pop().unwrap_or_else(|| {
            current().alloc(|m: &TypeMapper| m.sources.set(&Slice::from_raw(self.sources.0, self.sources.1)))
        });
        m.targets.set(targets);
        m
    }

    fn recycle_mapper_with_targets(&self, m: Id<TypeMapper>) {
        self.lists.give(&m.targets);
        self.mappers.give(m);
    }

    #[inline]
    fn map(&self, m: Id<TypeMapper>, t: T) -> T {
        if t.flags.load(Relaxed) & type_flags::TYPE_PARAMETER != 0 {
            let src = m.sources.get();
            let tgt = m.targets.get();
            for (i, s) in src.iter().enumerate() {
                if s.get() == t {
                    return tgt.get(i).and_then(OptId::get).unwrap_or(t);
                }
            }
        }
        t
    }

    fn new_context(&self, m: Id<TypeMapper>, n: usize) -> Id<InferenceContext> {
        let ctx = self.contexts.pop().unwrap_or_else(|| {
            current().alloc(|c: &InferenceContext| {
                for s in &c.inferences {
                    s.set(None);
                }
            })
        });
        ctx.mapper.set(Some(m));
        for (slot, &tp) in ctx.inferences.iter().zip(&self.type_params[..n]) {
            let info = self.infos.pop().unwrap_or_else(|| current().alloc(|_: &InferenceInfo| {}));
            info.type_parameter.set(Some(tp));
            info.is_fixed.store(0, Relaxed);
            info.candidates.set(&Slice::from_raw(0, 0));
            slot.set(Some(info));
        }
        ctx
    }

    fn recycle_context(&self, ctx: Id<InferenceContext>) {
        for slot in &ctx.inferences {
            if let Some(info) = slot.get() {
                slot.set(None);
                if info.candidates.len() != 0 {
                    self.lists.give(&info.candidates);
                }
                self.infos.give(info);
            }
        }
        if let Some(m) = ctx.mapper.get() {
            ctx.mapper.set(None);
            self.recycle_mapper_with_targets(m);
        }
        self.contexts.give(ctx);
    }

    pub fn instantiate_once(&mut self, rng: &mut Rng) -> u64 {
        let u = self.unions[rng.below(self.unions.len() as u32) as usize];
        let targets: Vec<T> = (0..self.type_params.len()).map(|_| self.primitives[rng.below(16) as usize]).collect();
        let list = self.lists.take(&targets);
        let m = self.new_mapper(&list);
        let ctx = self.new_context(m, MAX_INFERENCES.min(self.type_params.len()));
        for slot in &ctx.inferences {
            if let Some(info) = slot.get() {
                info.candidates.set(&self.lists.take(&targets[..1]));
            }
        }
        let members = u.as_union().unwrap().types.get();
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        for t in members {
            scratch.push(self.map(m, t.get()));
        }
        let origin = (rng.below(8) == 0).then_some(u);
        let r = new_union(self.id(), &scratch, origin);
        self.scratch = scratch;
        let links = self.links.get(u, |l: &TypeLinks| {
            l.resolved.set(None);
            l.count.store(0, Relaxed);
        });
        links.resolved.set(Some(r));
        links.count.store(links.count.load(Relaxed) + 1, Relaxed);
        self.recycle_context(ctx);
        u64::from(r.id.load(Relaxed)) ^ u64::from(links.count.load(Relaxed))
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

pub struct FileVersion {
    _region: Region,
    pub data: Id<FileData>,
}

fn build_version(seed: u64, sizes: Sizes) -> FileVersion {
    let region = Region::new();
    let data = region.enter(|| build_file(seed, sizes));
    FileVersion { _region: region, data }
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
        let checker_region = Region::new();
        sum = sum.wrapping_add(checker_region.enter(|| {
            let mut s = 0u64;
            let mut crng = Rng::new(u64::from(cycle));
            let mut checker = Checker::new(Sizes { type_params: 6, ..sizes }, &mut crng);
            for f in &program {
                s = s.wrapping_add(read_file(f.data));
                s = s.wrapping_add(checker.instantiate_once(&mut crng));
                let scratch = Region::new();
                s = s.wrapping_add(scratch.enter(|| {
                    let mut ck = Checker::new(Sizes { type_params: 4, ..sizes }, &mut crng);
                    (0..4).fold(0u64, |a, _| a.wrapping_add(ck.instantiate_once(&mut crng)))
                }));
            }
            s
        }));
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
        "K0" => checksum_files(&k1_build(Sizes { threads: 8.min(sizes.files), ..sizes })),
        _ => panic!("kernel"),
    }
}
