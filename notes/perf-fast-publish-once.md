# perf-fast-publish-once: sharing work between `--fast` checkers (2026-11-29, measured; two negative results)

**Findings.** Under `--fast` with 16 checkers, sharing the types of exported declarations between checkers is
worth 1.08 times on the five scored projects' geometric mean. That is the model's figure; the prototype measured
1.39 times on t3code-server and no change on the other four. Sharing relation results ("is type A assignable to
type B") between checkers would reach the largest bucket of repeated work. But the cross-checker type identity it
needs costs 1.0-2.8% more single-threaded instructions to compute, before anything is shared, and it identifies too
few of the types that relations compare to pay that back. Both mechanisms are in the code and off by default.
The campaign's 2x target for `--fast` cannot come from cross-checker sharing alone. Even removing all repeated work
models 1.69 times at today's load balance.

Machine: one m8g.4xlarge (16 vCPU Graviton4). Base: the integration tip at the time, 6fdd5f14 (a43e95ed plus the
in-place union intersection fix). `--fast`, 16 checkers, warm page cache, cold compiler (`--incremental false`).
Wall times are paired, alternating runs on that one box.

## 1. How much repeated work there is, and what can reach it (the kill test)

Each checker builds its own copy of every type it needs. With 16 checkers the total check CPU grows, compared with
one checker, from 6.5 to 13.1 s on t3code-server, from 7.1 to 10.3 s on mikro-orm, from 14.3 to 15.8 s on vscode,
from 26.6 to 78.4 s on lobehub and from 66.2 to 121.5 s on a large private monorepo. The growth is repeated work,
not memory stalls (notes/dupwork-ceiling.md).

The duplicate-work census (the measurement build from notes/dupwork-ceiling.md, which times every computation of a
type, signature, member list or relation under a key that is the same in every checker, and counts the time spent
on keys another checker had already finished) was re-run on this base for all five projects. It had not been run
before on lobehub after the union fix, or on the private monorepo.

Model: check wall = max(the slowest checker after its repeated work is removed, the remaining check CPU spread
over 16 checkers at today's balance) + the front end (parse and bind). Today's balance is check CPU divided by
16 times the check wall: 0.44 on t3code-server, where one file is the critical path, and 0.75-0.89 elsewhere.
Copying a shared result is charged at 5% of the time it saves.

| project | wall today, s | declaration types only | + instantiated symbols and member lists | + relation results with a census key | + relation results between generic instantiations | all repeated work removed |
|---|---|---|---|---|---|---|
| t3code-server | 1.96 | 1.30x | 1.57x | 1.70x | 1.83x | 1.93x |
| mikro-orm | 0.89 | 1.02x | 1.10x | 1.13x | 1.40x | 1.42x |
| vscode | 1.37 | 1.02x | 1.05x | 1.05x | 1.06x | 1.09x |
| lobehub | 6.33 | 1.05x | 1.08x | 1.09x | 1.14x | 2.61x |
| a large private monorepo | 9.10 | 1.03x | 1.12x | 1.13x | 1.27x | 1.75x |
| geometric mean | | **1.08x** | 1.17x | 1.20x | 1.32x | 1.69x |

The census cannot key relations between instantiations of generic types: two such types are the same only by
structure, and their structure includes per-checker objects. That bucket is where most of the growth is on the
two biggest projects. On the private monorepo it is 27 of the 66 extra CPU seconds; on mikro-orm 2.1 of 3.7. The
second largest unexplained bucket is lobehub's 21.5 extra seconds outside any census key, which is expression
checking, including return types inferred from function bodies.

## 2. Prototype A: publish declaration types once, import a copy (works on one project)

The first checker to finish the type of an unannotated top-level `const` publishes it in a form that means the same
in every checker. Binder symbols and AST nodes are named by identity, since all checkers share them. The types
every checker creates at construction are named by their id, which is the same everywhere because they are created
in the same order. Everything else is described by structure: literals by value, unions, intersections,
references to generic classes and interfaces with their arguments, tuples, instantiations of declared anonymous
and mapped types (the declaration plus what its outer type parameters map to), deferred references, and widened
object literals. Another checker that needs the type rebuilds it with its own constructors instead of inferring
it. A type is published only if computing it reported no error and no "too complex" error, its result is not
`any`, and every part has a form.

Results, `TSRS_PUBLISH=on` against the base, same box:

| project | base wall, s | candidate wall, s | speedup (median of per-pair ratios) | instructions | peak RSS | output |
|---|---|---|---|---|---|---|
| t3code-server (10 pairs) | 1.82 | 1.31 | 1.39x | 76.5 -> 69.2 G | 1545 -> 1418 MiB | identical in all runs |
| mikro-orm (4 pairs) | 0.85 | 0.87 | 1.00x | 62.9 -> 62.8 G | unchanged | identical |
| vscode (4 pairs) | 1.19 | 1.19 | 1.00x | 85.7 -> 85.7 G | unchanged | identical |
| lobehub (4 pairs) | 5.86 | 5.90 | 1.00x | 630.6 -> 635.5 G | unchanged | identical |
| a large private monorepo (4 pairs) | 8.52 | 8.55 | 1.01x | 708.3 -> 707.6 G | unchanged | identical |

The measurement beat the model on t3code-server (1.39x against 1.30x) and matched it elsewhere. On t3code-server at
16 checkers, about 7,800 types were imported. Rebuilding them took 0.35 s of CPU in total, against about 2.3 s
spent computing the published ones. The remaining computations with no form were instantiations through mappers
that cannot be evaluated without instantiating (1.0 s), function-expression types (0.13 s), and references whose
target is not a declared type (0.27 s).

Not done, because the line was stopped: the determinism matrix under CPU caps, conformance and fourslash. Default
mode cannot change, because the mechanism is off under Go-compatible history. Import order changes which checker
creates a type first, so type ids differ between runs. Whether that reaches output was not tested beyond the
identical outputs above.

Rejected as the main line: one project gains, and a new cross-checker mechanism for a 1.08x mean is not worth its
complexity.

## 3. Prototype B: a canonical type id and a shared relation-result cache (negative)

The canonical id is a 128-bit hash (xxh3) of the form from section 2. It is computed lazily and memoized per type
in each checker. For this use, and never for rebuilding, a checker's merged symbols are named by their first
declaration, and enum literals, unique symbols and anonymous types declared by any binder declaration are allowed.
On a miss in its own relation cache, the relater looks up (source id, target id, relation, intersection state) in a
process-wide sharded table. It publishes only definitive results: true, false, or maybe at the outermost level.
It publishes only when the result was computed without error reporting, with no relater overflow, no 100-level
backstop, no deeply-nested expansion, no instantiation limit, no new diagnostic and no variance computation in
progress. Racing writers publish the same bits, and the first insert stays.

Single-threaded `--fast` instructions (one checker, so nothing can be shared and every lookup misses):

| variant | t3code-server | mikro-orm | vscode | lobehub | private monorepo |
|---|---|---|---|---|---|
| compiled in, switched off | +0.08% | +0.11% | +0.10% | +0.12% | +0.18% |
| ids and table at every relater depth | +2.48% | +2.93% | +1.98% | +1.72% | +2.31% |
| ids and table at the outermost comparison only | +1.82% | +1.25% | - | +1.02% | +1.30% |
| ids only, no table, outermost only | +1.58% | +1.14% | +1.16% | +1.00% | +1.22% |
| ids only, no table, every depth | +2.22% | +2.81% | +1.78% | +1.63% | +2.23% |

The last two rows settle the kill criterion. Computing the id costs more than 1% by itself, with no table at all.

Coverage at 16 checkers was also low. At the outermost level, 84% of relation lookups on the private monorepo and
84% on lobehub had at least one type without a form. Of the lookups that did have a key, 58% hit another
checker's result on the private monorepo and 74% on lobehub. Wall time did not improve on any project, and at every depth
it got worse: t3code-server 1.97 s against 1.82 s. The types that relations compare are mostly instantiations made
during inference, whose mappers cannot be evaluated without instantiating. Instantiations of classes and interfaces
through their `this` type were the next largest group.

What would make it worth another try: an id computed when the type is created rather than on lookup. A type's
creation already hashes its type arguments for its own cache key (union, reference, instantiation and alias keys).
Composing a structural id there costs an add per type, not a walk, and would cover inference-time instantiations,
because the arguments are known at creation. That is a change to every type constructor, a larger design than this
lane. The same id is what the deeply-nested check needs to stop depending on per-checker type ids (see the
determinism notes). A requirement for that use: it must be fixed at creation and never derived from a counter.

## Reproduce

Scripts are in notes/fast-publish-1129/. On the box, with the base build at
`~/builds/<base>-release/tsrs` and the candidate at `~/fp/<sha>/tsrs`:
- step 0: `bash step0.sh`, then on the laptop `node model.mjs <census dir> <step-0 dir>`
- prototype A: `bash ab.sh <candidate> 10 TSRS_PUBLISH=on t3code-server`
- prototype B: `bash st.sh <candidate> <projects...>` (single-threaded instructions), and
  `TSRS_SHARE_RELATIONS=1 TSRS_PUBLISH_STATS=1` on a 16-checker run for its counters.

References: branch hill-climb/fast-publish-once-1129; census build hill-climb/fast-publish-census-1129 (dupwork census
merged onto 6fdd5f14); crates/tsrs_checker/src/publish.rs; hooks in checker_08.rs (variable types), relater_2.rs
(`recursive_type_related_to`), checker_12.rs (construction-time types), checker_11.rs (instantiation limit event).
