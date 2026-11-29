# --fast: checker state that outlives a file depends only on its key (the cheap half)

**Status:** branch `hill-climb/det-keyed-state-1129` (fork), on top of 6fdd5f14. Canonical history (`--fast`) only;
`compat::go_compatible_history()` keeps every Go behaviour below, so default mode stays byte-identical to tsgo.

The principle, from the run-20261129 variance census: anything a checker keeps across a file boundary must depend
only on its cache key. Then a diagnostic depends on its file and the program, never on which files the same checker
checked before, and work stealing, checker counts and CPU caps cannot change the output. The census proposed seven
changes; this note covers the five it expected to cost nothing. What landed, what did not, and why:

| census item | result |
| --- | --- |
| 1. #1119 race (split declaration file drops TS2430) | **already in the baseline.** Fix 7ae7eee9 landed upstream as #1126 (3495e4d0, an ancestor of a43e95ed); cherry-picking it is empty. |
| 2. `flow_analysis_disabled` leaks across files (E1) | **fixed.** Reproduced, fixture added. |
| 3. relation budget depends on the relation cache's size (B1) | **fixed** by construction; no instance observed. |
| 6. recursion identity from the flags of a reference's first creation (A4, rxjs) | **rejected.** Fixes rxjs, but makes t3code-server vary at 32 checkers. |
| 7. race-assigned symbol ids break sort ties (C2) | **not a cause in practice; skipped.** The tie is never reached (below). |

## E1: a flow depth limit turned flow analysis off for the next files

`get_type_at_flow_node` sets `flow_analysis_disabled` when a walk reaches `FLOW_DEPTH_LIMIT` (TS2563), and
`check_block` restores it only at the end of a function or module block. A top-level limit is in a source file, which
is neither, so Go leaves it set, and every file its checker checks afterwards gets the error type from each flow
query: narrowing-dependent errors disappear (and spurious ones can appear). Which file follows is a scheduling
decision.

Fixture `testdata/regressions/flow-limit-does-not-leak-into-next-file`: `big.ts` (an evolving array assigned 2,001
times at top level) then `next.ts` (a `typeof` narrowing whose branch assigns a `string` to a `number`).

| a43e95ed | `--singleThreaded` | `--checkers 3` |
| --- | --- | --- |
| `--fast` | TS2563 only (next.ts's TS2322 lost) | TS2563 + TS2322 |
| default (Go history) | TS2563 only | TS2563 + TS2322 |

Fix: `reset_flow_analysis_for_file` clears the flag at the start of `check_source_file` and `check_source_file_piece`
in canonical history. Afterwards every `--fast` cell prints both errors; default mode is unchanged (tsgo's quirk). The
#1125 exemption for default-library computed names stays: it covers lazy resolution inside the file that hit the
limit, which the reset does not touch.

Not covered: a limit hit while lazily resolving a function in another file sets the flag for the rest of the current
file (as in Go). That depends on whether the other function was resolved before, so it is still history-dependent;
the census's taint counter (item 4) is the place for it.

## B1: the relation budget

`check_type_related_to_ex` gave each top-level comparison `(16M - relation.size()) / 8` steps, so whether a
comparison overflows (TS2859) depended on how full this checker's relation cache was. In canonical history the
budget is now the empty-cache value (2M). No instance was observed (none in the catalog, the census found none);
the change removes the dependence by construction at no cost (one relaxed load per top-level comparison, instead of
the size read). The rest of B1 stays: cached relation results are free, so the steps a comparison spends still
depend on what was cached; making that canonical is the census's item 4/5 class.

## A4: recursion identity from the first creation's flags (rejected)

`create_type_reference_ex` interns references, and the first request's flags stay with the interned type. A
reference resolved from an annotation gets `ObjectFlagsFromTypeNode`, which `get_recursion_identity_from_target`
uses to give it its own identity instead of its symbol's, so `is_deeply_nested_type` counts it or not depending on
whether some earlier file on this checker wrote that reference in an annotation. The elaboration then stops a level
earlier or later (notes/determinism-type-reference-from-type-node.md, notes/open-history-dependence.md section 3).

Tried: in canonical history, drop `FromTypeNode` on the intern-miss path of `create_type_reference_ex` (the flag
is read only by the recursion identity), so every reference gets the identity Go gives one first created by
instantiation. Zero hot-path cost.

- The 3-file reduction: a43e95ed `--fast --singleThreaded` prints `The types returned by 'buf().buf().grp'`,
  `--checkers 3` prints `'buf().grp'`; with the change both print `'buf().grp'`.
- rxjs `54796b38a57e` `packages/rxjs/tsconfig.json` (22,030 errors) under `--fast` at 1, 2, 4, 8 and 16
  checkers plus `random:1..3` at 2 and 4: a43e95ed prints **10 different outputs in 11 cells**, the change prints
  **one** (same error headers, only elaboration text differs).
- But t3code-server at `--fast --checkers 32`, unseeded: a43e95ed prints the same 6 errors in 24 of 24 runs; with
  the change, 17 of 20 runs add a TS2375 at `registration.test.ts(67,3)` (`Effect<void, unknown, unknown>` vs
  `Effect<void, unknown, Scope>`) and 3 do not. A build with only this change reverted is stable again (16 of 16).

So the flag also hides an order dependence: once annotation references share their symbol's identity, they count
towards `is_deeply_nested_type`, whose count keeps only stack entries with increasing type ids, and type ids are
per-checker creation order. Dropping the flag trades rxjs's dependence for one on t3code (a header, not just text).
A canonical A4 needs the deeply-nested count to stop depending on type ids too, or an identity that is a function of
the program (whether any annotation in the program writes the reference), which is not free. Neither is in this
change set.

## C2: symbol-id tie-breaks (skipped, with evidence)

`compare_symbols_worker` and `sort_symbols_by_key` fall back to symbol ids only for two symbols with no declaration
and the same name. A probe (branch `probe/det-keyed-symid-1129`, not for merge) printed every time either fallback
ran. Across all 88 `testdata/regressions` cases at the time (86 plus two this lane added) at 4 checkers and mikro-orm, xstate, date-fns, drizzle-orm, typeorm
and t3code-server at 8 checkers under `--fast`, it ran **zero** times. Symbols without declarations are almost all
transient, created by one checker, whose thread takes ids from its own block in creation order, so the race the
census describes needs a bound declaration-less symbol shared across threads. Bind-time ids would also break the
dense id ranges the link stores rely on (c2d1cb19), so the change is not free either. Revisit only if a matrix cell
is traced to an id tie.

## Gates and cost

See the lane's forum task (m_7gbpke056) for the numbers: conformance in both histories, the regression sweep, the
determinism regressions, the repeated-run matrix and paired single-threaded instructions.
