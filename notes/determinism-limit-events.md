# determinism-limit-events: one counter of limit events, what it keeps out of the caches, and what it costs

> Hill-climb run 2026-11-29, lane det-marks (census steps 4 and 5 of the `--fast` variance census). Measured on one
> m8g.4xlarge against the integration tip 6fdd5f14 (a43e95ed plus upstream #1131). "Canonical history" is `--fast`;
> default mode keeps Go's history and stays byte-identical to tsgo.

## What changed

`tsrs_checker/src/limits.rs` generalizes `too_complex_since` (issue #218) into one count of **limit events**: places
where the checker cuts a computation short because of how it got there, not because of what it computes. Each kind is
recorded at its site with `Checker::record_limit` (cold, out of line; it runs only on the limit path):

| kind | site | history dependent | marks |
| --- | --- | --- | --- |
| `TooComplex` | `report_too_complex` (TS2590) | yes | yes |
| `InstantiationDepth` | `instantiate_type_with_alias_worker`, stack of 100 (TS2589/TS5115) | yes | **no** |
| `InstantiationCount` | same, 5M per expression | yes | yes |
| `ResolutionCycle` | `push_type_resolution` finds its target on the stack | yes | yes |
| `BaseConstraintCut` | `get_resolved_base_constraint`, Go's identity rule or the 50-level stop | yes | yes |
| `RelationOverflow` | the relater's budget (TS2859) and its 100-level backstop | yes | yes |
| `VarianceCycle` | `get_variances_worker` meets a computation in progress | yes | yes |
| `FlowDepth` | the flow walk reaches 2000 (TS2563) | yes | yes |
| `InferenceCycle` | inference stops at duplicate identities on both sides | no | no |
| `DeeplyNested` | the relater assumes deeply nested types related | no | no |

A **marking** kind moves `Checker::limit_events()`, the cache mark. `Checker::limit_since(mark)` is true when the mark
moved since `mark` and the history is canonical; every cache that `too_complex_since` guarded now skips its store on
it (object, conditional and alias instantiations, unions of unions, intersections, relations; the indexed-access memo,
which is invisible, compares the mark in both modes). Under Go's history `limit_since` is always false, so default mode
caches exactly what Go caches; the counting runs in both modes. Symbol and node links still store what Go stores (see
"Symbol-type link" below for why).

`InferenceCycle` and `DeeplyNested` are recorded only. Their stacks belong to one inference walk or one relation
check, which start empty, so the cut is a function of the two types and not of the caller. Both still read per-checker
type ids (`is_deeply_nested_type` counts an occurrence only when its id is not lower than the previous one), which is
a residue of history dependence not covered here. Both are frequent (thousands per project), and marking
`InferenceCycle` would keep every inference result containing one out of the caches.

`InstantiationDepth` is history dependent but does not mark. Not caching the 99 instantiations above each depth cut
turned conformance/recursiveMappedTypes (`Circular<T> = {[P in keyof T]: Circular<T>}`) into 5M depth cuts, 0.06 s to
6.6 s, and a timeout in the conformance gate. Go caches the error type there and so does this branch.

The counts are readable after a check, for the certified-purity driver: `limits::total()` (the history-dependent
kinds, process wide, exact at any time), `limits::count(kind)`, `limits::snapshot()`, and per checker
`history_limit_events()`, `limit_events()` (the cache mark), `limit_event_counts()` and `limit_events_by_file()`
(history-dependent events charged to the file being checked when they fired). History-dependent kinds are added to the
process-wide count per event, the record-only kinds once per checked file. `TSRS_LIMIT_EVENTS=1` prints the counts and
a per-file summary on stderr.

## Base constraints (census step 5): three variants rejected, one narrow fix kept

Go's `getResolvedBaseConstraint` cuts ten levels down at a recursion identity already on the stack and caches the cut
for the type, whatever the stack (TanStack/router, [open-history-dependence](open-history-dependence.md) section 1;
the two-file reduction in [determinism-base-constraint-depth](determinism-base-constraint-depth.md)). Measured,
`--fast`, mikro-orm (the project whose constraints cut most: 35k cuts in default mode at 4 checkers):

| variant | mikro-orm `--fast` | output | router reduction |
| --- | --- | --- | --- |
| tip (Go: cut cached) | 1.09 s wall at 8 checkers | 11 lines | 1 or 0 errors by order and count |
| cut not cached (`limit_since` on the store) | 2.09 s wall, 25.7M cuts | same | stable |
| inner-first: a nested miss computes from an empty stack (50 fresh frames) | 1.18 s | **97 lines** (new TS2345/TS2322 on `readonly unknown[]`) | |
| fresh frame only where Go cuts, outer re-entry is a cut | 1.15-1.19 s | **97 lines** | |
| cut not cached, top-level cuts kept aside | +3.2% instructions single-threaded, +4.1% wall | same | stable |
| cut not cached, cuts kept by (type, stack key) | +3.6% instructions, +7% wall | same | stable |
| **kept: cut cached as Go does; a type parameter is never cut by the identity rule** | +0.16% instructions, wall within noise | same | **stable** |

The inner-first variants are the census's "warm semantics". Computing a type's own answer where Go would cut takes the
computation past the point where Go stopped and into real resolution cycles (435k `ResolutionCycle` events on
mikro-orm), whose circular constraints become `unknown`. Making it correct would need the cycle entered canonically as
well, which they did not do. The caching variants are the cold-semantics cost the rejected canonical fix measured at
+4.1%: nested requests for cut types recur under different stacks (the stack-keyed cache hit almost never: 74k cuts
against 77k), so every one of them recomputes.

The kept fix targets the router mechanism directly. An indexed access takes its object type's identity, so a chain
`T["a"]["a"]...` carries `T`'s symbol, and ten levels down Go cuts `T` itself. A type parameter's own constraint chain
is finite. Real cycles are still circularities (`push_type_resolution`) and the 50-level stop still applies, so under
canonical history a type parameter is exempt from the identity rule. TypeScript 5.9 never cuts there either, because
it gives the two different identities. Cuts of other types are still cached as Go does: the remaining order dependence
of class A1 is any cut type that is not a type parameter.

## Measured

Commit 421fba13 paired on one box against 6fdd5f14: 10 alternating pairs, `--fast` at the default checker count
(median wall ratio); instructions are `--singleThreaded` `instructions:u` in each mode:

| project | `--fast` wall ratio | `--fast` instructions | default-mode instructions | output |
| --- | --- | --- | --- | --- |
| t3code-server | 1.0043 | 0.9991 | 0.9991 | identical |
| vscode | 0.9964 | 0.9994 | 0.9991 | identical |
| mikro-orm | 0.9996 | 1.0016 | 0.9989 | identical |
| webpack | 0.9827 | 0.9993 | 0.9992 | identical |
| drizzle-orm | 1.0010 | 0.9993 | 0.9992 | identical |

Limit events in default mode at 4 checkers (build 209d1f4c, every kind marking): t3code-server 0 cycles, 0 cuts, 8
variance cycles, 5,387 inference cycles; vscode 12 / 0 / 96 / 8,691; mikro-orm 160 / 35,071 / 249 / 12,138; webpack
0 / 130 / 65 / 232, 1 TS2590, 8 instantiation depth; date-fns 0 / 0 / 1 / 13; drizzle-orm 6 / 31 / 240 / 269. No
project ran without a history-dependent event: variance cycles fire everywhere.

Reproduce (box, release build of each commit):

```sh
cd testdata/regressions/base-constraint-type-parameter-chain   # also with "files": ["b.ts", "a.ts"]
tsrs -p . --fast --pretty false --checkers 1   # tip: 1 error, this branch: 0 (2, 4, 8 checkers: 0 both orders)
TSRS_LIMIT_EVENTS=1 tsrs -p <project> --fast --noEmit --incremental false --pretty false --checkers 8
```

## Reproducers and the scorer's known-variance corpus

The same box, the scorer's corpus checkouts (`determinism-stage-corpus.sh`), 28 `--fast` cells per project: 1 to 32
checkers x 2 unseeded, `random:1..3` at 4 and 16, 6 runs at 8 checkers on cores 0-3 and 4 at 16 on cores 0-1. A cell
differs if its output differs from the 1-checker run.

| case | tip 6fdd5f14 | this branch | with the symbol-type link skip (rejected, b17125e7) |
| --- | --- | --- | --- |
| router reduction (`base-constraint-type-parameter-chain`), 2 file orders x 1/2/4/8 checkers | 1 or 0 errors | 0 in every cell | 0 in every cell |
| dify 7b69dea2 `packages/contracts` | 5 distinct outputs, 8 of 28 differ (+TS2578, 2 errors) | as the tip | 2 distinct outputs, 4 of 28 differ (1 error each; only which zod schema reports TS5115 differs) |
| sequelize d191d5be root `tsconfig.json` | 5 distinct outputs, 26 of 28 differ | as the tip | 2 distinct outputs: 1 checker without, every other cell with, the `models` TS7022 (26 of 28 still differ from the reference) |
| rxjs 54796b38 `packages/rxjs` | 21 distinct (elaboration text) | not this lane's (census A4) | 24 distinct |
| 6 catalog projects (t3code-server, vscode, mikro-orm, webpack, date-fns, drizzle-orm), 13 cells each | 0 of 78 | 0 of 78 | 0 of 78 |

### Symbol-type link: rejected

Not keeping a value symbol's type when a limit fired during its resolution (`limit_since` in
`get_type_of_variable_or_parameter_or_property`, the census's A5 applied to links) is what narrows dify and sequelize.
It costs nothing measurable: single-threaded `--fast` instructions 0.9990 to 1.0017 on six projects, identical output.
But it fails fast-history conformance: 39 baselines, 13,695 of 13,700 error baselines, mostly `#types` of circularity
tests (`circularReferenceInReturnType`, `implicitAnyFromCircularInference`, `recursiveObjectLiteral`,
`directDependenceBetweenTypeAliases`, `dependentDestructuredVariablesReferenceInDeclaration1` errors included). A
circular symbol that is resolved again prints the type that the later entry computes, not the `any` that the first
entry cached. It would be acceptable only if the type baselines of canonical history were allowed to differ from tsgo,
which the gate does not allow.

On sequelize, what remains under that variant is whether resolving `models` meets the circularity at all. That
depends on which variances the checker has already computed (open-history-dependence.md section 2, first bullet).

## Not done

- A2 (dify): the instantiation-depth cut is a marking event, so instantiations built from it are no longer cached, but
  how deep a chain goes still depends on which uncut instantiations are cached, and the symbol type holding the error
  type is still cached. The census's fix (a saturating height stored with each instantiation) is not implemented.
- A3 (sequelize): `ResolutionCycle` marks. Entering every cycle at its earliest declaration
  (`canonicalize_base_type_cycles` beyond base types) is not implemented: the case runs through variance windows
  (`resolution_start`) and would need diagnostics already reported inside the cycle to be withdrawn.
- Base-constraint cuts of types other than type parameters stay cached as Go caches them (see the table above).
