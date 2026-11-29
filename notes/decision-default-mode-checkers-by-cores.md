# decision-default-mode-checkers-by-cores: what default mode gains, and what it stops matching, if it sizes its checker count from the machine

Decision prototype for Max, 2026-11-29 (hill-climb run-20261129, lane default-cores, branch
`hill-climb/default-cores-1129` @ `fed6d11b`). Not on the integration branch: it changes what "identical to tsgo"
means, which is a product decision, not a measurement.

## The question

Default mode uses Go's constant 4 checkers and replays Go's checker histories, so it prints exactly what `tsgo`
prints with no flag. With `--checkers N` it prints exactly what `tsgo --checkers N` prints. The prototype makes
default mode choose N from the machine (`available_parallelism`, which honours `taskset` and a cgroup quota),
keeping Go's assignment and history for that N. Its output then equals `tsgo --checkers N`, not plain `tsgo`,
whenever TypeScript's own diagnostics depend on the checker count (notes/open-history-dependence.md).

Two rules, both with the existing small-program floor of `default_checker_count` (one checker per 32 type-checked
files beyond 4, so tiny programs keep 4), and both keeping 4 on machines with 4 cores or fewer:

- **cores**: `clamp(cores, 4, 32)`, 16 on a 16-vCPU box.
- **half**: `clamp(cores / 2, 4, 32)`, the older pre-0.20 default (notes/perf-default-checkers-small-machines.md), 8 here.

`--checkers` and `--fast` are unchanged. The prototype reads `TSRS_DEFAULT_MODE_CHECKERS=go|half|cores` (default
`cores`) only so one binary could time all three rules.

## Speed and memory (m8g.4xlarge, 16 vCPU, paired ABBA against the integration tip 6fdd5f14)

Release build, fresh HOME and TMPDIR per run, `--noEmit --incremental false --pretty false`, no `--checkers`.
8 pairs, CV under 1%.

| project | tip wall | cores wall | cores speedup | half wall | half speedup | tip RSS | cores RSS | half RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| t3code-server | 3.41 s | 2.41 s | 1.42x | 2.76 s | 1.24x | 1833 MiB | 2863 (+56%) | 2334 (+27%) |
| vscode | 3.79 s | 1.63 s | 2.33x | 2.33 s | 1.63x | 2372 MiB | 2854 (+20%) | 2536 (+7%) |
| mikro-orm | 2.66 s | 1.32 s | 2.01x | 1.78 s | 1.49x | 1630 MiB | 2415 (+48%) | 1944 (+19%) |
| lobehub | 11.20 s | 7.73 s | 1.45x | 8.86 s | 1.26x | 4397 MiB | 8496 (+93%) | 5954 (+35%) |
| **geomean** | | | **1.76x** | | **1.40x** | | **1.52x** | **1.22x** |

The large private monorepo was not stageable on this box. The scorer's dev run (measure task m_p39mzfw39, against
the baseline a43e95ed, so its lobehub ratio also contains the union-intersection win) timed it at 28.8 s -> 14.4 s,
2.0x, about what `--checkers 16` gave the baseline (26.7 -> 13.5 s), so the rule, not the integration branch, is
almost all of it there. Its 5-project geomean from the logged pairs is about 2.10x against the baseline. Total CPU and
instructions rise with the count (lobehub +112% instructions at 16, +45% at 8): every checker resolves the same
library and shared declarations again. Single-threaded instructions are unchanged (max |delta| 0.01%).

**CPU caps** (`taskset`, 5 pairs): at 0-3 both rules pick 4 and every project equals the tip (wall within
-1.7..+0%, instructions and RSS identical). At 0-7, cores picks 8: t3code 1.23x, vscode 1.59x, mikro-orm 1.48x,
lobehub 1.25x, at +7-36% RSS. Half picks 4 there and equals the tip. No capped project got slower.

**The other 16 catalog projects** (4 pairs, both rules): none slower. Compiler and Compiler-Unions keep 4 through
the floor (unchanged, within noise), so the 7-14% loss the October 16-checker results showed on them does not
appear. The rest are 18-53% faster at 16 checkers and 10-42% at 8, for +10-70% RSS at 16 (drizzle-orm +70%, cal-diy
+59%) and +4-35% at 8.

## The cost: programs whose output would change

Variance corpus as the scorer stages it (components/determinism-stage-corpus.sh, pinned commits), 3 reps per arm,
stdout plus exit code compared by hash. Every tsrs output equals tsgo 7.1.0-beta's at the same count (4, 5, 6, 8,
16), and every arm is stable across reps.

| program | tsrs today = `tsgo` | cores picks | half picks | changes? | what changes |
| --- | --- | ---: | ---: | --- | --- |
| rxjs packages/rxjs | c4 | 16 | 8 | yes, both rules | relation elaboration text of TS2322/TS2345/TS2769 (113 lines differ at 16, 70 at 8; same line count) |
| sequelize | c4 | 16 | 8 | yes, both rules | TS2322 + TS2488 in sequelize-typescript.ts become TS7022 ('models' implicitly any); 3390 -> 3389 lines |
| dify packages/contracts | c4 | 6 (floor) | 6 (floor) | yes, both rules | the unused `@ts-expect-error` TS2578 moves from line 154 to line 93 (tsgo at 8 prints only one of them) |
| TanStack router react-router | c4 | 5 (floor) | 5 (floor) | no | identical at 4, 5, 8, 16 |

Under a 4-core cap nothing changes. Under an 8-core cap the cores rule changes rxjs and sequelize (8 checkers);
the half rule picks 4 and changes nothing.

The identity gate (19 catalog projects plus lobehub at 1/4/16/32, oracle m_q09wv2p3d) passes either rule only
because those programs happen to be count-independent. It cannot see this cost. Any history-dependent program a
user runs would print one thing on a 4-core laptop and another on a 16-core CI runner, with the same tsrs version,
while `tsgo` prints the same thing on both.

## Reproduce

Box driver, configs and scripts: `/tmp/tsrs-default-cores/` on the lane's laptop (gen.mjs, run.sh, drive.sh,
corpus.sh), raw samples in results.tgz. `TSRS_PRINT_DEFAULT_CHECKERS=1` prints the count picked.
