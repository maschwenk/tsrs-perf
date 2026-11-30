# safety-brand-checker: branding the checker with its allocation lifetime

Progress on tsrs#646 (sound lifetimes, avoidable unsafe, memory leaks). Campaign run-20261129, lane safety-brand.
It follows notes/safety-scratch-region.md, which measured how far the change spreads and found the blocker: the core's
slice and link containers required values that live forever.

## In plain words

Step 1 (branch `hill-climb/safety-brand-1129`) made the core's containers take the lifetime of the region they point
into, at no cost. Step 2 (branch `hill-climb/safety-brand-wip-1129`) runs a script over the checker that gives every
checker type holding a checker-allocated value the checker's lifetime `'c`, and routes the checker's allocations
through its context `cx`. The checker does not compile yet. This note records what the script does, what is left, and
each judgment call, so the conversion can be rerun on newer upstream code and finished.

## Step 1: lifetime-generic core containers

`ThinSlice`, `ThinSliceCell`, `OptionThinSliceCell`, `SliceCell`, `OptionSliceCell` (and `PSliceCell`, which names one
of the last two), `PChunk`, `PEither`, `RefEither`, `LinkStore` and `PagedLinkStore` each became `...In<'a, ..>`. The
old names are aliases for `'static`, so other crates compile unchanged. Readers are generic over the lifetime.
Allocating constructors stay on the alias (the thread's arena, the same code as before) and gain a form that takes a
region's context: `ThinSliceIn::new_in`, `ThinSliceCellIn::new_in`/`set_in`, `OptionThinSliceCellIn::set_in`,
`PChunkIn::new_default_in`, `LinkStoreIn::get_in`, `PagedLinkStoreIn::get_in`, `Headed::alloc_in`; `Cx` gains
`alloc_vec` and `alloc_str`.

One choice: a slice of 2^16 elements or more keeps a record of the slice itself, which `new` used to put in the
thread's arena. A context-free generic `new` would have had to put it on the heap and leak it, so the long form
stays on `new` (thread arena) and `new_in` (the context's arena), and no heap record is leaked.

Paired on one m8g.4xlarge, 5 alternating pairs, release, `--singleThreaded`, step 1 (`37040e0f`) against `b05218da`:

| project | instruction ratio (median of pairs, range) | peak RSS ratio | output |
| --- | --- | --- | --- |
| webpack | 0.99997 (0.99989..1.00043) | 0.9984 | identical |
| typeorm | 1.00002 (0.99997..1.00008) | 0.9963 | identical |
| t3code-server | 1.00000 (0.99994..1.00066) | 1.0006 | identical |

Unsafe sites outside operating-system code: 320, as on `b05218da`; the renamed rows keep their verdicts.

## Step 2: the script

`tools/codemod/brand-checker.mjs` with `tools/codemod/links-pass.mjs` (run with `tools/codemod/brand-checker.sh`).
Text-level rules, no parser. What it does, in order:

1. **The checker's own link stores** (links.rs: `LinkStore`, `KeyedLinkStore`, `IdLinkStore`, `InlineIdStore`,
   `NodeLinkStore`, `NodeValueLinkStore`, `SymbolArenaLinkStore`) get step 1's treatment: `XIn<'c, ..>` with the old
   name as a `'static` alias, `get(key)` becomes `get_in(cx, key)`, value chunks and value arrays are allocated through
   `cx`. Allocations that hold no value (`IdGroup` and its dense table) stay in the thread's arena.
2. **Which types are branded.** A type is branded if it holds a handle, slice or reference to a checker type
   (`P<X>`, `&'static [X]`, `ThinSlice<X>`, ...), or holds a branded type (fixpoint). A record of numbers and flags is
   not branded, but a handle to it is: `P<Type>` becomes `Ptr<'c, Type>`. (This is a choice; see below.)
3. **Renaming.** A branded `X` becomes `XIn<'c, ..>` with `pub type X = XIn<'static, ..>` after it, so the compiler,
   the language server and the printer keep compiling with `'c = 'static`. Inside the checker every mention is
   renamed. Type positions get `'c`; expression positions (`XIn { .. }`, `XIn::f(..)`) are left to inference. Enum
   variants, bitflags constants and macro tags that share a type's name are left alone.
4. **Lifetimes declared.** `impl` headers naming a branded type declare `'c`; free functions (and functions nested in
   methods) whose signature names `'c` declare it; `&'static` references to branded data become `&'c`; the core's
   containers holding branded data become their `In` forms.
5. **Allocation through the context.** `P::new`, `alloc_vec`, `alloc_slice` and `alloc_str` become `c.cx.alloc..`
   in functions that take the checker as `c`, `self.cx.alloc..` in the checker's methods, and `cx.alloc..` where a
   local context exists. Link-store `get` calls on the checker's fields take `self.cx` or `c.cx`.
6. **The checker's context.** `CheckerIn<'c>` gets a field `cx: Cx<'c>`. `new_checker` and `Checker::fork` keep the old
   names (`'c = 'static`) and take `Cx::current()`.

## Judgment calls

Each one records the choice and why. Calls marked **(Max)** are decisions for the maintainer; the script takes the
option that keeps behavior identical and the note says what the other option would be.

1. **Where a checker built today gets its context (Max).** `new_checker` and `Checker::fork` build a
   `CheckerIn<'static>` with `Cx::current()`: the arena `P::new` would use at that point (an entered region, else the
   thread's arena), under the same contract as `P::new` today (the region outlives what is allocated in it). Behavior
   differs from today only for a checker that allocates while a different region is entered than at its
   construction. The end state is a checker borrowing its slot's `ScratchRegion` (`CheckerIn<'slot>`), which needs the
   pool's lease (program-ownership lane) and touches the compiler crate; not done here.
2. **The type header is not branded; handles to it are.** `Type` holds numbers, flags and a packed word that names a
   symbol or alias. Branding the header would put `'c` on every `&Type`; branding the handle (`Ptr<'c, Type>`) is what
   the borrow checker needs to reject a type that outlives its region. The payload accessors (`as_literal_type` and
   the other `as_*`) then take `'c` from their caller, which is what they do today with `'static`: no weaker, and no
   stronger until the accessors take the handle.
3. **Recycling and freeing.** `P::new_recycled`, `alloc_slice_recycled` and `free!` keep their `'static` forms; the
   script leaves them, and each one forces `'c = 'static` where it is called. The safe-pool lane
   (`hill-climb/safety-recycle-1129`) replaces raw free lists with a per-thread reset-only pool, and deletes these
   sites on its branch; composing with it removes this cause. Behavior-identical option until then: a `Ptr<'a, T>`
   form of `free!` with the same contract.
4. **Scratch allocation (`P::new_scratch`, `alloc_*_scratch`, `P::new_in(scratch, ..)`).** Left as they are: with a
   branded checker these become allocations through the slot's scratch context, which exists only after call 1's end
   state.
5. **The binder's name resolver** takes the checker in a `'static` closure/generic (`NameResolver::<Checker>`); with a
   branded checker it must take `CheckerIn<'c>`. That is a change to the binder crate's resolver signature (generic
   over the lifetime), outside this lane's crates.
6. **Diagnostics and strings that outlive the region.** `alloc_str` results stored in diagnostics or AST-lifetime data
   must stay in the process arena (they outlive any scratch region). The script routes `alloc_str` through the
   context; where the compiler then reports an escape, the hand fix is to allocate that string with the alias form
   (process arena), which is today's behavior.

## Where it stopped (11:07 UTC, stopped by the parent for account budget)

The tree on this branch is the script's output plus `tools/codemod/brand-checker-hand.mjs` (four hand fixes). It does
not compile: 22 errors in tsrs_checker, of these kinds:

- 9 from one script bug: the boxed-closure rule writes `TypeIn<'c + 'c>` inside a return type (mapper.rs, checker_09.rs).
  Fix the rule's return-type pattern; these disappear.
- 2 link-store `get` calls the script missed (`self.value_symbol_links.get` in jsx.rs, a method of a non-checker impl).
- 5 in the emit resolver: link stores read through `self.links` with the checker's context; needs the resolver's links
  to carry `'c` (one field type) or a context of its own.
- 1 design question: `Type`'s packed word holds either an AST symbol (`'static`) or a checker alias record (`'c`) in one
  `PEither`, which has one lifetime, so reading the symbol back gives `Ptr<'c, Symbol>` where callers want `P<Symbol>`.
  Options: a two-lifetime packed either in the core, or store the symbol inside the alias record always.
- 2 boundary (AST): synthetic expressions keep the checker's type in the AST as `dyn Any` (`'static`).
- 2 boundary (AST): the node visitor hooks (`VisitNodeHook`, `VisitFn`) are `'static` closures.
- 1 in `new_node_builder_impl` (invariance through a field still typed `'static`).

Outside the checker, this branch also changes tsrs_binder (resolvers no longer require a `'static` host; the lazily
made name resolver is boxed), and one line each in tsrs_declarations and tsrs_transformers (`SymbolTracker<'static>`).
Those are decisions for Max. Unverified: no crate other than tsrs_checker was compiled against this tree, and no
measurement or gate ran on step 2.

## Completion (branch `hill-climb/safety-brand-1130`)

All 22 remaining compile errors in `tsrs_checker`, the checker integration tests, clippy warnings, and a multi-threaded
arena race uncovered by conformance are resolved:

- **Boxed-closure regex (9 errors):** fixed `tools/codemod/brand-checker.mjs` to match balanced angle brackets in closure return types.
- **Missed link-store `get` calls (2 errors):** replaced the scalar function-context tracker in `brand-checker.mjs` with a stack so nested `fn`s do not wipe out the enclosing method's `self.cx`.
- **Emit resolver link stores (5 + 1 errors):** branded `EmitResolverLinks` (`EmitResolverLinksIn<'c>`) so its `tsrs_core::LinkStoreIn<'c, ..>` fields match `c.cx`, and captured `let cx = c.cx;` in `has_visible_declarations`'s closure.
- **Design question (`TypeSymbolWordIn`):** gave `tsrs_core::packed::PEitherIn<'a, 'b, A, B>` two lifetime parameters (with `pub type PEither<A, B> = PEitherIn<'static, 'static, A, B>`), zero runtime cost and zero new `unsafe`, so `TypeSymbolWordIn<'c> = PEitherIn<'static, 'c, Symbol, TypeSymbolAliasIn<'c>>` hands back `Option<P<Symbol>>` directly.
- **AST `SyntheticExpression` boundary (2 errors):** kept `tsrs_ast` unchanged; `CheckerIn<'c>` stores synthetic expression types in a checker-owned `RefCell<Vec<Ptr<'c, TypeIn<'c>>>>` and puts a `'static` `SyntheticTypeId(usize)` into `SyntheticExpression.type_`.
- **AST `NodeVisitor` boundary (3 errors):** made `NodeVisitorIn<'a>`, `VisitFnIn<'a>`, `Visit*HookIn<'a>`, and `NodeVisitorHooksIn<'a>` lifetime-generic in `tsrs_ast` (updating `tools/gen-ast/gen-ast.ts` and `generated.rs`), keeping `'static` aliases so other crates need no changes.
- **Cross-thread `Cx::current()` fix:** conformance uncovered concurrent allocation into the creating thread's `!Sync` thread-local arena when a `Checker` without a region moves across threads (`CheckerSlot`, `PooledChecker`). `Cx<'a>` now stores `arena: Option<&'a Arena>` (still 8 bytes via niche optimization): `Some(&arena)` for `ScratchRegion::cx` and `None` for `Cx::current()`, resolving the current thread's active arena dynamically via `with_arena`.
- **Reproducibility and lint:** `git checkout <prereq> -- crates/tsrs_checker/src && tools/codemod/brand-checker.sh` reproduces `crates/tsrs_checker/src` byte-for-byte.

### Verification

- `cargo check --workspace --all-targets`: pass (0 errors).
- `cargo clippy --locked --all-targets --config 'build.warnings="deny"'` (compressed and `--features tsrs_core/plain-ptrs`): pass (0 errors, 0 warnings).
- `cargo fmt --all -- --check`: pass.
- `node tools/lint/source.mjs --self-test && node tools/lint/source.mjs && node tools/check-scripts.mjs`: pass; 428 total unsafe sites (330 non-boundary) before and after, with verdicts preserved on renamed rows.
- Conformance (`tsrs_determinism conformance`): 38/38 runs pass, 0 failed (13,700 errors / 12,998 types / 12,998 symbols / 13,626 js pass; 0 fail, 0 crash).
- Regressions (`tools/regressions.sh`): 86 passed, 0 failed.
- Workspace tests (`cargo test --profile ci --locked --config 'build.warnings="deny"'`): all 35 suites pass (1,583 passed, 0 failed, 4 ignored).
- Fourslash (`.github/scripts/go-fourslash-gate.sh` + `test_*.mjs`): 4,149 passed, 0 failed, 413 skipped (and 6/6 gate script tests).
- Miri (all 4 jobs from `.github/workflows/miri.yml` on `nightly-2026-10-04`): pass (9, 15, 5, 15 passed + protected-borrow UB negative check).

