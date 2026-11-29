# determinism-limit-events: one counter of limit events, what it keeps out of the caches, and what it costs

> Hill-climb run 2026-11-29, lane det-marks (census steps 4 and 5 of the `--fast` variance census). Measured on one
> m8g.4xlarge against the integration tip 6fdd5f14 (a43e95ed plus upstream #1131). "Canonical history" is `--fast`;
> default mode keeps Go's history and stays byte-identical to tsgo.

## What changed

`tsrs_checker/src/limits.rs` generalizes `too_complex_since` (issue #218) into one count of **limit events**: places
where the checker cuts a computation short because of how it got there, not because of what it computes. Each kind is
recorded at its site with `Checker::record_limit` (cold, out of line; it runs only on the limit path):

| kind | site | marks |
| --- | --- | --- |
| `TooComplex` | `report_too_complex` (TS2590) | yes |
| `InstantiationDepth` | `instantiate_type_with_alias_worker`, stack of 100 (TS2589/TS5115) | yes |
| `InstantiationCount` | same, 5M per expression | yes |
| `ResolutionCycle` | `push_type_resolution` finds its target on the stack | yes |
| `BaseConstraintCut` | `get_resolved_base_constraint`, Go's identity rule or the 50-level stop | yes |
| `RelationOverflow` | the relater's budget (TS2859) and its 100-level backstop | yes |
| `VarianceCycle` | `get_variances_worker` meets a computation in progress | yes |
| `FlowDepth` | the flow walk reaches 2000 (TS2563) | yes |
| `InferenceCycle` | inference stops at duplicate identities on both sides | no |
| `DeeplyNested` | the relater assumes deeply nested types related | no |

A **marking** kind moves `Checker::limit_events()`, the cache mark. `Checker::limit_since(mark)` is true when the mark
moved since `mark` and the history is canonical; every cache that `too_complex_since` guarded now skips its store on
it (object, conditional and alias instantiations, unions of unions, intersections, relations, the indexed-access memo),
and so does the value-symbol type link (`get_type_of_variable_or_parameter_or_property`). Under Go's history
`limit_since` is always false, so default mode caches exactly what Go caches; the counting runs in both modes.

`InferenceCycle` and `DeeplyNested` do not mark: their stacks belong to one inference walk or one relation check, which
start empty, so the cut is a function of the two types and not of the caller. Both still read per-checker type ids
(`is_deeply_nested_type` counts an occurrence only when its id is not lower than the previous one), which is a residue
of history dependence not covered here. Both are frequent (thousands per project), and marking `InferenceCycle` would
keep every inference result containing one out of the caches.

The counts are readable after a check, for the certified-purity driver: `limits::total()` (marking kinds, process
wide), `limits::count(kind)`, `limits::snapshot()`, and per checker `limit_events()`, `limit_event_counts()` and
`limit_events_by_file()` (events charged to the file being checked when they fired). Marking kinds are added to the
process-wide count per event; `DeeplyNested` once per checked file. `TSRS_LIMIT_EVENTS=1` prints the counts and a
per-file summary on stderr.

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

Paired on one box, 10 alternating pairs, `--fast` at the default checker count, against 6fdd5f14; instructions are
`--singleThreaded` `instructions:u`:

| project | wall ratio | instructions ratio | output |
| --- | --- | --- | --- |
| t3code-server | 1.0006 | 0.9990 | identical |
| vscode | 1.0015 | 0.9994 | identical |
| mikro-orm | 1.0041 | 1.0016 | identical |
| webpack | 0.9966 | 0.9993 | identical |
| drizzle-orm | 1.0003 | 0.9994 | identical |

Limit events in default mode at 4 checkers (build 209d1f4c, every kind marking): t3code-server 0 cycles, 0 cuts, 8
variance cycles, 5,387 inference cycles; vscode 12 / 0 / 96 / 8,691; mikro-orm 160 / 35,071 / 249 / 12,138; webpack
0 / 130 / 65 / 232, 1 TS2590, 8 instantiation depth; date-fns 0 / 0 / 1 / 13; drizzle-orm 6 / 31 / 240 / 269. No
project ran without a marking event: variance cycles fire everywhere.

Reproduce (box, release build of each commit):

```sh
cd testdata/regressions/base-constraint-type-parameter-chain   # also with "files": ["b.ts", "a.ts"]
tsrs -p . --fast --pretty false --checkers 1   # tip: 1 error, this branch: 0 (2, 4, 8 checkers: 0 both orders)
TSRS_LIMIT_EVENTS=1 tsrs -p <project> --fast --noEmit --incremental false --pretty false --checkers 8
```

The symbol-type link skip (last commit, b17125e7) adds nothing measurable: single-threaded `--fast` instructions
against 6fdd5f14 are t3code-server 0.9990, vscode 0.9995, mikro-orm 1.0017, webpack 0.9992, drizzle-orm 0.9994 and
date-fns 0.9994, all with identical output.

## Reproducers

| case | tip 6fdd5f14 under `--fast` | this branch |
| --- | --- | --- |
| router reduction (`base-constraint-type-parameter-chain`), 2 file orders x 1/2/4/8 checkers | 1 or 0 errors | 0 in all 8 cells |
| sequelize d191d5be03ad root `tsconfig.json`, 1/2/4/8/16 checkers, `random:1..6` at 4, 4 runs at 8 on 2 cores | 5 distinct outputs (3,388-3,390 errors) | 2 distinct outputs (with or without one TS7022) |

On sequelize, what remains is whether resolving `models` meets the circularity at all, which depends on which
variances the checker has already computed (section 2, first bullet). The variance cache is not guarded. A variance
computation that meets a cycle marks, but an inherent variance cycle would then be computed again for every relation
that needs it.

## Not done

- A2 (dify): the instantiation-depth cut is a marking event, so instantiations built from it and the symbol type
  holding it are no longer cached, but how deep a chain goes still depends on which uncut instantiations are cached. The
  census's fix (a saturating height stored with each instantiation) is not implemented.
- A3 (sequelize): `ResolutionCycle` marks, and the symbol type that a circularity produced is no longer kept. Entering
  every cycle at its earliest declaration (`canonicalize_base_type_cycles` beyond base types) is not implemented: the
  case runs through variance windows (`resolution_start`) and would need diagnostics already reported inside the cycle
  to be withdrawn.
- Base-constraint cuts of types other than type parameters stay cached as Go caches them (see the table above).
