# Skipping inference for conditional types with different string tags

Skipping inference for impossible tag matches cut t3code-server fast-mode time from 1.596 s to 1.213 s on one
16-core Graviton machine. The five-project geometric mean was 1.052× in fast mode and 0.995× in default mode.
The other four projects spend little time on these mismatches on the thread that finishes last.

## How the shortcut works

Consider a type that asks whether a handler is an instance of an interface with a particular tag, extracts part of
its payload if so, and returns `never` otherwise. A library can ask this question separately for every handler and
every tag. Even when every pair is distinct, most pairs can have different tags.

The shortcut applies when distributing a conditional type over a union in fast mode with canonical history.
Before the loop, the checker examines the interface in the conditional's uninstantiated pattern.
A required property of that interface must have the exact type of an
explicitly invariant (`in out`) parameter. The argument in the pattern must be a direct outer parameter,
distinct from the distributed parameter, and its mapped argument must be a string literal. Inferring the other
arguments cannot change that tag. The false branch must literally be `never`. Constraint evaluation and variance
measurement use the ordinary path. During the loop, a member referencing the same interface with a different
string literal in that argument position can return `never` before allocating a mapper or inferring its payload.

The invariant parameter rules out a match by comparing the type arguments. The required property rules out a
structural match if the checker falls back to comparing members. The implementation preserves member visitation
order and returns early for that pair. It still visits every pair, so a square product remains quadratic. It adds
one predicate and no index, cache, thread or setting. An earlier version scanned the instantiated properties but
required even unrelated type arguments to be free of possible type variables. In four alternating pairs that
version took 1.56–1.60 s against 1.58–1.60 s on t3code-server in fast mode. Another version checked the invariant
parameter inside each inference. It reduced the median on t3code-server from 1.57 s to 1.22 s but increased the
lobehub median from 5.71 s to 5.98 s, slower in all five pairs. Moving the proof to the outer loop avoids putting
this work in every inference. When the loop still tested for a tag on every member, vscode was 1.24% slower
in a 15-pair repeat (13 pairs slower). The final version selects the ordinary loop once for the entire union
when the proof is unavailable. In a new 12-pair screen, vscode took 1.079 s against 1.085 s, and t3code-server
retained a 1.321× median paired speedup.

Default mode runs the original algorithm. Skipping inference would change which types and cache entries are
created, the type IDs used to break ordering ties, and the work charged to the excessive-instantiation limit.
There is no fixed charge per skipped pair. Fast mode accepts those internal differences. Unlike earlier trials
that selected a different representative of a union, this version keeps the original enumeration order.

## Counting the opportunity

The measurement build marked evaluation inside conditional distribution and instantiation of unions containing
deferred conditional types. It also observed the scalar target-member loop when comparing two unions. It counted
observed failures with a string property mismatch. For conditionals it also required a false branch resolving to
`never`. This census describes more shapes than the implementation handles. Timings count nested skippable work
once, subtracting the time spent classifying results. The following counts use one checker.

| Project | Conditional evaluations | Returned never | String tag explained | Relation trials | Returned false | String tag explained | Skippable / total checker seconds |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| t3code-server | 153,566 | 79.82% | 83.26% of never | 25,862 | 88.31% | 35.22% of false | 0.481 / 6.584 |
| vscode | 97,962 | 68.23% | 25.92% | 88,865 | 80.39% | 2.61% | 0.018 / 13.026 |
| lobehub | 1,692,986 | 20.21% | 0.40% | 162,545 | 89.20% | 1.86% | 0.004 / 24.528 |
| mikro-orm | 385,919 | 22.70% | 0% | 81,734 | 86.99% | 0.01% | <0.0001 / 8.000 |
| A large private monorepo | | (withheld) | (withheld) | | (withheld) | (withheld) | 0.798 / 67.488 |

For each project and mode, deduct that work from each checker's accumulated file times and take the new maximum.
The wall-time estimate deducts the change in that maximum from the full command. File assignment, work outside
checking and subsequent cache behavior are held fixed. An instrumented run costs more than an ordinary run
and can give the fast scheduler a different file assignment. Thus the 17.17% ceiling applies to deleting the
measured spans from that recorded run. The uninstrumented prototype also avoids creating the mapper before the
span and changes later allocation and cache work.

| Project | Slowest checker, default (s) | Modelled command, default (s) | Slowest checker, fast (s) | Modelled command, fast (s) |
| --- | ---: | ---: | ---: | ---: |
| t3code-server | 3.823 → 3.341 | 4.530 → 4.048 (−10.64%) | 1.681 → 1.286 | 2.300 → 1.905 (−17.17%) |
| vscode | 4.006 → 3.995 | 5.800 → 5.788 (−0.20%) | 0.950 → 0.949 | 2.450 → 2.450 (<0.01%) |
| lobehub | 11.792 → 11.791 | 14.420 → 14.419 (−0.01%) | 5.550 → 5.549 | 7.780 → 7.779 (−0.01%) |
| mikro-orm | 2.853 → 2.853 | 3.450 → 3.450 (<0.01%) | 0.765 → 0.765 | 1.140 → 1.140 (<0.01%) |
| A large private monorepo | 29.858 → 29.105 | 36.110 → 35.357 (−2.09%) | 7.918 → 7.901 | 12.370 → 12.353 (−0.14%) |

To repeat the census, build its revision with
`cargo build --release -p tsrs_cli -p tsrs_checker --features tsrs_checker/work-census`.
Run the resulting compiler with `TSRS_WORK_CENSUS=/tmp/census.md`, the project config, and
`--noEmit --incremental false --pretty false --extendedDiagnostics`, once each with `--checkers 1`, default
settings and `--fast`. The `FAMILY` row gives conditionals, never results, explained never results, relation trials,
false results and explained false results. The `DISC` row gives the combined time and the two checker maxima.

References: measurement revision `89e91b7f`, integration baseline `6fdd5f14`, per-inference prototype `e1eca7ec`,
distribution prototype `16ad998a`, split traversal `5143815f`.

## Paired release builds

Both binaries ran on the same Graviton4 m8g.4xlarge, built with the repository release profile. Each wall-time
cell had one warm-up pair and five measured pairs, alternating which binary ran first. Each invocation used a
fresh temporary home and `--noEmit --incremental false --pretty false`. Times below are medians. Speedups are
medians of within-pair ratios. Instruction counts come from a separate `perf stat -e instructions:u` run with
`--singleThreaded`. RSS is peak resident memory from default-mode runs.

| Project | Default seconds, base → candidate | Fast seconds, base → candidate | Fast speedup | Single-checker instructions, billions, base → candidate | Default peak MiB, base → candidate |
| --- | ---: | ---: | ---: | ---: | ---: |
| t3code-server | 3.612 → 3.717 | 1.596 → 1.213 | 1.327× | 45.846 → 45.860 | 1,829 → 1,831 |
| vscode | 4.024 → 4.032 | 1.164 → 1.157 | 1.007× | 84.305 → 84.308 | 2,369 → 2,378 |
| lobehub | 10.928 → 11.146 | 5.552 → 5.494 | 0.982× | 189.942 → 189.978 | 4,397 → 4,392 |
| mikro-orm | 3.072 → 3.072 | 0.774 → 0.779 | 0.991× | 51.538 → 51.546 | 1,632 → 1,613 |
| A large private monorepo | 26.330 → 26.340 | 7.621 → 7.688 | 0.991× | −0.0004% | −0.051% |

Across the five workloads default instructions increased 0.0132% and default peak memory decreased 0.17%.
On t3code-server a separate `--fast --singleThreaded` comparison retired 33.12 billion user instructions
against 36.96 billion on the base, a 10.4% reduction. A different heavy file or file assignment can change the
wall-time benefit of eliminating the same instructions.

The timing results leave a possible cost on lobehub. In eight fresh alternating pairs the median paired ratios
were 0.997× in default mode and 0.986× in fast mode, with the candidate slower in six fast pairs. Five pairs
with the baseline on both sides gave median ratios of 0.999× and 1.002× respectively. Individual fast-mode
control ratios spanned 0.984–1.014×. A separate 12-pair screen measured 0.999× in fast mode. In single-checker
fast mode, lobehub retired 171.160 billion instructions against 171.188 billion on the base. The no-slowdown
gate needs an independent multithreaded measurement here.

## Output checks

In default mode the candidate, the integration baseline and pinned tsgo agreed byte for byte on stdout and
stderr, and returned the same exit code on each of the five projects. Each timed and instruction-counted pair
also matched its baseline in its own mode. Both conformance histories passed all 13,700 supported diagnostic
baselines. The full baseline suites passed, including types, symbols, emit and source maps. Fourslash passed
4,149 cases with 413 skipped. All 86 regression fixtures passed, including the instantiation-limit boundary.
The pin used for the reference checkout and compiler was `3e9236361fa97a9e6c685f4833ac457ae2d8c50a`.
