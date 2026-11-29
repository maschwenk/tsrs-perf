# safety-lab-bakeoff: root memory-model designs on a vertical slice

Campaign run-20261129, lane safety-lab (forum task `m_wa54v8be8`). A bake-off of the root designs of the memory model
(forum design post `m_hspxbzttp#m_bkknxkvv6`, sections 3 and 5) on a slice of real tsrs types, before anything is
ported. The lab is `lab/` on branch `hill-climb/safety-lab-1129`: its own Cargo workspace, outside the tsrs
workspace, never merged into the integration branch, so its copies of unsafe count for nobody.

## In plain words

Today every `P<T>` hands out a `&'static T`, which is true for the per-thread arenas (never freed) and false for
everything that is freed: file versions, programs, checker scratch, recycled blocks. Four designs for the root were
built on the same slice and run on the same four kernels:

- **arm 0**, today's core: `tsrs_core` itself as a path dependency (not a copy), with the slice's definitions copied
  from tsrs_ast and the checker.
- **C**, "honest leak": `&'static` stays; regions are freed only through `unsafe fn`.
- **A**, session lifetime, built as the hybrid the parent asked for at 07:05 UTC: `Ptr<'a, T>`; the immortal thread
  arenas are `Cx<'static>` (C, where it is true); everything reclaimable has a brand that the compiler checks.
- **D-lite**, total stores: every arena row is valid for every bit pattern, so any id is safe to dereference.
- B (plain ids plus a zero-sized capability) was dropped for time: it keeps A's core and costs a `Deref`-free
  rewrite of every field access (`s[id].field`), and the design post already found it dominated by A.

**Result.** A costs nothing (it is at or below arm 0 on every kernel), its core is 9 `unsafe` sites plus 3
`unsafe impl`s in the slice, it passes Miri under Tree Borrows with real provenance, and every misuse shape is a
compile error. C is as fast but its frees carry a whole-program contract. D-lite is killed by its decode cost
(+4.6% on the read kernel). **Recommendation: A's shape, which contains C for immortal storage.**

## The slice

Copied from the tree and kept at the tree's sizes: the 24-byte node header (kind, data tag, rare bit, parent,
flags, id, location), payloads `Identifier`, a token (header only), `BinaryExpression`, `CallExpression` with its
rare tail, `Block`; the 16-byte `NodeList`; `Symbol`, a frozen `SymbolTable` (sorted entries, linear up to 16, the
tree's last `FrozenCell` user in arm 0); the type header with `UnionType` and its rare tail (`origin`);
`TypeMapper` and `InferenceContext` with recycling in the shape of the past use-after-free
(notes/fix-arena-recycle-uaf.md: the mapper and its target list given back together); one `LinkStore`
(crates/tsrs_core/src/linkstore.rs, as is).

## Kernels

- K1 build: bottom-up node creation, parent fix-up, binder-style writes (flags, symbols, the frozen table), files on
  N threads (64 files of 400 statements, depth 6).
- K2 read: 8 threads over the shared trees (kind dispatch, parent climbs, payload access, table lookups), 16 passes.
  K0 is the build alone; K2 read is K2 - K0.
- K3 instantiate: 2M instantiations of a union through a mapper, with an inference context and recycling.
- K4 lifecycle: 1,000 build, check and free cycles of a 40-file program, 4 files rebuilt per cycle (90% shared),
  a checker region per cycle and a scratch region per file.

All arms compute the same checksum on every kernel (tools/measure.mjs refuses a pair that differs).

## Measurements

m8g.4xlarge (Graviton4), branch at `85e31818` plus the Miri switches; `perf stat -e instructions:u`, 5 alternating
pairs, single-threaded (`LAB_THREADS=1`); pair spread under 0.05% everywhere. Ratios are arm / arm 0.

| kernel | arm 0 instructions | C | A | D-lite |
| --- | --- | --- | --- | --- |
| K1 build | 242.9M | 0.959 | 0.930 | 0.982 |
| K2 read (K2 - K0) | 2293.8M | 0.998 | 0.998 | **1.053** |
| K2 at 8 threads (whole) | 18.61G | 0.998 | 0.998 | **1.052** |
| K3 instantiate | 3848.0M | 0.954 | 0.955 | 0.986 |
| K4 lifecycle | 14503M | 0.994 | 0.987 | **1.037** |

| peak RSS (MB) | arm 0 | C | A | D-lite |
| --- | --- | --- | --- | --- |
| K2 | 59.5 | 54.8 | 54.7 | 54.8 |
| K3 | 121.6 | 88.7 | 88.7 | 88.7 |
| K4 | 36.6 | 8.3 | 8.3 | 11.2 |

Read the K1, K3 and RSS columns with care: the lab arms have a simpler allocator than today's core (no drop
tracking, no size-class free lists, no region registry, no slab residency logic), and most of their gain there is
that, not the memory model. The memory-model test is K2 (reads, where every design change shows up on every node
access) and the accessor disassembly below. K4 RSS is chunk reuse against today's slab registry; no design claim.

### Accessors (aarch64 instructions, `#[inline(never)]` probes, tools/disasm.mjs)

| accessor | arm 0 | C | A |
| --- | --- | --- | --- |
| `P::get` (a type's field) | 5 | 5 | 5 |
| `node.kind()` | 4 | 4 | 4 |
| `node.data_tag()` | 4 | 5 | 5 |
| `node.parent()` | 4 | 5 | 5 |
| `node.set_parent()` | 7 | 5 | 5 |
| `node.flags()` | 5 | 5 | 5 |
| identifier payload | 10 | 9 | 9 |
| identifier symbol | 10 | 9 | 9 |
| rare tail | 12 | 13 | 13 |
| node list length / first | 7 / 13 | 5 / 10 | 5 / 10 |
| union member count | 13 | 9 | 9 |
| new token | 52 | 52 | 26 |

`P::get` and `kind()` are identical. The first layout (Rust's field order) put `kind` at offset 20: aarch64 then
forms `base + 20` with `mov`+`movk`, one instruction more than arm 0, whose header word sits at offset 0. A
`repr(C)` header with `kind` at offset 0 fixed it. `data_tag` (offset 2) and `parent` (offset 4) stay one
instruction longer *in isolation* for the same reason; arm 0 decodes both from the word at offset 0. Inside callers
the base is hoisted and the offset folds into the load (the payload probe, which tests the tag, is shorter, and K2
is lower). A's `new token` is half of C's: the context is the allocator, so there is no thread-local lookup.

## Misuse fixtures (tools/fixtures.mjs, 14 of 14 as expected)

| shape | A | C |
| --- | --- | --- |
| freeing through a reference parameter | error E0507 (an owner cannot move out of `&`) | error E0507 (`free(self)`) |
| a handle used after its region is freed | error E0597 (a view borrows the owner) | compiles inside `unsafe` (contract) |
| a reference kept past its owner (07:05 ruling) | as above | compiles inside `unsafe` (contract): `&'static` outlives the region |
| a cross-thread write to a shared object | error E0277 (`Build<'a>` is `!Send`) | compiles; relaxed atomic store, no UB, a logic error |
| the same on checker data (`Cell`) | — | error E0277 (auto traits, no decree) |
| a scratch value escaping | lifetime error (the scope's result cannot name its brand) | compiles inside `unsafe` (contract) |
| a handle forged from bits | error E0423 (private fields, no constructor) | error E0423 |
| nested misrouting (critique) | lifetime error E0521: the context is the target | n/a |
| a program checker keeping scratch objects in its pools | lifetime error E0521 | the lab's own first K4 had this bug and compiled |

C's region free is `unsafe fn`, and `Drop` leaks instead of freeing, so safe code alone cannot free storage under a
live `&'static`. That is the most C can do, and it is not enough for reclaimable storage: the contract is
whole-program (every handle anywhere), and the lab's own first K4 broke it in a way the compiler accepted. A
reports the same bug at compile time (`a7_scratch_pool.rs`).

## Miri

Tree Borrows, strict provenance, seeds 1-3, on a test base with real provenance (under `cfg(miri)` the reservation
is a leaked heap block and `base()` loads it; the shipped build keeps the constant). Leaks are ignored: the thread
arenas are immortal by design. Miri hides the host environment by default, so the size switches must be forwarded
(`-Zmiri-env-forward`); without that the first run was silently running full-size kernels.

| arm | K1 | K2 | K3 | K4 |
| --- | --- | --- | --- | --- |
| A | 3/3 seeds clean | 3/3 | 3/3 | 3/3 |
| C | 3/3 | 3/3 | 3/3 | 3/3 |
| D-lite | 3/3 | 3/3 | 3/3 | 3/3 |
| arm 0, shipped (compressed) | cannot run: "Miri does not support calls to mmap/mprotect with protections other than PROT_READ\|PROT_WRITE" | | | |
| arm 0, `plain-ptrs` | | | clean (permissive provenance) | |

Negative controls (C fixtures that break the contract on purpose under `unsafe`): **none detected**. A freed
region's chunk is reused inside the still-live reservation, so a use after the free reads valid memory of another
object. `c2_use_after_free` printed `2`: the stale handle read the type allocated next in the reused chunk. Miri
proves the algorithms (bump, projection, slices, hand-off, reuse) free of UB on these runs; it cannot see a use
after an arena free. Only the type system sees that class, which is the case for A.

## The smallest sound core reached (arm A, lab/arma/src/mem.rs)

Nine `unsafe` tokens in the core, three `unsafe impl`s in the slice. Each with what it relies on:

| site | obligation |
| --- | --- |
| `reserve`: `mmap` | OS boundary: a read-write anonymous mapping at a fixed, free address (`MAP_FIXED_NOREPLACE`), never unmapped |
| `Bump::alloc` | the bytes are fresh, 8-aligned and inside the mapping; the offset is not 0 (one block: the write and the `NonZeroU32`; split it to be strict) |
| `Bump::alloc_slice` | as `alloc`; the source slice cannot overlap fresh bytes |
| `unsafe trait Rebrand` | `Of<'a>` is covariant in `'a` and stores a value of brand `'a` only through `Build<'a>` |
| `Ptr::get` | a handle of brand `'a` names a live, initialized `T` for `'a` (module invariants I1-I3) |
| `unsafe trait Family` | header tags are set once by the constructors and match the allocation; tags distinct per family |
| `Ptr::payload` | the tag check plus `Family` |
| `Ptr::rare_tail` | the tag and rare-bit check plus `Family` |
| `PSlice::get` | made only by `Cx::slice`/`cells` for that many initialized values, live as `Ptr::get` |
| slice: `unsafe impl Family for Node`, `for Type` | the constructors are the only writers of `tag`/`rare` |
| slice: `unsafe impl Rebrand for FileDataFamily` | `FileData` and what it reaches are covariant and written only with `Build<'a>` |

Module invariants (safe code inside `mem` relies on them; no `unsafe` token marks them, and a reviewer should read
them as obligations too): I1 a `Ptr` is made only from a fresh allocation of its brand's allocator, or by `view`
and `head` from one; I2 an allocator's chunks are reused only after it is dropped, and it is dropped only when its
brand has ended; I3 one thread bumps an allocator at a time (`Cx` is `!Send`; a file region's allocator is
unreachable after its build).

What the real tree adds that the lab does not have, so the real core will be larger than 12 (a hypothesis, not a
count): drop lists for arena types with destructors (the lab requires `!needs_drop`), WTF-8 strings and the long
form of `ThinSlice`, rewind of a speculative parse (A's shape for it is a nested scope), the plain-pointer
representation for Windows and wasm, lazily parsed member lists, and the hand-off of a thread's arena. Expect
20-25 sites in the core, all with entries like the ones above.

## How A's reclaimable storage stays sound

- The allocation context `Cx<'a>` *is* the target (`&'a Bump`, one register where it is passed, nothing on a
  dereference; the base stays a constant). A brand cannot be routed to another arena by thread-local state.
- `Region::scope(|cx| ..)` makes a fresh, higher-ranked brand and frees the region when the closure returns; the
  result type cannot name the brand.
- A file version (`FileRegion`) is built under a fresh brand `'f` with a write token `Build<'f>`, and read later
  through `view(&'p self)`, which rebrands to the borrow of the owner. Shared types are covariant in their brand,
  and writes to shared fields take `Build<'a>` of the object's own brand. Only `FileRegion::build` (fresh) and
  `Build::leaked()` (`'static`) mint tokens, so a view cannot be shrunk to any brand a token exists for, and nothing
  shorter-lived can be stored into a shared file. `Drop` frees the version: every view borrows it.
- Checker types (`Type<'a>` with plain cells) are invariant, `!Sync`, and live in one region; pools are branded.

## Kill criteria

| criterion | C | A | D-lite |
| --- | --- | --- | --- |
| over +0.5% instructions on any kernel | pass | pass | **killed** (K2 +5.3%, K4 +3.7%) |
| core over 40 sites | pass (11 + 2) | pass (9 + 3) | pass (9 + 20 `Row` impls) |
| any Miri failure | pass (12/12) | pass (12/12) | pass (12/12) |
| a misuse fixture compiles (A) / has no stated contract (C) | every compiling fixture has a stated contract; **fails the 07:05 ruling for reclaimable storage** | pass | n/a |
| RSS over +5% on K3 or K4 | pass | pass | pass |

## Adopting the hybrid on the real tree

1. Keep `P<T>` as `Ptr<'static, T>` (an alias) so unmigrated crates compile unchanged; batch arenas stay immortal and
   `'static` is true for them.
2. Give allocation an explicit context: `Cx<'a>` stored in the checker and passed to the parser and binder, in
   place of the thread-local `CURRENT` target. This alone removes the misrouting class and the TLS lookup.
3. Move reclaimable storage behind owners whose views borrow them: file versions (`FileRegion`-style) and programs
   in the language server and watch mode; checker scratch as scopes; pools branded with their region.
4. Gate writes to shared AST and binder fields on a build token of the object's brand; late writes after binding
   are the thing to inventory first (the safety-lifetime lane's codemod).
5. Fold the packed lane's `tsrs_core::packed` (`Headed`) and the recycle lane's `Pool` into the same module: they
   are the lab's `Headed`/`Family` and `Pool` with the real tree's extra cases.

## What would change the recommendation

- If the codemod for A leaves more than a few percent of changed lines to hand edits on a sample crate (the
  safety-lifetime lane), A's migration cost may justify C for batch plus an explicit lease type for the language
  server, which is A on a smaller surface.
- If the real tree's late writes to shared nodes after binding (diagnostics, emit, the language server's reparse)
  cannot be routed through a build token, the rebrand argument breaks and those fields need their own owner.
- D-lite would need a zero-cost total decode (`Kind` padded to 2^16 values, every payload field an atomic) and still
  pays for `Option` and tag checks the other arms trust; the measured +4.6% on reads says no.

## Reproduce

On a box with Rust 1.100.1 and a nightly with Miri, from `lab/`:

    cargo build --release
    node tools/measure.mjs 5 armc,arma,armd K0,K1,K2,K3,K4 1
    node tools/measure.mjs 3 armc,arma,armd K2 8
    node tools/disasm.mjs arm0 armc arma
    node tools/fixtures.mjs
    bash tools/miri.sh
    node tools/count.mjs arma/src/*.rs     # the scorer's lexer (scorer/components/rustlex.mjs)
