# Certified default mode: run the fast engine, fall back to Go history on a mark (negative result)

Recorded 2026-11-29 at the hill-climb integration tip `6fdd5f14`, on one m8g.4xlarge (16 vCPU Graviton4) for
every number below. Branch `hill-climb/certified-purity-1129`. The driver is opt-in (`TSRS_CERTIFY=seq` or `race`)
and off by default, because the marks it rests on fail in both directions (section 3).

## 1. The idea

Default mode checks on Go's four checkers so that it reproduces typescript-go's check history, and 12 of 16 cores sit
idle. `--fast` uses every core. On most programs both modes print the same bytes. They differ only where tsgo's
output depends on its own history: limits, circularity, and caches filled by whoever asked first. So default mode
could run the fast engine, record a mark whenever a computation could depend on history, print the fast output when
no mark fired, and otherwise check again with Go's history.

## 2. The ceiling holds

All runs used `--noEmit --incremental false --pretty false`. The oracle is typescript@7.1.0-beta (native, default 4
checkers). tsgo's output is itself byte-stable at `--checkers` 1, 16 and 32 on all 20 projects.

On all 19 catalog projects plus lobehub, tsrs default with no flag equals tsgo byte for byte, stdout and exit code.
So do default at `--checkers` 1, 4, 16 and 32, `--fast` three times, and `--fast --checkers` 1, 4, 16 and 32. Not one
of the 220 cells differs.

With a perfect mark, measured through the real driver (`TSRS_PURITY_IGNORE` set to every class), paired against the
tip's default mode over 5 rounds with the arm order rotated each round:

| project | tip default s | certified s | speedup | peak tree RSS vs tip |
| --- | --- | --- | --- | --- |
| t3code-server | 3.55 | 1.70 | 2.10x | -16% |
| mikro-orm | 2.72 | 0.81 | 3.34x | -4% |
| vscode | 3.90 | 1.14 | 3.44x | -16% |
| lobehub | 11.38 | 5.61 | 2.03x | +46% (flagged) |

Geometric mean 2.64x on the four public scored projects. The private monorepo was not staged on this box.

## 3. The marks fail both ways

`tsrs_checker::purity` counts 12 classes: instantiation depth or count, Go's instantiation count that tsrs drops after
nested checks, TS2590, relation overflow, flow depth, resolution cycle, base-constraint cut, base-type cycle, variance
recursion, a type-id order that decided a deeply-nested test, a deeply-nested cut, and a merged interface whose checks
report in another file's history.

- **Too coarse.** Every project fires at least one class, although all 20 outputs are equal: the type-id order fires
  on all 20, variance recursion on 18, deeply-nested cuts on 17 and base-constraint cuts on 14. On mikro-orm: 63,626
  base-constraint cuts, 163,693 depth tests decided by type-id order, 14,983 deeply-nested cuts and 385 resolution
  cycles. Even date-fns fires.
  Cuts, cycles and depth tests are routine in real code, and the same cut happens in every history. A run-level "a
  mark fired" certifies 0 of 20.
- **Unsound.** The TanStack-router reduction (determinism-base-constraint-depth.md, `files: [a.ts, b.ts]`) is a
  hole. Go history checks `a.ts` first, so the base-constraint chain is requested from the top, cut, and reports
  TS2339 in `b.ts`. The fast engine at `--checkers` 1, 2 and 4 checks in another order, never reaches the cut, prints
  nothing, and fires no limit mark. A mark raised by the fast run shows that the fast run met no limit. It cannot
  show that Go's run would not meet one.

The rest of the adversarial sweep found no hole. It covered the 86 `testdata/regressions` fixtures and 6 reductions
from notes/, each run under Go history at 1 and 4 checkers and under `--fast` at 1, 2, 4 and 8 checkers and six seeded
assignments. Every other output difference was marked: the base-type cycle fixture, the first-creation recursion
identity reduction, and the instantiation-count reductions in both file orders.

## 4. Fallback shapes, measured with the stand-in marks (every project falls back)

| project | sequential | racing | racing, certified | peak tree RSS: seq / race / race certified |
| --- | --- | --- | --- | --- |
| t3code-server | 0.68x | 0.94x | 1.98x | 0% / +89% / +56% |
| mikro-orm | 0.77x | 0.95x | 2.72x | 0% / +84% / +30% |
| vscode | 0.78x | 0.91x | 2.50x | 0% / +79% / +47% |
| lobehub | 0.67x | 0.95x | 1.83x | +46% / +122% / +97% |

- **Sequential** `exec`s the Go-history command after the fast check. The process image is replaced, so peak RSS is
  the larger of the two checks (no cost on three projects, +46% on lobehub, whose `--fast` peak is the larger one).
  A marked program pays both checks: 0.67-0.78x.
- **Racing** starts the Go-history check as a child process at once and leaves it 4 cores; the fast engine gets 12. A
  marked program finishes about with the Go check, 5-9% slower than today from the contention. A certified program
  is 12-24% slower than sequential certified. Peak RSS is the sum of both processes: +30% to +122%. Both shapes break
  a gate on marked programs (sequential on time, racing on time and RSS), so the mark's false-positive rate decides
  everything.

## 5. What would have to change

Limit classes would have to be potential marks, a property of the program and not of the run. That means a cached
result carries its height or cold cost: base-constraint height (A1 in the determinism census), instantiation height
(A2), instantiation count as if computed cold (B2), and flow walk length (B3). The mark then fires only when some
request could cross the limit from some entry (stack depth plus stored height at or over the limit), not whenever a
cut happens. The relation budget must stop depending on how full the cache is (B1). This is the inner-first,
warm-semantics work of the det-limit-marks lane. Even then, the mikro-orm and lobehub counts suggest that deep
constraint chains are common. Count potential crossings per project before building on it.

Class by class from the census: resolution cycles and base-type cycles exist in a program whatever the order, so an
existence mark is sound but fires often. The cycle's entry point and which reader gets `any` (the sequelize TS7022)
need canonical cycle entry, not a mark. Variance recursion already restarts at the smallest symbol; it is
history-dependent only through symbol-id ties.

## 6. Mechanisms added (all opt-in or inert by default)

- `tsrs_checker::purity`: 12 process-wide atomic counters, touched only when an event fires. Plus
  `Checker::go_instantiation_carry`, a shadow of Go's instantiation count across nested checks.
- `System::hold_output` and `System::release_output`: `OsSys` buffers stdout during a certified check.
- `tsrs_execute::certified`: eligibility, sequential `exec` fallback, and a racing child process with reserved
  cores (`tsrs_compiler::reserve_cores`).
- `--checkers N` in certified mode runs the fast engine at N checkers, and the fallback runs Go history at N.
  `--checkerAssignment go` (any named assignment), an explicit `--fast` (true or false), `--singleThreaded`,
  incremental, watch, build, emit, `--diagnostics`/`--extendedDiagnostics` and `--generateTrace` are not eligible
  and keep today's path.

## Reproduce

```sh
cargo build --release -p tsrs_cli
# perfect mark (ceiling) / stand-in marks / racing:
TSRS_CERTIFY=seq TSRS_PURITY_IGNORE=<all classes> target/release/tsrs -p <project> --noEmit --incremental false --pretty false
TSRS_CERTIFY=seq  TSRS_CERTIFY_REPORT=1 target/release/tsrs -p <project> --noEmit --incremental false --pretty false
TSRS_CERTIFY=race TSRS_CERTIFY_REPORT=1 target/release/tsrs -p <project> --noEmit --incremental false --pretty false
```

The box scripts are in [data/certified-purity](data/certified-purity/): capture.mjs (the step-0 cells), census.sh
(mark counts), adversarial.sh with the reductions in redux/ (soundness sweep), and measure.mjs with analyze.mjs (paired
wall, instructions and process-tree RSS). They assume the bench box layout (`~/src/tsrs/bench/.work`, the scorer
catalog at `~/bench-tools`).

## 7. Cost when off

The branch default leaves certification off. Paired against the tip over 5 rounds, it prints the same bytes and the
wall is unchanged (t3code-server 1.00x, mikro-orm 0.98x, vscode 1.01x). Single-threaded instructions rise +0.26%
(t3code-server) and +0.38% (mikro-orm), from counting the mark classes that fire often (the type-id order and the
`matching` count in the deeply-nested loops). A sound mark would replace these counters.
