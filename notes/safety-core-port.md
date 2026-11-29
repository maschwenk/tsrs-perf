# safety-core-port: the lifetime design's core in tsrs_core, step one

Progress on tsrs#646 (sound lifetimes, avoidable unsafe, memory leaks). Campaign run-20261129, lane safety-core.
This step stacks on the packed-words branch (`hill-climb/safety-packed-1129`, typed node header and core packed
words), whose reviewed revision `fe90c18e` is the starting point and the baseline of every number here.

## In plain words

The memory-design bake-off (notes/safety-lab-bakeoff.md, on the lab branch) recommended handles that carry a
lifetime: `Ptr<'a, T>`, where `'a = 'static` is true for the thread arenas (never freed) and a shorter `'a` is a
borrow of whatever owns reclaimable storage. This step puts that handle type into the real `tsrs_core` and removes
the unsafe that the core's own ownership bookkeeping needed, without changing what the rest of the tree compiles to:

- `P<T>` is now an alias for `Ptr<'static, T>`. Every crate compiles unchanged and the shipped binary does the same
  work. A handle with a shorter lifetime is the same 32-bit value; the lifetime exists only for the compiler.
- The slab bookkeeping (the 1 MiB blocks that region chunks are carved from) was a reference count written by hand:
  a raw `Box` pointer plus an atomic counter, with seven unsafe blocks to read and free it. It is now `Arc<Slab>`, the
  same count with the same atomic operations, and the release moved into `Slab::drop`.
- Three wrappers declared themselves thread-safe unconditionally (six declarations). `SP` (a pointer to a `static`) needs no declaration
  at all. The one-word string and slice types (`PackedStr`, `ThinSlice`) now keep their address as an integer whose
  provenance was exposed when they were made, so the compiler derives their thread safety from what they point to:
  a `ThinSlice<T>` crosses threads only when `T` is thread-safe. No code in the tree had to change for that, so no
  slice of non-thread-safe values was being shared.
- The link stores' fixed-size slot arrays (`PSlot::first` and the unsafe `PSlot::nth`) became `PChunk<V, N>`, which
  allocates its own array and indexes modulo `N`, so every read is in bounds by construction. `PSlot::first` was
  unsound as written: it was a safe function that turned any `&'static` slice into a handle with an unchecked
  conversion, so a slice of a real `static` would have produced a handle to the wrong address in the compressed
  format (both callers passed fresh arena arrays, so it never happened).
- Three obligations that were written out once per pointer format or twice per type now have one block each.

**Result.** Unsafe sites outside operating-system code: 338 → 319 (the scorer's lexical count; 453 → 434 in
total). The amount of code inside unsafe blocks fell too, 8,846 → 8,560 tokens, so nothing was hidden by widening
a block. It costs nothing: single-threaded instructions are within 0.01% of the starting commit on webpack, typeorm
and t3code-server, peak memory is within 0.5%, and the output is byte-identical.

**What it does not do.** No path that frees memory is sound yet: under the `'static` alias, every region (file
versions, programs, checker scratch, emit scratch) is still reachable through safe code returning `&'static`, which
is exactly the gap the independent review of the base branch describes. Step two, which makes those paths borrow
their owner, needs the allocation context passed explicitly through the checker and the emitter; it is a codemod,
not a core change, and was not started (see "Step two").

## Sites removed, the obligation each carried, and what discharges it now

| file | site (before) | obligation it carried | how it is discharged now |
| --- | --- | --- | --- |
| arena.rs | `slab_release_ex`: `&*slab` | the caller holds one of the slab's references | the caller holds an `Arc<Slab>` |
| arena.rs | `slab_release_ex`: `Box::from_raw` (two blocks, two `from_raw` rows) | the box came from `new_slab`'s `into_raw` and this is the last reference | `Arc` frees the `Slab` after the last reference |
| arena.rs | `slab_release_ex`: `dealloc`, `release_chunk` | every chunk carved from the slab was released | the same two blocks, moved into `Slab::drop` (kept, see below) |
| arena.rs | `slab_carve` (three blocks): `(*cur).base`, `(*cur).size`, `&*cur` | the thread's current slab is kept alive by its reference | the thread-local holds an `Arc<Slab>`; reads go through it |
| arena.rs | `own_slab`: `(*slab).base` | the slab was just made | an `Arc<Slab>` |
| arena.rs | `Arena::new_chunk_at`: `base.add(size)` | one past the end of the allocation (in-bounds offset) | `wrapping_add`, which has no precondition and gives the same address |
| ptr.rs | `impl Send/Sync for SP<T>` | an `SP` is a `&'static T` under the threading contract | auto traits of `&'static T`; every `SP` is made from a `static`, whose type is `Sync` |
| ptr.rs | `impl Send/Sync for PackedStr` | it stands for a `&'static str` | its field is an integer (`ExposedAddr`), so it is `Send + Sync` by construction |
| ptr.rs | `impl Send/Sync for ThinSlice<T>` | it stands for a `&'static [T]` under the threading contract | auto traits of its `PhantomData<&'static [T]>`: `Send + Sync` iff `T: Sync` (now conditional) |
| ptr.rs | `P::unpack`, plain pointers (two blocks, 64- and 32-bit) | the low bits are the exposed address of a live arena object | one block for both widths (the address is computed by `cfg`) |
| ptr.rs | `PackedStr::new_long` | `4 + len` fresh, 4-aligned bytes | the existing `alloc_slice_aligned4` primitive copies the prefix and bytes |
| ptr.rs | `PSlot::first` | the array lives in the arena (not checked: unsound for a `static`) | `PChunk::new_default` allocates the array itself (new block, true by construction) |
| ptr.rs | `unsafe fn PSlot::nth` and its block | the array has more than `i` slots | `PChunk::get` masks `i` to `N` (new block, in bounds by construction) |
| links.rs | `LinkStore::at`, `keyed_at`: `PSlot::nth` | as above, at each of the link stores | `PChunk::get` (safe) |

Added or moved: `Slab::drop` (2, moved from `slab_release_ex`), `PChunk::new_default` and `PChunk::get` (2, the
core's discharge of `PSlot`'s two obligations). The inventory (tools/lint/unsafe_sites.tsv) records each.

## What the review of the base branch found, and where this step stands on it

1. **The plain-pointer one-word node header is covariant in its link type** (safe code can store one pointer type
   and read back another; Windows build). Not touched here, and its pattern was not copied: `Ptr<'a, T>` is a plain
   `Copy` handle, and the core's new types (`PChunk`, `ExposedAddr`) have no setter through a shared reference. The
   fix belongs to the packed-words lane; this branch rebases onto it when it lands.
2. **No packed handle or headed allocation keeps the owner of its memory alive.** Still true after this step, for
   every region: the alias makes every handle `'static`. What the type system rejects now and did not before: nothing
   on the reclaimable paths. What it now checks that it did not: that a `ThinSlice<T>` crosses threads only with a
   thread-safe `T`, and that a link-store slot index stays inside its chunk. The paths it still does not reject, with
   the change that would: a handle into a file version kept after the language server drops it (needs `FileRegion`
   views, as in the bake-off's arm A); a checker's scratch objects kept after `SlotChecker` drops its region (needs
   `Checker<'c>` with an allocation context); emit scratch escaping through `escape_scratch` (needs branded scopes for
   the emitter and an explicit lease for the diagnostics that escape).
3. **Handles cross threads unconditionally.** `P<T>` still does: making it conditional on `T: Sync` breaks every
   shared AST type, whose late-written fields are `Cell`s. The bake-off measured the alternative on the read kernel
   (typed header plus relaxed atomics for those fields, 0.998 of today's instructions); it is a separate change across
   tsrs_ast and tsrs_binder. Two of the wrappers that had the same decree now derive it (above).

## Program ownership: a lifetime-carrying view, not a forever reference

Upstream tsrs#668 asked whether a program should be held through a lifetime-carrying view or through an `Arc`-like
owner that the checker pool and the incremental program clone. It was closed without an answer; the one maintainer
comment objects that it still leaks the program. This core supports the lifetime-carrying view: `Ptr<'a, T>` exists
so that data in reclaimable storage is reached through a borrow of its owner, and `'static` stays only where it is
true. The program-ownership lane (`hill-climb/safety-owners-1129`) chose the same shape for programs (an owner that
lends `&Program`) and found it took six edits in the compiler crate. An `Arc`-cloned owner would keep the memory
alive longer than needed (the checker pool and the incremental program would each hold it), which goes against the
reclamation failures below.

Tests any design must pass, from public issues: tsrs#597 (a very large build ran out of the reserved address range
at about 100 GB because arenas were not reclaimed) and tsrs#677, tsrs#678 (small leaks at each API snapshot and each
language-server configuration reload). This step does not make freeing harder: slabs are released at the same moment
as before (the last chunk and the thread's reference gone), and poison mode still never releases a region's slabs.

## What is left in the core, and what would remove it (a count, not an estimate)

`tsrs_core` source now has 138 unsafe sites (about 125 outside the operating-system allowance). By what they serve:

| group | sites | what removes them | after |
| --- | --- | --- | --- |
| handle constructors from bits, keys and references (`from_bits`, `from_key`, `unpack`, `from_arena`, `array_add`, `cast`, `arena_neighbor`) | 24 | every caller moves to a typed core word or a handle projection. About 20 callers in tsrs_ast and tsrs_checker. A flow node's link and a symbol's parent field hold a handle whose type is decided by flags in another field: safe only if the variant moves next to the handle, which costs 4 bytes per flow node and symbol (32-bit handles have no spare bit) | 2-4 |
| handle dereference (`P::get`, both formats) | 2 | essential | 2 |
| fresh writes (`P::new`, `alloc_with`, slices, strings, layouts) | 10 | one allocation primitive per shape once the allocation context is explicit | 5 |
| size-class free lists and frees | 14 | the recycling lane's type-stable pools (its branch deletes `free_raw` and the free lists) | 0 |
| packed slices and strings (`ThinSlice`, `SliceCell`, `OptionSliceCell`, `PackedStr`, the string builder) | 12 | one decode per format | 6 |
| thread-local allocation target and region scopes | 7 | the explicit allocation context (`Cx<'a>`): no raw arena pointer in a thread-local | 2 |
| region destructors (drop lists, poison fill) | 5 | essential while arena types have destructors | 3 |
| Send/Sync by decree (`P`, `FrozenCell`, regions, spare arenas, a debug registry) | 9 | relaxed atomics for late-set shared fields (`P`); `EntryVec` → `Vec` side branch (`FrozenCell`) | 4 |
| `FrozenCell` borrows | 2 | the same side branch | 0 |
| packed words and headers (packed-words lane) | 10 | that lane's fix | 8 |
| operating-system memory: reservation, page commit and release, residency, the allocator hook | 21 | essential; 8 of them are in the frozen boundary allowance | 13 outside it |
| shared type graph (off by default) | 16 | deleting the experiment (Max's decision) | 0 |
| WTF-8 strings | 4 | a byte-backed string type | 4 |
| `PChunk` (new) | 2 | essential | 2 |

With every row's change made, the table's "after" column sums to 51-53 sites outside operating-system code if the
shared type graph is deleted, and 67-69 if its 16 sites stay (an earlier version of this note said 49 and 60; the
independent review recomputed the sums). These are design estimates, not lower bounds. The campaign's target of under 40 for the whole tree is therefore not reachable
through the core alone: it needs the reservation rows (9 in reserve.rs outside the allowance) either redesigned or
recognised as operating-system code, the shared type graph deleted, and the logic and ownership classes outside the
core brought down by the other lanes.

## Step two (not started): branded reclaimable storage on one real path

The smallest real path is a checker's scratch region in the checker pool (`SlotChecker`): the region is made, entered
while the checker is created and while it checks, and dropped with the slot. Making it sound end to end means
`Checker<'c>` holds an allocation context `Cx<'c>` (the bake-off's design: the context is the allocator, one register
where it is passed, nothing on a dereference) and allocates through it instead of the thread-local target; the
handles it creates are `Ptr<'c, _>`; diagnostics that must outlive the slot are copied or given an explicit lease. The
program-ownership lane's `Checker<'p>` experiment (157 impl headers, 122 errors, 96 of them two repeated closure
errors) is the same codemod with a second lifetime. Order: the codemod on tsrs_checker first, then the pool, then the
language server's file versions.

## Measurements

Paired on one m8g.4xlarge (Graviton4), 5 alternating pairs per project, release profile as committed,
`-p . --noEmit --incremental false --pretty false --singleThreaded`, against the starting commit `fe90c18e`:

| project | instructions, starting commit | this branch | ratio (median of pairs, range) | peak RSS ratio | output |
| --- | --- | --- | --- | --- | --- |
| webpack | 10,033,419,756 | 10,033,152,380 | 0.99997 (0.99965..1.00013) | 0.997 | identical |
| typeorm | 5,760,540,737 | 5,760,650,997 | 1.00007 (0.99999..1.00017) | 0.995 | identical |
| t3code-server | 45,514,839,434 | 45,513,197,575 | 0.99996 (0.99977..1.00001) | 0.999 | identical |

A negative result on the way: routing `ThinSlice::get_long` (a cold path) through `long_ref` to save one unsafe block
cost +0.5% instructions on all three projects (webpack 10.093 G, typeorm 5.788 G, t3code-server 45.85 G), found by
building each commit of the branch and then a variant undoing each part of the guilty one. It changed how the hot
`ThinSlice::get` inlines. `get_long` keeps its own dereference, with a comment saying why.

Correctness on the box, on this branch: conformance 13,700 of 13,700 in both checker histories plus the scheduling
sweep (38 runs, none failed); 86 of 86 regression fixtures; workspace tests (all passed); Clippy with warnings denied
in both pointer formats; the wasm32 check; the source lint. Miri, the targeted jobs CI runs (the maintainers' stated
direction: a small set, not the whole suite): plain-pointer arena tests, compressed arena and packed tests, the AST
node-header and symbol-table tests, and the same under Tree Borrows, all passing. The Miri test base still has the
range problem the review found (it accepts a 32 GiB interval for a 256 MiB simulated reservation); this step did not
change it, and these runs do not exercise release or reuse.

## Reproduce

On a box with Rust 1.100.1, a nightly with Miri, Node 26 and Go 1.27, from the checkout:

    cargo build --profile ci --locked -p tsrs_cli -p tsrs_testrunner -p tsrs_determinism
    target/ci/tsrs_determinism conformance --tsrs-test target/ci/tsrs-test
    tools/regressions.sh target/ci/tsrs
    node /path/to/scorer/components/unsafe.mjs --cand-src . --lexical-only --work /tmp/w --out /tmp/u.json

## Independent review (stack after fixes) and what changed

The review reproduced the count (338 → 319 outside operating-system code, 453 → 434 in total, 8,846 → 8,560 enclosed
tokens) and found two new problems, both fixed on `hill-climb/safety-core2-1129` (rebased onto the corrected packed
words, `a0676816`):

- **A retired range could go back into circulation when a region's free unwinds.** Region destruction runs the
  region's `on_free` callbacks and the destructors of values stored in it before it marked the slabs as never to be
  reused; with the slab count now an `Arc`, an unwind there dropped the slab references normally, so the last one
  could put a retired slab in the reuse cache. The old raw pointers simply leaked on unwind. Now the retire flag and
  poison mode's retention are applied to the slabs before any callback or destructor runs. Test:
  `region_unwind_test` (a panicking callback and a panicking stored destructor on a dedicated slab), which fails on
  the previous commit and passes on the fix.
- **`PChunk`'s plain pointer (Windows, wasm) was derived from a reference to the first slot only**, which grants
  access to that slot and not its siblings. It is now derived from the whole slice. (The old `PSlot::first` had the
  same weakness.)
- Cheap and inherited: `LinkStore::create` published a key before allocating the chunk for its slot, so a
  `Default` that unwinds could leave a key without a slot; the chunk is now allocated first. The numeric link store
  still exposes its index cells publicly and the chunk lookups stay unchecked (measured +0.6% with bounds checks); not
  changed here.

Inherited and still open, stated plainly: a handle (`P<T>`, and `PChunk` and its slots) can outlive its region
through the lives-forever alias, which the scratch-region step attacks; and a handle can cross threads with a payload
that is not thread-safe, because of the declaration `unsafe impl<T: ?Sized> Send for Ptr<'_, T>` and its `Sync`
twin in crates/tsrs_core/src/ptr.rs, which the thread-safety lane owns.
