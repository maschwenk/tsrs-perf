# design-shared-results: copy finished results between checker threads (design and prototype, 2026-12-07)

Question: with `--fast`, 16 checkers each compute the types of the declarations their files reach, and on t3code most
of that is work another checker has already finished. Can a checker take a finished result from another checker
instead, so that the output stays byte-identical? Which results can be taken, how does a checker know at runtime,
what has to be copied, what happens to type ids, what does it cost, and what would a full version take?

Prototype: `crates/tsrs_checker/src/sharedresults.rs`, `TSRS_SHARED_RESULTS=1|shadow`, off by default and off under
Go-compatible history whatever the variable says (docs/DEBUGGING.md). Measurement build: `--features
tsrs_checker/share-trace` with `TSRS_SHARE_TRACE=<file>` (`sharetrace.rs`).

**Verdict: a narrow version works on the two target projects and changed no output anywhere it was run, but it is
not exact by construction, so it stays an opt-in research prototype.**

- It shares one category: the type of a module-level `const`/`let`/`var` without a type annotation, when the
  computation read no state older than itself and the type is made only of intrinsic and literal types, references
  to declared classes and interfaces and to tuple targets, and unions of those. The importing checker rebuilds the
  type with its own interning constructors; it never holds another checker's types.
- With it on, `--fast` wall on one m8g.4xlarge: t3code-server 1.56 s → 0.93 s (bun check 1.4.5: 1.07 s),
  opencode-core 1.70 s → 1.39 s (bun: 1.29 s). Section 6 has the tables.
- Output: byte-identical to base on the 22 catalog projects at `--checkers 1`, 4 checkers and `--fast` (16), with it on
  and in shadow mode; the conformance suite in canonical history at 4 checkers gives the same 14066 passes as base.
  Shadow mode compared every import it could make (7,512 per t3code-server run, 9,974 per opencode-core run) with
  the local result: all the same type.
- Why it is not exact by construction: importing skips the computation's other effects in the importing checker
  (intermediate types, the types of the declarations it went through, cache entries), which are then created later
  or never. Type ids reach the output in two places (section 4), so a creation order that no sequential checker could
  have had can in principle change a union's order or a recursion cutoff. Nothing in the gates hit that; nothing
  rules it out either. The fast preset already accepts the milder version of this (fewer types created, in the same
  order); this goes further.
- Cost when off: one byte compare per variable-type computation and per call resolution. Single-threaded
  instructions on the catalog in default mode: geomean +0.038% against base for the whole branch (noise ±0.01%), of
  which the conditional-type change alone measured +0.014%; wall and CPU pairs show no difference (section 6). Cost
  when on, on the projects it does not help: wall unchanged within noise, CPU +0.6-0.7% on sentry and
  supabase-studio, +0.08% single-threaded instructions.

## 1. What the trace measured

The share-trace build records one span per computed variable/parameter/property type and per inferred return type:
checker, the file being checked, declaration, start, end, types created. On t3code-server `--fast` (16 checkers),
analysed with `shareanalyze.py` (in the run's scripts):

- Over the whole run, the outermost spans add up to 7.94 s of checker time; 4.44 s of it is spans whose declaration
  another checker had already finished before the span started (56%).
- `binCli.ts` is the file the critical path ends on. Its checker spends 954 ms in its window, of which 731 ms (77%) is
  declarations another checker had finished first. 476 ms of those have results made only of declaration-anchored
  types (the prototype's category before tuples were added).
- The declarations recomputed on the most checkers are Effect layers and RPC groups (`layerRuntimeDependencies` and
  `layerPullRequestService` in `server.ts`, `ServerWsRpcGroup` in `ws.ts`, the MCP toolkits' `handlers`).

So the ceiling for this project is large: the last checker to finish mostly repeats finished work.

## 2. Which results are history-independent, and how a checker tells at runtime

A result is safe to take if any checker computing it at any point would get a type that rebuilds to the same object,
and the computation has no effect that the output can see. The checker cannot prove that in general, but it already
tracks every way a result can depend on history, for its flow memo (notes/flow-memo.md): each such read "taints" the
open flow frames. The prototype wraps the computation in a transparent flow frame and adds a few counters:

| source of history dependence | where | detection | treatment |
| --- | --- | --- | --- |
| an outer call's signature is being resolved and is asked for again (re-entry returns `resolvingSignature` or a non-final contextual type) | `getResolvedSignature`, `getContextualTypeForArgumentAtIndex` | a stack of calls being resolved; re-entry records the stack index | unclean only if the index is below the stack height at entry (the outer call began before the computation) |
| a flow loop's in-process (incomplete) types | `getTypeAtFlowLoopLabel` | the loop's stack serial, compared with the flow memo serial at entry | unclean only if the loop began before the computation |
| the flow depth limit (2000) or the inlining level limit | flow.rs | event bits | unclean if the depth limit fired, or the inline limit fired with inlining already in progress at entry |
| a `flowTypeCache` read | flow memo | `FLAG_TYPE_CACHE` from the frame | unclean |
| a circular or in-progress type resolution | `pushTypeResolution` | `resolution_cycles` counter | unclean |
| a diagnostic, or TS2590 | `add_diagnostic`, the too-complex report | counters | unclean (the importer would not report it) |
| an emptiness answer for an object type whose members were not resolved yet | `isEmptyAnonymousObjectType` | event bit | accepted; shadow mode checks it |

The flow memo itself is stricter: it treats any re-entry and any loop read as tainting, including those that began
inside the computation. For a whole declaration that is too strict: most re-entries are inner calls of the
initializer itself, which the importer's computation would re-enter the same way, so the prototype counts only
calls and loops that began before the computation.

Results outside the prototype's category but history-independent under the same test: inferred return types of
functions, types of parameters and properties, declared types of aliases, resolved signatures. Their results are
mostly anonymous object types, instantiations and signatures, which cannot be described by declaration anchors
(section 7).

## 3. What is copied, and what is not

Copied: only the result, as a post-order description (`Desc`): intrinsic type (one of 20, by index), string or
number literal (value and freshness), the declared type of a declaration, a reference to a declaration's type with
arguments, a tuple target (element flags, readonly) with arguments, a union of members. Declarations are shared AST
nodes, so the description holds their addresses. The importer resolves each anchor with
`get_symbol_of_declaration` and `get_declared_type_of_symbol`, and builds with `get_string_literal_type`,
`get_number_literal_type`, `get_fresh_type_of_literal_type`, `create_type_reference`, `get_tuple_target_type` and
`get_union_type`. Each of those interns, so the result is the same object the importer's own computation would have
ended at. A description is published only if the anchor resolves back to the same declared type in the publisher
(`shared_results_anchor`).

Not copied: everything else the computation would have done in the importer. The types of the declarations it went
through (they are computed, or imported, when the importer needs them), node and symbol links of the initializer,
resolved signatures of its calls, relation, instantiation and flow caches, intermediate types, instantiation counts.
The store is keyed by (program, declaration), one program at a time (`join`).

## 4. Type ids and creation order

A type's id is the checker's creation counter (`type_count`, checker_12.rs). Ids reach the output in two places:

- `compare_types` (utilities.rs), which orders union members: by flags, by names, by type-specific data, and by id
  only when all of those tie;
- `is_deeply_nested_type` (relater_1.rs), whose recursion cutoff counts only types with increasing ids.

An import creates, at the moment the computation would have run, the result's types that do not exist yet in the
importer, in description post order. The local computation would have created the same result types (interning)
plus its intermediates, in its own order. So after an import:

1. the result types exist with ids in post order rather than the computation's order;
2. the intermediates and the types of visited declarations do not exist; if needed later they get later ids.

The fast preset already accepts (2) when nothing is created out of order (the instantiation skips in docs/USAGE.md and
notes/perf-cond-discriminant.md create fewer types; every type that is still created keeps its relative order). (1)
and the later creation of visited declarations' types are new: the importer's history is no longer one that a
sequential checker could have had. The gates show no output change; they cannot show there is none.

The prototype does not renumber. What renumbering would have to reproduce: the importer's sequence of new ids is
the publisher's creation sequence for this computation, minus the types that already exist in the importer. A full
version would record that sequence in the publisher (every created type with its structure and the cache key it was
created under: intern table, instantiation cache, relation-driven instantiation) and replay it in the importer,
looking each record up in the importer's own tables and creating only the misses, in order. If the computation is
history-independent, that produces the same new types in the same order as running it, so ids stay those of a
sequential history. The limit is the condition itself: a record is valid only if what the computation creates does
not depend on what already exists, and caches make it depend (an instantiation cache hit in the importer skips the
creation of everything inside it, so the replay has to skip the same subtree). That needs cache hits recorded as
subtree boundaries in the publisher's log and checked in the importer.

## 5. The prototype

- `join` (checker creation): mode from the environment, off under Go-compatible history; the first checker of a
  program after the previous program's checkers are gone empties the store; a second program alive at the same time
  runs without sharing.
- `shared_results_enter` (before `getTypeOfVariableOrParameterOrProperty`'s worker, eligible declarations only):
  import if the store has a description, the mode is on and the symbol's type is not being resolved on this
  checker's stack; otherwise open the frame and save the counters.
- `shared_results_exit` (after the worker): the clean test (section 2); in shadow mode, build any stored
  description and panic unless it is the same type; if nothing is stored, publish a description or a "not
  describable" marker. An unclean result is not stored, so another checker can still publish it.
- The worker keeps its single call site; the off path is one byte compare and a branch.

`TSRS_SHARED_RESULTS_LOG=1` prints each publishing decision with its reason; `TSRS_SHARED_RESULTS_STATS=1` prints
totals at exit.

## 6. Measurements

All on one m8g.4xlarge per table (16 vCPU, Graviton 4), release builds (`build.sh release`) of base 3b58c21e5 and
the final commit 2ec1034fe; ratios are medians of per-round ratios, intervals from sign-test order statistics.
"final" includes the conditional-type change (notes/perf-cond-discriminant.md); "+ sharing" is the same binary
with `TSRS_SHARED_RESULTS=1`.

**Target projects, `--fast`** (30 paired rounds in two runs of 15, arms rotating; bun check 1.4.5 on the same box):

| project | base | final | final + sharing | bun check |
| --- | --- | --- | --- | --- |
| t3code-server wall | 1.56 s | 1.21 s | 0.93 s | 1.07 s |
| t3code-server CPU | 11.6 s | 10.8 s | 9.9 s | 13.0 s |
| t3code-server peak RSS | 1,489 MB | 1,453 MB | 1,376 MB | 1,068 MB |
| opencode-core wall | 1.70 s | 1.68 s | 1.39 s | 1.29 s |
| opencode-core CPU | 17.8 s | 17.6 s | 16.1 s | 9.6 s |
| opencode-core peak RSS | 2,051 MB | 2,051 MB | 1,907 MB | 739 MB |

| ratio (wall) | t3code-server | opencode-core |
| --- | --- | --- |
| final / base | 0.774 (0.766..0.784) | 0.994 (0.983..0.994) |
| final + sharing / base | 0.597 (0.592..0.604) | 0.828 (0.819..0.831) |
| final + sharing / final | 0.769 (0.762..0.775) | 0.827 (0.820..0.833) |
| final / bun | 1.130 (1.120..1.142) | 1.302 (1.295..1.312) |
| final + sharing / bun | 0.868 (0.860..0.872) | 1.078 (1.070..1.092) |

The same box ran 10% faster an hour earlier (base t3code-server 1.40 s, bun 0.98 s); the ratios were the same within
their intervals (final + sharing / base 0.607, bun / base 0.697), so only ratios from one run compare.

`binCli.ts` per-file time in a 16-checker t3code-server run (`TSRS_FILE_TIMES`, 9 runs each, median): base 1.272 s,
final 0.916 s, final + sharing 0.562 s.

**Catalog, `--fast`, base vs final + sharing** (8 pairs; wall and CPU have 10 ms resolution, so projects under
0.5 s move in steps of 2-12%): t3code-server 0.601 (0.596..0.610), opencode-core 0.825 (0.821..0.833); every other
project's wall interval includes 1.000. CPU is up slightly on some: sentry 1.006 (1.001..1.012), supabase-studio
1.007 (1.003..1.013), playwright 1.020 (1.006..1.024, 0.15 s). An earlier run of the same comparison (28fc8d590)
had lobehub at 1.008 (1.002..1.017); this one 1.000 (0.990..1.010). Geomean of medians: wall 0.970, CPU 0.994,
peak RSS 0.995.

**Single-threaded instructions** (22 projects, `--fast --singleThreaded`, where one checker has nobody to share
with): final + sharing / base geomean 0.99723, against 0.99643 for final alone, so the bookkeeping costs about
+0.08%; per project -0.02..+0.25% except t3code-server.

**Off (the default).** Default-mode single-threaded instructions, final / base: geomean 1.00038, every project
+0.02..+0.07% except mui-docs (-0.01%); the measurement's own noise (base against a copy of itself) is ±0.01% per
project. Not from the checker struct growing (base with the same added fields: ±0.00%), not from the event writes
at the taint sites (removing them: no change); the conditional-type change alone is +0.014%, and the rest is in the
off-mode branches of call resolution and variable-type computation. Wall pairs in default mode: geomean 1.0036 (one
8 ms project at 1.062), CPU 1.0007; no interval excludes 1.000 except two peak-RSS ratios on projects under 0.15 s.

**Exactness.** Output byte-identical to base on all 22 projects at `--checkers 1`, 4 checkers and `--fast`
(16), with sharing on and in shadow mode. Conformance suite plus tsrs_cli integration tests, canonical history at 4
checkers: 14066 passes, 0 differences, 131/131 integration tests, the same as base, with sharing on and in shadow
mode. Shadow mode on the two targets (28fc8d590, before the last two commits moved the code out of line): 7,512
(t3code-server) and 9,974 (opencode-core) imports checked equal per run, none different.

**Development path** (screen builds, t3code-server `--fast`, base 1.43 s on that box): the first version (variables
only, intrinsic, literal, reference and union results, any taint unclean) 1.05 s; counting only state older than
the computation, letting a later clean computation publish and adding tuple references: 0.88 s. opencode-core had
no gain with the first version (1.68 s against 1.67 s) and 0.83× with the final one.

## 7. What blocks the rest

Publishing decisions on one logged t3code-server `--fast` run of e346ab668 (same logic as the final commit; counts
over all 16 checkers; a declaration can appear once per checker that computed it before anyone published it; the
final commit's totals on another run: 6,471 imported, 4,003 published, 1,982 not clean, 7,044 not describable):

| outcome | count |
| --- | --- |
| imported | 6,458 |
| published | 4,005 |
| not describable: anonymous object type | 6,459 |
| not describable: intersection 260, alias 137, mapped type 126, union origin 41, other 5 | 569 |
| not clean: re-entered an outer call | 1,871 |
| not clean: flow type cache | 81 |
| not clean: diagnostics | 7 |

On opencode-core: 8,818 imported, 1,558 published, 5,306 not clean, 4,676 not describable.

The two large groups are results that are anonymous object types (object literals, `Layer.effect(...)` results
whose type is an instantiated anonymous type, `as const` objects) and declarations computed while an outer call is
being resolved (a module-level `const x = f(...)` whose initializer is checked as part of resolving another call
first).

## 8. What a full version takes

1. **More of the result graph.** Anonymous object types need their members: symbols with declarations and types,
   signatures, index infos, recursively. Either a structural description with symbol anchors (members of an object
   literal are anchored by their property declarations) or the record/replay log of section 4.
2. **Exact creation order.** The record/replay with renumbering of section 4, including cache-hit subtree
   boundaries, and the node/symbol links the computation filled (the importer would otherwise compute them later, out
   of order, when it checks those nodes or reaches those declarations).
3. **Outer-call re-entry.** Results computed under an outer call's resolution depend on it; they could be published
   when computed at the top level by some checker (the prototype already lets a later clean computation publish),
   or computed eagerly in a clean context before the outer call. The second changes the importer's order again.
4. **Other kinds.** Inferred return types and parameter types (the trace's `R` spans) have the same clean test; their
   results are mostly signatures and anonymous types, so they depend on 1 and 2.
5. **Claiming.** Two checkers that need the same declaration at the same time both compute it. A claim with waiting
   would save that work but can deadlock across checkers through resolution cycles; a claim without waiting (compute
   anyway, first publisher wins) is what the prototype does.
6. **Proof.** A written argument that the clean test is complete (every history-dependent read is one of the
   tracked sources), the shadow mode run over the conformance suite and a large corpus, and the creation-order gate
   of 2.

Items 1 and 2 are most of the work: in effect a serializer for the checker's type graph and a replayer that
reproduces the checker's creation decisions, the same scale as the shared type layer that
notes/design-shared-type-layer.md declined. The difference from that design is that nothing here is shared at read
time: each checker owns all its types, so the read path costs nothing for checkers that do not import.

## 9. Reproduce

Box scripts and raw results: `~/Developer/tsrs-vs-bun-check-20261207/opus/` on the machine that ran this (not in the
repository). The share trace: build with `--features tsrs_checker/share-trace`, run t3code-server with
`TSRS_SHARE_TRACE=/tmp/t.tsv --fast`, then `shareanalyze.py /tmp/t.tsv binCli.ts`.
