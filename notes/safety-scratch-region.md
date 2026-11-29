# safety-scratch-region: making a checker's scratch region safe, and how far that spreads

Progress on tsrs#646 (sound lifetimes, avoidable unsafe, memory leaks). Campaign run-20261129, lane safety-scratch.
It builds on the core port (notes/safety-core-port.md), rebased onto the corrected packed-words branch: branch
`hill-climb/safety-core2-1129`.

## In plain words

The goal was one path that really frees memory, made safe end to end: a checker's scratch region in the checker pool,
with the checker allocating through an explicit context, so the compiler (not a convention) rejects any value that
outlives its region.

**What exists now.** The core has the mechanism, and it is enforced by the compiler:

- `Cx<'a>`: an allocation context that holds the arena itself (one register where it is passed, nothing on a
  dereference; the base stays a constant). It cannot be stretched to a longer lifetime and cannot move to another
  thread.
- `ScratchRegion`: the owner of a scratch region. `cx(&self)` lends the context; every value allocated through it is a
  `Ptr<'_, T>` tied to that borrow. `reset(&mut self)` frees everything and starts again. Dropping or resetting the
  region while anything from it is alive is a compile error. The owner cannot be cloned (nobody else can free the
  region under the borrow) and is not shared between threads.
- Five compile-fail checks (crates/tsrs_core/tests/compile_fail): a value escaping its region (E0597), a reset while a
  value is alive (E0502), a drop while a value is alive (E0505), the context moving to another thread (E0277), and a
  control that allocates, uses, resets and allocates again (compiles). A run-time test (`scratch_test`) checks that
  values stay readable until the reset and that destructors run exactly once on reset and on drop; it passes under
  Miri (Tree Borrows on the compressed handles, and the plain-pointer build).

**What does not exist yet.** The checker does not use it. Converting the checker is the step this lane measured, and
the measurement is the result: a script does most of the edits, but it cannot finish until the core's slice and link
containers themselves carry the lifetime.

## How far the change spreads (the measurement)

tsrs_checker is 108,649 lines in 57 files. A text-level codemod (tools/codemod/brand-checker.mjs, seven passes) brands
every checker type that holds a checker-allocated handle with the checker's lifetime `'c`:

| what the script changed | count |
| --- | --- |
| types branded (of 267 defined in the crate; found by a fixpoint over field types from the 4 handle seeds) | 145 |
| files touched (of 57) | 50 |
| lines changed | 4,760 (4.4% of the crate) |
| handle types rewritten (`P<Type>` → `Ptr<'c, Type<'c>>`, and the other branded types) | 3,976 |
| bare type uses given `<'c>` | 789 |
| impl headers given `'c` | 558 |
| free function signatures given `'c` | 226 |
| `&'static` references to branded data made `&'c` | 147 |
| allocation calls routed through the checker's context (`self.cx.alloc`) | 74 |

What the compiler still rejects after the script: 1,038 errors (crate only; the compiler crate, the language server
and the printer hold 367 more mentions of the type handle and were not touched). By kind:

| errors | kind | mechanical? |
| --- | --- | --- |
| 241 | borrowed data escapes (E0521) | mostly no: they come from the next row |
| 198 | value does not live long enough (E0597) | mostly no: same cause |
| 135 | `self` borrowed mutably twice (E0499) | no: same cause (below) |
| 93 | undeclared or outer-item lifetime (E0261, E0401) | yes: the script's scope tracking misses some blocks |
| 48 | elided lifetime not allowed (E0726) | yes |
| 47 | no such field (E0609) | partly: generated field access on renamed types |
| 53 | lifetime may not live long enough | no |
| 23 + 7 | wrong number of lifetime arguments (E0107) | yes |
| 20 | type does not fulfill the required lifetime (E0477) | no: core containers require `T: 'static` |
| the rest (about 170) | mixed | mixed |

The decisive one is the double mutable borrow. Example: `self.resolve_declared_members(t).declared_members.get()`,
then `self.get_properties_of_type(..)`, fails with "argument requires that `*self` is borrowed for `'static`". The core's
slice and link containers (`ThinSlice`, `ThinSliceCell`, `PSliceCell`, `SliceCell`, `LinkStore`, `PagedLinkStore`,
`alloc_slice`, `alloc_vec`) all require `T: 'static` and hand out `&'static` slices. When a branded type has to live in
one of them, the compiler forces `'c = 'static`, which ties every borrow of the checker to `'static`. The script cannot
fix that from the checker side; the containers have to become lifetime-generic first (about ten types and forty
functions in `ptr.rs` and `linkstore.rs`, mechanical in shape, with the same machine code).

## What the next conversion step is, and how long the whole checker would take

1. **Lifetime-generic core containers** (the slice and link types above, `alloc_slice`/`alloc_vec` on `Cx<'a>`). One
   session; it changes no machine code and can be measured per commit like the core port.
2. **Rerun the codemod**, then finish by hand. With the containers generic, the `'static` cascade (about 600 of the 1,038
   errors) should mostly disappear; what remains is the scope-tracking misses (scriptable, about 150) and real
   judgment calls (escapes into the binder's name resolver, which takes the checker in a `'static` closure;
   diagnostics that outlive the slot and need copying or an explicit lease). My estimate for a compiling, branded
   tsrs_checker: two to four agent sessions after step 1.
3. **The checker pool**: `SlotChecker` owns a `ScratchRegion` and the checker borrows it, which makes the slot
   self-referential; the program-ownership lane's lease (`CheckerHandle<'a>`) is the shape for it.
4. **The other crates** that name checker types (367 mentions in the compiler, the language server and the printer).

So the whole checker is not thousands of hand edits, but it is also not one script run: the script did 4,760 lines,
and the hand work it leaves is gated on the core containers. The step's result is that order of work and the count.

## Cost

The mechanism costs nothing yet because nothing uses it: measured below against the rebased core, with the core
review's fixes. The cost of explicit contexts in the checker itself was measured only in the memory-design test crate
(a context passed as a field load instead of a thread-local lookup: 0.06% more instructions than the thread-local
version on its instantiation kernel, both below today's core). It must be measured again on the converted checker.

Paired on one m8g.4xlarge, 5 alternating pairs per project, release profile, `--singleThreaded`, the commit with the
core review's fixes and this mechanism (`049f52a0`) against the rebased core (`852f2072`):

| project | instruction ratio (median of pairs, range) | peak RSS ratio | output |
| --- | --- | --- | --- |
| webpack | 1.00001 (0.99995..1.00012) | 1.0008 | identical |
| typeorm | 0.99999 (0.99987..1.00004) | 0.9997 | identical |
| t3code-server | 0.99978 (0.99964..1.00003) | 1.0006 | identical |

Gates on `049f52a0`: conformance 13,700 of 13,700 in both checker histories and the scheduling sweep, 86 of 86
regression fixtures, workspace tests, fourslash 4,149 passing, the four targeted Miri jobs CI runs, Clippy with
warnings denied in both pointer formats, the source lint, and tools/compile-fail.mjs.

## Unsafe sites

This step adds one site (`Cx::alloc`: a fresh block of the context's arena, whose lifetime is the borrow of its owner)
and removes none yet: 320 outside operating-system code against 319 for the core port and 338 on the packed base. What
it makes removable once the checker allocates through a context: the four raw dereferences of the thread-local
allocation target (`with_arena`, `with_scratch_arena`, `current_region`, `scratch_contains`), and the scratch escape
convention (`escape_scratch`, `escape_for_diagnostic`, diagnostic routing) that today keeps escaping values out of
freed regions by hand.

## Scratch regions and the safe-pool lane's pools: they compose

The safe-pool lane (`hill-climb/safety-recycle-1129`, notes/mem-safe-recycle.md) replaced raw free lists with a
per-thread, reset-only pool: a block is never freed and never changes type, and the pool hands out only blocks of the
arena that is current, checked by a serial number at run time. A branded scratch region and such a pool compose: the
pool would become a field of the checker typed by the region's lifetime (`Pool<'c, T>`, as in the design test crate),
which turns its run-time arena check into a compile-time one. Neither replaces the other: the pool reuses objects
inside a live region, the region frees them all at once.

## References

Branch hill-climb/safety-core2-1129 (core port rebased onto a0676816, review fixes, `Cx`/`ScratchRegion`);
tools/codemod/brand-checker.mjs; crates/tsrs_core/tests/compile_fail/scratch_*.rs;
crates/tsrs_core/tests/integration/scratch_test.rs; task m_8grgj9zxy; core port m_1atz54ev1; safe-pool lane
m_j536835b4; program-ownership lane m_anqfrf3sx.
