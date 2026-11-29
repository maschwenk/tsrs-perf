# mem-safe-recycle: recycling without raw writes (type-stable pools)

Status after independent review (2026-11-29, 10:30 UTC): **not sound as it stands; do not stack.** The pool
removes the old raw write over live memory, but an independent reviewer found three problems, confirmed below. Two
of them mean safe code can still reach undefined behaviour through the pool, so the safety claims in the rest of this
note do not hold yet. The checker changes that do not depend on the pool (a typed tail pointer in the inference
context, and a range-checked conversion from a reference to a handle) were split out with the crash's regression case
and measured on their own (see the companion branch in References).

## Review findings and what a sound pool would need

1. **A handle is accepted on return, not on issue.** `Pool::give` checks that the address lies inside the current
   arena's chunks and stamps the pool with that arena's number. A copied handle returned late is therefore accepted if
   its address happens to lie in a live chunk: after a parser rewind discarded the object and the space was reused for
   something else, or after a region was freed and its address range given to a new region. The next `take` then resets
   memory that holds an object of another type. The tests only covered handles already in the pool when their arena
   died, and a give that happened before the rewind.
   *What is needed:* the pool must record what it issued, and refuse anything else. For example, `take` returns a
   lease that cannot be copied or sent to another thread, and `give` accepts only that lease; or the pool keeps the set
   of handles it issued and not yet received back. The pool must also prevent a rewind of issued blocks (bump the arena
   epoch at `take`, not only at `give`) and must die no later than the arena it allocates from (owned by that arena, or
   by an object that cannot outlive it). Refusal should be a fresh allocation in release builds and a panic in debug
   builds; neither changes output.
2. **Handles cross threads; the pool does not.** Only the list of free handles is per thread. `P<T>` is `Send` and
   `Sync` for every `T` by decree, so another thread can hold a handle and read the object while `reuse` writes its
   fields one at a time; the mapper's two words and the flow node's flags and link must agree for decoding. That is a
   data race. Also, an inference-context tail is partly reset before a borrowed vector makes its last setter panic, and
   returning a foreign inference context clears its candidate lists before the ownership check.
   *What is needed:* pools owned by the object whose thread confinement is already guaranteed: a pool per binder for
   flow nodes, dropped before the bound file is published to checker threads; a pool per checker for mappers, inference
   contexts, infos, tails and candidate lists, used only through the checker's exclusive lease (the language server
   moves a checker between threads, so a thread-local pool is wrong for these). Mapper constructors would need the
   checker or its pool passed in. Ownership must be checked before any nested state is touched, and fallible borrows
   taken before any field is written. Thread confinement by construction also needs `P<T>` to stop being `Send` and
   `Sync` for non-`Sync` targets, which is the honest-threads lane's work.
3. **Leaks.** The pools' vectors are never freed (`ManuallyDrop`), and checker worker threads exit after one idle
   second, so every exit loses a vector. Watch mode keeps the replaced program's wrapper block per rebuild.
   *What is needed:* owner-held pools dropped normally (item 2 gives that), and an owning wrapper for the watch-mode
   program that reclaims both blocks after the last reader, including the path that shares a snapshot.

Credit, per the reviewer: 16 of the 47 removed sites are direct and independent of the pool (14 in the old free-list
code, plus the two checker changes). Three only stopped reusing immutable lists, 26 depend on the pool's lifetime
and thread guarantees, and 2 removed the watch-mode free.

What follows is the note as written before the review. Its claims that the bug class is impossible and that a
pooled block never outlives its region are wrong for the reasons above.

This was the recycling piece of the 2026-11-29 hill-climb's memory-model plan. It follows notes/mem-recycle.md (why
recycling exists) and notes/fix-arena-recycle-uaf.md (the bug it caused).

## In plain words

The checker and the binder recycle objects they made and are done with: mappers, inference contexts and their
infos, tails and candidate lists, and dropped branch labels with their list cells. Until now a recycled block went
onto a per-thread free list for its size class: `free!` wrote a free-list link into the block's first word, and the
next `P::new_recycled` of any type of that size wrote a new value over it, both through raw pointers. A handle kept
by mistake past the free therefore saw a free-list link or an object of another type, and the write itself was
undefined behaviour whenever the block was still behind a live reference, which is how the `panic = "abort"`
builds crashed (notes/fix-arena-recycle-uaf.md).

Now each recycled type has a `tsrs_core::Pool<T>` (one per thread, a `thread_local!` next to the type). `give(p)`
keeps the handle, `take(value)` hands a kept object back after resetting it in place through `Reuse::reuse`, which
writes every field through its cell. Nothing is ever freed and nothing is written through a raw pointer, so a
recycled block holds a valid `T` from its first allocation until its arena is gone, like any `P::new` block. A
handle kept by mistake now reads the next `T` made in its block: a wrong answer that tests and the identity gates
can catch, never undefined behaviour. Lists that are immutable slices (type-argument lists, an inference context's
info list) are no longer recycled at all.

## Design choice: type-stable reset, not a scope lifetime

The parent's ruling of 07:05 UTC (safety-lane-rules.md) says recycled storage must not be reachable through a safe
API returning `&'static`, unless reuse is type-stable and reset-only. This lane takes the type-stable option:

- The storage is never reclaimed. A pooled block is not freed or handed to another type; it stays a `T` for the
  life of its arena. So `P::get` returning `&'static T` stays as true for it as for any other block of that arena:
  recycling adds no reclaimable storage. (What the arena's own lifetime is, batch leak arena or a language-server
  region, is the region owners' question, unchanged here.)
- No field can be left invalid mid-reset: every field of a pooled type is a `Cell`, `OwnedCell` or `RefCell`;
  `reuse` sets each from a fully constructed value (it destructures the value exhaustively, so a new field cannot be
  forgotten), and nothing else runs between the sets (no callbacks; the pool is per thread). Words that are decoded
  together are written together: `TypeMapper`'s two words come from one constructed pair, and `FlowNode`'s link is
  written with the flags that say how to decode it. A stale shared reference that reads after the reset reads the new
  value; the reads in between are impossible on one thread.
- `RefCell` contents (candidate lists, intra-expression sites) are replaced with `RefCell::replace`, which panics if a
  stale borrow is alive instead of overwriting the borrowed vector.
- A pool never holds a block whose arena could go away while the pool hands it out. `give` keeps a block only if it
  lies in the current allocation target's chunks (current chunk first, then the retired ones) and tags the pool with
  that arena's serial (process-unique, never reused like an address); `take` reuses only while the arena with that
  serial is current, and a current arena is alive. `give` also bumps the arena's epoch, so a parser rewind can never
  discard a block a pool holds.
- `TSRS_ARENA_POISON=1` turns reuse off (`give` keeps nothing).
- Address identity is what it was: the free lists also handed a recycled address to the next object of that size
  (usually the same type), so caches keyed by an object's address or id see nothing new; ids never depend on
  addresses (notes/mem-recycle.md). A double `give` makes two takers share one valid object, a logic bug.
- Blocks of another arena are ignored by `give`, which also covers the frozen shared-graph seed: `InferenceContext::recycle`
  never checked `sharedgraph::frozen` for the context and its infos, and with the free lists it relied on its callers
  for that; now a seed block cannot enter a fork's pool.

A scope lifetime for scratch (design A's `Scratch<'s>`) would also forbid the stale use at compile time, but every
recycled object here is reached through `P<T>`, which has no lifetime yet; that is the lifetime lane's change, and a
pool needs no lifetime to be sound.

Pools are per thread rather than per checker: the constructors that allocate mappers, contexts and flow nodes take
no checker, and the old free lists were per thread too. The arena tag makes a pool's reach exactly what the free
lists had (one allocation target at a time). Cross-thread reads of a recycled object would still be a data race on
its cells, as any `Cell` write on a shared object is today; recycled objects are never escaped, and a frozen shared
seed's mappers are never given back (`recycle_mapper` checks `sharedgraph::frozen`). That rests on the `P` Send/Sync
decree, lane L5's subject.

## What changed

- `tsrs_core::pool`: `Pool<T: Reuse>`, `Reuse` (impls for `Cell<T>` and `RefCell<T>`). `Arena` gains `serial` and
  `contains`; the size-class free lists, `free_block`, `pop_free`, `push_free`, `free_raw`, `free_slice_ptr`, `free!`,
  `free_slice!`, `P::new_recycled` and `alloc_slice_recycled` are deleted.
- `TypeMapper.first` is a `Cell` (the struct already had one, so no `noalias readonly` was lost); mappers come from
  `MAPPERS`. `recycle_mapper` and `recycle_mapping` are safe functions; `recycle_mapper_with_targets` is gone (lists
  are not recycled).
- `InferenceContext`'s tail pointer and escaped bit, packed into one `usize` and decoded with `P::from_bits_opt`,
  are an `Option<P<InferenceContextRare>>` and a `bool` (48 bytes with compressed pointers, as before).
  `InferenceContext::as_p` takes `&'static self` and uses the checked `P::from_static` instead of `P::from_arena`;
  `mapper()` / `non_fixing_mapper()` callers write `n.get().mapper()`.
- Contexts, tails, infos and candidate-list cells come from `CONTEXTS`, `RARES`, `INFOS`, `CANDIDATE_LISTS`.
- `FlowNode.text_index` and `FlowList.flow` are cells (`FlowList::new`, `FlowList::flow()`); the binder recycles
  dropped labels and their list cells through `FLOW_NODES` / `FLOW_LISTS`.
- Watch mode no longer reuses the replaced `Program` / `Snapshot` blocks (`free_replaced` is gone; `drop_replaced`
  still runs their destructors). One program and one snapshot arena block stay per rebuild (their heap contents are still dropped).
- Tests: `tsrs_core` arena tests for the pool, including the shape of the old bug (a block recycled and reused while a
  protected reference parameter to it is live: defined, and the reference reads the next object) under Miri with
  Stacked and Tree Borrows; the Miri job's negative control (a free of a reference parameter) went with the free
  API. Regression fixture `testdata/regressions/recycled-mapper-tail-recursion` (the three-line reproduction of the
  `panic = "abort"` crash plus longer tail recursions); its expected output is the integration tip's (byte-identical
  to the candidate's), not regenerated with tsgo on the box.

## Results

One rented m8g.4xlarge server, release profile as committed. Each number is the median, over alternating pairs of
runs on that server, of this change against the commit it started from (the campaign's integration branch).

| measure | t3code-server | mikro-orm | webpack | vscode |
| --- | --- | --- | --- | --- |
| single-threaded instructions:u, 3 pairs (first version) | +0.155% | +0.191% | +0.074% | |
| default-mode peak RSS, 5 pairs (first version) | +0.21% | +0.38% | | -0.04% |
| output bytes, single-threaded and default | identical | identical | identical | identical |
| `TSRS_ARENA_POISON=1` output | identical | | identical | |

Final version (the pool checks its arena before touching its list, and has no destructor, so reaching the
thread-local pool needs no registration check), 5 pairs:

| measure | t3code-server | mikro-orm | webpack | vscode |
| --- | --- | --- | --- | --- |
| single-threaded instructions:u | +0.090% | +0.119% | +0.060% | |
| default-mode peak RSS | +0.51% (pairs -0.14..+1.39%) | +0.17% | | -0.14% |
| output bytes, single-threaded, default and poison | identical | identical | identical | identical |

An intermediate version that read the pool's list before the arena check cost +0.20 / +0.21 / +0.09%: the empty
pool is the common case, and its tag (0) fails the cheap compare before any `RefCell` borrow.

So same-type reuse costs no measurable memory on these projects: notes/mem-checker-scratch.md found the free lists
never held more than 6 KB per checker, i.e. recycled blocks are reused almost at once, and the type of the next
allocation of a size class is almost always the type just freed. The lists that are no longer recycled are small.
The instruction cost is the pool's thread-local access and arena check on every allocation of a pooled type (all
mappers and flow nodes go through `take`).

Unsafe count (scorer `unsafe.mjs --lexical-only`, against the integration tip): `unsafe_sites_non_boundary` 356 ->
309 (`unsafe_sites_total` 471 -> 424; `unsafe_not_widened` passes). 8 of the removed sites were in `tsrs_core`'s arena tests of the deleted free API (tests-benches 28 ->
20); they are not claimed as safety.

## Removed sites and the obligation each discharged

| site (inventory key: file, item) | obligation the `unsafe` stood for | how the new code discharges it |
| --- | --- | --- |
| ptr.rs `free_raw` fn + block; `free_slice_ptr` fn + block; macros `free!`/`free_slice!` | caller proves nothing reachable or live points into the block, and no frame holds it as a protected reference | nothing is freed: `Pool::give` keeps a handle; a holder that was missed reads a valid object, so there is no "nothing points here" to prove |
| arena.rs `free_block` fn + 2 blocks; `Arena::push_free` fn + 2 blocks; `Arena::pop_free` block | the block is dead, 8-aligned, of the class size; its first word may hold the link; poison write through exposed provenance | no in-block free-list link: the pool's list is a `Vec<P<T>>` outside the blocks |
| ptr.rs `P::new_recycled` 2 blocks; `alloc_slice_recycled` block | a dead block of exactly this size can be overwritten with a `T` (any `T` of that size) | `take` resets a block that already holds a `T` through `&T` and its cells; lists are allocated fresh |
| mapper.rs `recycle_mapper` fn; `recycle_mapping` fn + block; `recycle_mapper_with_targets` fn + 2 blocks | caller made `m` (and `targets`), is done, and nothing else holds them | same knowledge, but now only a correctness assumption: misuse yields a reused mapper, not UB, so the functions are safe |
| checker_09/10/11/12/13/14, inference.rs: the 14 recycling-site blocks (`get_constraint_of_distributive_conditional_type`, `append_mapped_type_index_info`, `get_type_of_mapped_symbol_worker`, `mapped_type_add_member_for_key_type`, `get_conditional_type_instantiation_ex` x2, `get_conditional_type` x2, `get_tail_recursion_root` x2, `is_generic_mapped_type_worker`, `add_member_for_key_type`, `substitute_indexed_mapped_type`, `get_inferred_type`) | as above, per site, plus "the list is not kept by a simple mapper" for the list frees | calls to the safe `recycle_mapper` / `recycle_mapping`; list frees deleted |
| checker.rs `InferenceContext::recycle` 6 blocks; `LazyVec::recycle` block | the context, its mappers, infos, info list, tail and candidate cells are held only by the dying context | `give` to the typed pools; the info list is not recycled |
| checker.rs `InferenceContext::rare` block | nonzero bits were stored from a live `P<InferenceContextRare>` | the field is a typed `Cell<Option<P<InferenceContextRare>>>`; the escaped bit is its own `Cell<bool>` |
| checker.rs `InferenceContext::as_p` block | `self` is an arena object (contexts are only made in the arena) | `as_p(&'static self)` with `P::from_static`, which checks the arena range in compressed mode |
| binder.rs `Binder::recycle_flow_label` 2 blocks | the label and its list cells are referenced by nothing | `give` to `FLOW_NODES` / `FLOW_LISTS`; a missed holder reads the next flow node |
| incremental program.rs `Program::free_replaced` fn + block | the replaced program and snapshot blocks are dead and allocated in this thread's arena | not discharged: removed with the free API. The blocks now stay (a leak of two small blocks per watch rebuild), and `drop_replaced`'s own unsafe remains. Counted honestly: a free became a leak, not a safety win |

## What could not be removed here, and why

- `mapper.rs` `TypeMapper::data_with_array_order` (kept, re-keyed): the tagged-word decode of the two mapper words.
  Safe decoding of packed words is lane L1/L2's (packed words); the reset rule above keeps its precondition (the
  words are a constructed pair) true under reuse.
- `nodebuilderimpl_2.rs`, `relater_2.rs` and `nodecopy.rs` `as_p` and similar self-to-handle conversions are not
  recycling; the same `&'static self` + `P::from_static` change would remove them where callers hold a `P`.
- `ptr.rs` `with_scratch_arena`, `arena.rs` `scratch_contains`, `ast.rs` `new_node_scratch` and
  `new_node_with_rare_scratch`: scratch *regions* (whole regions freed at once, the node builder's and emit's), not
  recycling of single objects. Their soundness is a region lifetime; that is design A's `Scratch<'s>` brand (lifetime
  lane), or the owners lane.
- `Program::drop_replaced` (ownership lane L4).

## Not done

- A per-checker pool (the brief's wording): it would need the checker in every mapper and flow constructor, for the
  same reach as the per-thread pool with its arena tag.
- Instruction cost could likely drop further (the pools' thread-local access per allocation); it is within budget.
- tsgo was not run on the new fixture; the conformance and fourslash suites, and memory on the private monorepo, were
  left to the campaign scorer's full measurement, which had not reported when this note was written.

References: design m_hspxbzttp#m_bkknxkvv6 section 2; lane task m_j536835b4; measurement request m_nzv1rf309; base
commit 6fdd5f14; first version 1a13bb53; final code 54a2c471; box run tsrs-safety-recycle.
