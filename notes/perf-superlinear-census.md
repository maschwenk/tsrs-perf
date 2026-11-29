# perf-superlinear-census: work that grows faster than its input, and work default mode repeats

The question (hill-climb campaign, 2026-11-29): after the in-place union insert (oxc-project/tsrs#1131) removed a
quadratic copy and made lobehub twice as fast, is there another loop like it on the five benchmark projects
(t3code-server, vscode, lobehub, mikro-orm and a large private monorepo)? Less work per checker thread is the one
lever that helps every project, because vscode's `--fast` run is already its single-threaded work spread over 16
threads.

Answer: no. Nothing on the five projects grows faster than its input in a way tsrs could remove, and no list copy
or linear scan costs more than 0.5% of single-threaded instructions anywhere. The largest avoidable repeated work
found was something else: three caches that fast mode uses were off in default mode by policy, though they cannot
change output. Turning them on in default mode makes it 5.3% faster on the five-project geometric mean with
byte-identical output.

## Method

All numbers are from one m8g.4xlarge (16 Graviton4 cores), a release build of the starting commit (6fdd5f14,
the campaign baseline plus #1131) with full debug information and frame pointers, cold runs with
`--noEmit --incremental false --pretty false`.

1. Per project and mode, single-threaded: per-file check times (`TSRS_FILE_TIMES`), instructions (`perf stat`),
   and call graphs (`perf record -F 499 --call-graph fp`, rendered with `perf script --no-inline`). Ranked: files by
   check time per syntax node against the project's median; the first tsrs caller of every copy or scan leaf
   (memcpy, memmove, slice `contains` and `position`, `to_vec`, `clone`); leaf and caller pairs.
2. Exact counts per inlined function and per source line with DynamoRIO's block counter
   (`tools/perf/dynamorio` at commit 7eec600f; the Linux AArch64 build of DynamoRIO 11.92 works on these boxes;
   single-threaded vscode takes 71 s counted against about 12 s native). Sampling attributes an inlined scan to
   its caller; block counts do not, so this is the check that a scan is not hiding inside a large function.
3. Synthetic scaling: generated programs that grow one dimension (N = 250, 500, 1000, 2000), tsrs and tsgo
   7.1.0-beta single-threaded, check work = instructions minus an empty program's. The exponent is log2 of the work
   ratio per doubling of N (1.0 = linear).
4. The time window of each of the slowest private-monorepo files, cut out of a timestamped recording.

## What the census found

| finding | where | cost | outcome |
| --- | --- | --- | --- |
| The union front cache, the indexed-access memo and the inference-walk memo were off in Go-compatible history (default mode) | all five, default mode | see the next section | turned on in both modes |
| One generic call inferred about 224 times from the same 155-member contextual union (`mapSessionEvents.test.ts`) | vscode, default mode | 0.51 s of 13.5 s single-threaded; 0.03 s in fast mode | fixed by the inference-walk memo |
| Effect's `HandlersServices`, three 178 x 178 conditional distributions (notes/perf-heavy-files.md) | t3code-server, both modes | 0.62-0.70 s single-threaded, the slowest file | tsgo does the same work; an exact shortcut must not create types. Not changed |
| Template-literal matching of translation keys, one string-literal lookup per match | lobehub, both modes | `get_string_literal_type` 5.4-5.8% self | linear: one hash probe per match on a large table |
| Relation cache lookups | the private monorepo | 6.8% self, the largest entry in any profile | a packed table whose cost is cache misses, not key construction |
| Index-signature checks: each property name of each member of a large source union related to a non-`string` key type through `is_applicable_index_type`, a full relation call that ends in a cache hit | the private monorepo only | 4.5% of samples (about 3.6 s of 80 s single-threaded); under 0.1% on the other four | not fixed: it would take a new memo for one project |
| `find_active_mapper`, a backwards scan of the active-mapper stack per instantiation | mikro-orm, t3code-server | 0.46% and 0.30% of instructions (exact counts) | not fixed: below the noise floor |
| `get_switch_clause_types` copied its cached list on every flow lookup (N squared in the case count) | suspected from reading | not visible in any profile; -1.6% instructions on a generated 2,000-case switch | fixed (two lines) |
| `fill_missing_type_arguments` copies two N-element lists per missing argument | suspected from reading | not visible in any profile | not fixed: real code has a handful of type parameters |
| `ordered_properties` copied per lookup | suspected from reading | already a cached slice at this commit | nothing to do |

Single-threaded instructions at the starting commit, default / `--fast`: t3code-server 45.7 / 38.0 G, vscode
85.7 / 75.5 G, lobehub 189.3 / 173.7 G, mikro-orm 51.5 / 40.1 G, the private monorepo 419.4 / 355.8 G.

The slowest files of lobehub and the private monorepo are mostly cheap files that are the first to need a large
imported type graph (first-touch, notes/perf-heavy-files.md): their time per node is thousands of times the
median, but the cost belongs to the declarations they import.

### Synthetic scaling (exponent per doubling of N, tsrs / tsgo)

| pattern | 250 -> 500 | 500 -> 1000 | 1000 -> 2000 | tsrs work at N = 1000, against tsgo |
| --- | --- | --- | --- | --- |
| if-chain over a discriminated union of N object types | 2.76 / 3.11 | 2.87 / 2.74 | 2.94 / (over 60 s) | 30.4 G against 714.5 G |
| N overloads, each called once | 1.91 / 1.93 | 1.96 / 2.04 | 1.98 / 2.03 | 3.67 G against 9.24 G |
| if-chain over an enum of N members | 1.37 / 2.71 | 1.53 / 2.98 | 1.71 / 3.15 | 0.121 G against 29.3 G |
| switch with N cases | 1.29 / 0.87 | 1.45 / 1.21 | 1.62 / 1.62 | 0.136 G against 0.271 G |
| class with N members against an interface, union of N literals with `Extract`/`Exclude`, N properties against a template-literal index signature, `Pick`/`Omit` of N keys | 0.94-0.99 | 0.97-0.99 | 0.99-1.00 | linear |

tsrs never grows faster than tsgo. The superlinear patterns are TypeScript's algorithms: overload resolution tries
each signature, and narrowing a reference in the body of the i-th `if` walks back through the i - 1 false branches
before it, each filtering the union. The flow memo (notes/perf-flow-union-inference.md) halves the discriminated
case (`TSRS_FLOW_MEMO=0`: 7.85 G at N = 500 against 4.20 G) but does not change its growth, and a larger table does
not help (`TSRS_FLOW_MEMO_BITS=20`: within 0.3%). On the five projects, `narrow_type_by_equality` is at most 0.2%
of samples, so it was not pursued.

## The three caches in default mode

Each of the three stores a result only when computing it created no type, symbol or signature, instantiated
nothing and had no other effect (module comments of `unioncache.rs` and `infermemo.rs`), so a hit returns what the
uncached call would and leaves type ids and the `Types` / `Instantiations` counters unchanged. Since they first
landed they were "on unless Go-compatible history", and since 0.20.0 made Go-compatible history the default, that
meant fast mode only. No measurement or note gives a correctness reason for the exclusion.

Forced on by environment in default mode (`TSRS_INFER_MEMO=1 TSRS_UNION_CACHE=1 TSRS_IA_MEMO=1`), output was
byte-identical on all five projects single-threaded and at four checkers, and instructions fell:

| project | single-threaded | default (four checkers) |
| --- | --- | --- |
| t3code-server | 0.887 | 0.867 |
| vscode | 0.914 | 0.919 |
| lobehub | 0.928 | 0.924 |
| mikro-orm | 0.941 | 0.953 |
| the private monorepo | 0.963 | 0.959 |

The change removes the three `go_compatible_history()` conditions. Paired wall time, the change against the
starting commit on the same box, alternating, median of per-pair ratios (6 pairs; 3 on lobehub and the private
monorepo; fast mode 4 and 3), release build with debug information and frame pointers:

| project | default: base / candidate | speedup | fast: speedup | peak memory, default |
| --- | --- | --- | --- | --- |
| t3code-server | 3.94 / 3.70 s | 1.066 | 0.989 | +0.3% |
| vscode | 4.26 / 3.94 s | 1.082 | 1.008 | +0.5% |
| mikro-orm | 3.00 / 2.89 s | 1.038 | 0.994 | +0.1% |
| lobehub | 12.18 / 11.52 s | 1.055 | 1.000 | +0.7% |
| the private monorepo | 30.83 / 30.24 s | 1.022 | 1.029 | +0.2% |
| geometric mean | | **1.053** | 1.004 | |

Fast mode already had the caches; its numbers are noise. Output was identical to the starting commit in every
timed run of both modes.

## Measured and rejected

- Lazy declaration-file member parsing (`TSRS_LAZY_DTS=1`) in default mode: identical output, instructions within
  +0.1 / -0.25% on all five projects. Not worth changing the default.
- A larger flow memo table for if-chains (`TSRS_FLOW_MEMO_BITS=20`): no effect; the chain is not memoized for a
  reason other than capacity (probably that a frame which creates a type is not stored; not verified).

## Reproduce

The identity and instruction check for the caches, per project (`<config>` as in bench/projects.json):

```sh
for e in "" "TSRS_INFER_MEMO=0 TSRS_UNION_CACHE=0 TSRS_IA_MEMO=0"; do
  env $e perf stat -e instructions:u target/release/tsrs -p <config> --noEmit --incremental false --pretty false --singleThreaded | sha256sum
done
```

Per-file costs: `TSRS_FILE_TIMES=<file>` with `--singleThreaded`; column 2 is seconds and column 4 the node count.
Block counts: tools/perf/dynamorio/README.md at commit 7eec600f (`git show 7eec600f:tools/perf/dynamorio/README.md`).
