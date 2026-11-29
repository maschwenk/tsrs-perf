# Program ownership: owned programs, reference-counted shared data, checker leases (hill-climb 2026-11-29)

## What was found

A compiled program no longer has to be handed out as if it lived forever. A new owner type lends the program out
only as a borrow, and dropping the owner frees it; the compiler checks that no borrow, and no checker taken from the
program, outlives the owner. The data that successive versions of a program share is now freed by reference count
instead of by hand. Together this removed 12 `unsafe` sites and added 3, so the campaign's count of `unsafe` sites
outside the operating-system boundary fell from 356 to 347, at no measurable cost in instructions (a difference of
0.001% on one project) or memory.

The second finding matters more for the campaign's plan: giving programs and checkers a real lifetime does not spread
through thousands of signatures. The compiler crate needed six edits once the program stopped demanding to be
"forever" from its callers, and the other crates show tens of errors each, not thousands. The language server, which
frees programs while it runs, is the next and largest step; it is not done yet, and its free stays `unsafe`.


Safety lane "owners" of run-20261129. Goal: the ownership class of `unsafe` (41 scorer sites at the integration tip
6fdd5f14) down by root cause, with the program lifecycle sound by construction where programs are freed.

## Lifecycle map (before)

- `new_program` / `reuse_program` leaked a `Box<Program>` and returned `&'static Program`. The program owns its
  checker pool; every checker stores `&'static dyn Program`; `CheckerHandle` held a `MutexGuard<'static>` on a leaked
  slot slice. Program, pool, checkers and handles are one graph glued by `'static`.
- The processed-file data (`ProcessedFiles`) and the project reference file mapper (with its loader and dts-faking
  resolution hosts) are shared by every program `reuse_program` derives from a full build. They were leaked and
  freed by hand: `SharedProgramData::free` (an address pair moved into a region hook or kept by watch mode), or
  `free_unshared_program` for one-shot programs, or `FreeMapperOnUnwind` when loading panicked.
- Freed by: the language server (`ProgramOwner::drop` in tsrs_project, the owner held by `Arc` from every `Project`
  clone; shared data in the base region's `on_free`), watch (`Watcher::install_program`, on the free queue), `tsc -b`
  watch (`BuildTask::replace_watch_program`), batch `tsc -b` and API builds (`free_built_program`,
  `build_or_clean_project`), API transpile, the lint engine, incremental (`drop_replaced` / `free_replaced`). The batch
  CLI never frees: there `&'static` is true.
- Safe getters that return `&'static Program` from reclaimable storage: `Project::get_program`, the `pub` field
  `Project::program`, `LanguageService::get_program`, `Session::get_program` (API), `incremental::Program::get_program`.

## How far a program borrow spreads (measured, box `cargo check`)

- Giving `Checker` a program lifetime (`Checker<'p>`, codemod of 157 impl headers): 122 errors in tsrs_checker, 96 of
  them two closure-generality errors repeated, 15 escapes, 5 struct fields. The checker's program-derived results are
  already typed `'static` (P handles), so they do not fight the lifetime.
- One crate at a time no longer naming `&'static Program` (first pass; struct-field errors hide later ones):
  tsrs_project 19 replacements, 15 errors; tsrs_ls 89, 8; tsrs_api 18, 12; tsrs_lint 4, 3; tsrs_execute 10, 12;
  tsrs_incremental 25, 18. `CheckerHandle` is named 48 times in 9 files.
- Program's own `&'static self` methods (24) became `&self` with 6 call sites switched to `this()`: tsrs_compiler
  compiled after 5 errors. The lint engine then needed 4 edits (its `RuleContext<'a>` already had a lifetime).

So the borrow does not reach thousands of signatures. The root was Program asking for `'static` from its callers to
give it to its own parts.

## What changed

- `OwnedProgram` (tsrs_compiler): owns a program; `get`/`Deref` lend `&Program`; `leak` gives it up for good (batch);
  `Drop` frees it. `new_owned_program`, `OwnedProgram::update_program` and `Program::reuse_program_owned` return owners;
  `new_program`, `update_program` and `reuse_program` are their leaked forms, unchanged for the batch CLI, watch and
  `tsc -b`.
- `Program::this()` (private to the crate, one `unsafe`): the program as `'static` for what it owns (its pool and
  checkers, the emit host of a joined emit). Public methods take `&self`.
- `CheckerHandle<'a>`: a lease on the pool (and so the program) it came from. Elided in signatures; the API's
  `Setup` names `CheckerHandle<'static>` because the language server's getter still gives `'static`.
- `ProcessedFiles` is held by `Arc`, and it owns the mapper through `MapperOwner` (one `unsafe` in its `Drop`).
  `SharedProgramData` is a safe `Arc` clone; nothing frees shared data by hand any more.
- `free_unshared_program` is gone (its callers call `free_program`: the shared data now goes with its last holder).
- Lint and API transpile hold `OwnedProgram`.
- Compile-fail evidence: `crates/tsrs_compiler/tests/compile_fail/*.rs`, run by `node tools/compile-fail.mjs`: using a
  borrowed program after dropping its owner (E0505), returning it as `&'static` (E0515), keeping a checker lease past
  the owner (E0505), and a control that compiles.

## Sites removed (scorer, lexical, against 6fdd5f14)

`unsafe_sites_non_boundary` 356 -> 347 (12 removed, 3 added), `unsafe_sites_total` 471 -> 462; unsafe-enclosed tokens
9,080 -> 9,015.

| site removed | obligation it carried | how the new code discharges it |
| --- | --- | --- |
| `SharedProgramData::free` (fn) | every program sharing the data is freed, and nothing else refers to it | the data is an `Arc<ProcessedFiles>`: each program and each `SharedProgramData` holds a count, so it is freed exactly when the last holder goes |
| `SharedProgramData::free` block (mapper) | the mapper came from `Box::leak` and nothing refers to it | moved to `MapperOwner::drop` (one block, counted as added), which runs when the last `Arc<ProcessedFiles>` drops; every holder of a mapper reference is a program holding that `Arc`, or the loader (dropped first, see below) |
| `SharedProgramData::free` block (processed) | `processed` came from `Box::leak` and nothing refers to it | `Arc` drop; no raw pointer |
| `free_unshared_program` (fn and 2 blocks) | `free_program`'s contract, plus no other program shares the data | deleted: callers call `free_program`; the shared data needs no contract (refcount) |
| `FreeMapperOnUnwind::drop` block | loading unwound, so no program owns the mapper | the loader creates the `MapperOwner` at once, as a local declared before the resolver and loader (dropped after them); on success it moves into the processed files, on unwind the local drops it |
| `ProgramOwner::new` block (tsrs_project memregions) | `base` is freed after the last program owner freed its program | the region hook drops an `Arc` clone; the data also lives while any program holds it |
| `Watcher::install_program` block (shared free) | programs sharing the data were freed first, in order | `drop(shared)`: frees only if it is the last holder, still before the regions are dropped |
| `BuildTask::replace_watch_program` block (shared free) | as above | as above |
| `ProgramOwner::drop` block (tsrs_lint) | the program is used once, unshared, no checker handle held | the owner is an `OwnedProgram`: the rules borrow it (`RuleContext<'a>::program: &'a Program`), checker handles are leases, so the borrow checker ends every use before the drop |
| `transpile_in_current_region` block (tsrs_api) | nothing derived from the program is used after the free | `OwnedProgram`, dropped after the last borrow; diagnostics live in the caller's region, not the program |
| `deferred_binding_uses_program_regions` block (test) | as transpile | `new_owned_program` and `drop` |

Added (counted): `Program::this` (the one place the program gives itself `'static`; contract: every `Program` is
boxed by `OwnedProgram::new` before a method runs, and freed only by its owner, which first drops the pool and
checkers that keep the reference), `OwnedProgram::drop` (calls `free_program`; contract: every reference borrows the
owner, or is the program's own), `MapperOwner::drop`.

## What remains, and why

- The language server still frees through `unsafe { free_program }` in `ProgramOwner::drop`, and still exposes
  `Project::get_program() -> Option<&'static Program>` and `pub program`. Converting it is the E1 work above
  (tsrs_project, tsrs_ls, tsrs_api): `Project` holds an `OwnedProgram` behind its `Arc<ProgramOwner>` and lends
  `&Program`; the LS functions take `&Program` (89 mechanical replacements) and `LanguageService` gets a lifetime.
  Not done in this time box; until then the free there stays `unsafe`, honestly.
- Watch, `tsc -b` and incremental keep `free_program` and `free_replaced`: `incremental::Program` is an arena value
  holding `&'static CompilerProgram`, and the watch loop frees on a queue after the next program was made.
- `CreateCheckerPool` hands the factory `&'static Program`: a public safe path to the `'static`. The language server's
  pool keeps it for its checkers, which the program owns. Making the factory sound needs the pool outside the program
  or an `unsafe` registration.
- `free_project_reference_file_mapper` (fn and 4 blocks): the mapper's dts-faking host refers back to the mapper, and
  the loader needs `&'static` hosts for `ResolverOptions<'static>`; an owned mapper needs the file loader's resolver to
  borrow it.
- `run_work_group`'s lifetime transmute (thread reuse), `PoolState::drop` (leaked slot slice so guards are
  `'static`), the API orchestrator's `free_api_orchestrator` (orchestrator and host refer to each other by
  `'static`), `ExtraSlot::drop` (packed-word lane), `assume_static` in the auto-import registry.
- Not discharged anywhere by this change: P handles into regions that a program's drop frees (checker regions with
  `checker_regions`, the program's own region). That is the region lifetime (design A in tsrs_core), not program
  ownership.

## Measurements

All on one rented machine (an AWS m8g.4xlarge), comparing release builds of the integration branch before and after
this change, alternating, three pairs:

- Instructions, single-threaded check of the vite package: 2,926,483,960 after against 2,926,501,927 before, a
  difference of 0.001%, well inside noise.
- Peak memory, default mode on the same project: 126 to 133 MB after against 131 to 134 MB before; no growth.
- The 86 regression fixtures pass. Clippy with warnings denied and the repository's source lint pass.
- The four compile-fail fixtures behave as stated: three are rejected with the expected error, the control compiles.
- Integration tests: the compiler, lint and execute crates pass except one test that fails the same way on the
  baseline (a missing file on the test machine); the language-server crate fails the same 8 tests on the baseline
  and after (missing test data). The project, API and incremental crates were not reached in that run, and the
  conformance and fourslash suites were not run in this time box.

References: lane safety-owners, forum task m_anqfrf3sx; branch hill-climb/safety-owners-1129; integration tip
6fdd5f14; scorer components/unsafe.mjs --lexical-only.
