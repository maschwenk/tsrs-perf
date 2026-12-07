# design-copy-in-shared-results: copying finished history-independent results across checker threads, with zero read-path tax (prototype + measurements, 2026-12-07)

Earlier notes rejected sharing live checker objects between threads (`notes/design-shared-type-layer.md`,
`notes/spike-shared-graph.md`, `notes/perf-checker-processes.md`, `notes/perf-shared-checker.md`,
`notes/mem-per-checker-duplication.md`). The frozen shared graph failed on two floors: its read path
alone added +2.6% single-threaded instructions even with nothing shared (over the 1% kill bar), and
freezing a seed added +9..+11% wall time on `t3code-server`.

`notes/design-shared-type-layer.md` (section 2) wrote that giving every checker the exact objects and
ids its own sequential history would create "would have to replay that checker's creation sequence,
which means running that checker." That argument assumes object creation is most of the cost. A work
census of `t3code-server`'s cold `binCli.ts` closure showed evaluation dominates creation
(`resolveCall` 78% incl, `inferTypeArguments` 70% incl, `getConditionalType` 16% self,
`structuredTypeRelatedTo` 13% self, `getFlowTypeOfReference` 12% self).

This note designs, implements behind `TSRS_SHARED_RESULTS=0|1|shadow` (off by default), shadow-tests,
and measures the copy-in alternative:

1. Checker A evaluates a history-independent instantiation normally in its own private arena, proves
   at runtime that evaluation touched no history-dependent state, and publishes a canonical DAG of the
   result into a program-scoped store.
2. Checker B, at the exact cache miss where its own sequential history would evaluate the same key,
   copies the DAG into its own private arena through its own constructors and interning maps, giving
   every new type a sequential `TypeId` in its own creation order.
3. Normal type reads never touch the store and carry zero branches: every type checker B holds lives
   exclusively in checker B's arena.

**Verdict: exactness and zero read-path tax both hold, but the prototype is a slight net loss on wall
time, CPU, and memory — do not enable by default or expand to a full shared-object copy-in layer.**

- **Read-path tax: eliminated.** In the release build, compiling the prototype in with
  `TSRS_SHARED_RESULTS=0` changes single-threaded instructions by **-0.056% geomean** (`0.99944`,
  range `-0.265%` to `+0.287%`, 21 of 22 projects at or below `1.00000`) across all 22 catalog
  projects (against the `+2.6%` R1 floor of the frozen-pointer design).
- **Exactness: holds across the full catalog and conformance suite.** In `TSRS_SHARED_RESULTS=shadow`
  mode (which materializes every hit and also computes locally from scratch, panicking on any
  difference), all 22 catalog projects pass (`375,923` shadow checks, `0` panics), the full
  conformance suite + integration tests pass (`14,077` pass, `0` diffs, `integration=ok`), 4-checker
  shadow conformance passes with `0` panics, and `TSRS_SHARED_RESULTS=1` produces byte-identical
  diagnostics to base on all 22 projects at 4 checkers and `--fast` (16 checkers).
- **Speed and memory: measured net negative across the catalog, with one striking exception (`drizzle-orm`).**
  With `TSRS_SHARED_RESULTS=1` on the release build:
  - `t3code-server --fast` (16 checkers, 10 quads): wall **`+1.53% [+0.94%, +2.13%]`** (`1.057s -> 1.071s`),
    CPU **`+1.30% [+0.40%, +2.21%]`** (`9.69s -> 9.85s`), peak RSS `1478 -> 1477 MB`; `binCli.ts` cold
    time `803.3 -> 811.2 ms` (`+0.76%`).
  - `opencode-core --fast` (16 checkers, 10 quads): wall **`+0.73% [-0.07%, +1.54%]`** (`1.487s -> 1.502s`),
    CPU **`+0.81% [+0.41%, +1.21%]`** (`16.01s -> 16.18s`), peak RSS `2067 -> 2070 MB`.
  - 22-project catalog (default 4 checkers, 5 alternating triples): geomean wall **`+1.22% [+0.99%, +1.45%]`**,
    geomean CPU **`+1.34% [+1.10%, +1.57%]`**, peak RSS `-51 MB` on `drizzle-orm` to `+86 MB` on
    `lobehub` (typically `+1..+41 MB` from the shared store).
  - Standout exception: **`drizzle-orm`** (4 checkers) improves **`-12.30% [-13.17%, -11.43%]`** wall,
    **`-9.62% [-10.38%, -8.86%]`** CPU, and **`-51 MB` (`-14.0%`)** peak RSS — showing copy-in *does*
    pay off when individual shared evaluations are very expensive relative to key encoding, while
    losing up to `+7.01%` (`cal-diy`) where most lookups are cheap misses.
- **Why it loses overall:** even though hits skip hundreds of thousands of nested instantiations
  (`641,130` on `t3code-server`, `582,195` on `opencode-core`), four structural costs outweigh the
  savings on 19 of 22 projects:
  1. **Simultaneous cold start at `t = 0`.** All 16 checkers hit the same cold Effect/Schema/RPC
     instantiations concurrently before any producer publishes, so early work is still duplicated
     and hit multiplicity is only `1.93` hits/publish on `t3code-server` (`4.59` on `opencode-core`)
     rather than `15`.
  2. **Miss-path key encoding.** Local `ConditionalRoot.instantiations` / `TypeAliasLinks.instantiations`
     misses are keyed by a packed `u64` of local `TypeId`s (~10 ns). Cross-checker lookups must
     canonicalize argument DAGs into program-stable `P<Node>`/`P<Symbol>` keys and sort union
     constituents structurally (`106.32 ms` across 16 threads on `t3code-server`, `137.71 ms` on
     `opencode-core`), even after a 4,096-bit lock-free Bloom filter and a per-checker
     uncanonicalizable-type negative cache.
  3. **Post-Route-1 shrinking target.** After Route 1's exact single-thread fixes (especially
     distributive conditional union indexing in `checker_11.rs`, which already eliminates the
     `178 x 178` Effect RPC scan locally), the remaining pure conditional and alias instantiations
     are smaller per hit, so encode + lock + materialize + publish overhead (`189.37 ms` CPU across
     16 threads on `t3code-server`, `259.02 ms` on `opencode-core`) slightly exceeds the saved work.
  4. **Downstream work stays private.** Most CPU on `t3code-server` and `opencode-core` is member
     resolution, relation checking, flow analysis, and generic call inference (`>65%`), not
     conditional/alias shell construction. Copying shells cannot prevent consumers from re-running
     member resolution and relation checks, and copying resolved member/signature graphs would
     multiply serialization, lock, and allocation costs (section 6).

---

## 1. Position relative to earlier sharing attempts

| note | design | read-path tax (off) | exactness | wall (multi-checker) | memory |
| --- | --- | ---: | --- | ---: | ---: |
| `perf-checker-processes.md` | warm checker + `fork()` N children | 0% | byte-identical | +4.5..+8.6% (Linux) | -0.2..-1.9 GiB |
| `perf-shared-checker.md` | read-mostly library subsystem | n/a (not built) | low risk for decls only | 3.6% of S (too small) | small |
| `spike-shared-graph.md` / `design-shared-type-layer.md` | frozen shared arena + per-fork overlays | **+2.6% instr** (R1 kill) | E-default (history arg) | +6..+16% (FA); est. +3..+11% late freeze | -5.7..-14.4% |
| **this note (`TSRS_SHARED_RESULTS`)** | **copy-in canonical DAGs, private arenas** | **-0.056% instr (22-proj geomean)** | **E-default (shadow-verified, 375,923 checks)** | **+1.22% geomean (22 proj, 4 chk; drizzle -12.3%, cal-diy +7.0%); +1.53% (t3code `--fast`)** | **-14% (`drizzle-orm`) to +2.6% (`mikro-orm`)** |

The frozen-pointer design failed because sharing pointers forces every checker read to ask "is this
object frozen and do I have a private overlay value?". Copy-in removes that question completely: every
object a checker ever touches is private to its arena. The price moves entirely from reads to
**cross-checker boundary crossings** (key encoding, shard lock, DAG materialization, and publish).

---

## 2. Which result categories are history-independent, and runtime detection

A checker computation `f(args) -> result` is shareable by copy-in if and only if:

1. **Inputs and outputs have program-stable canonical identities** (AST `P<Node>`, non-transient binder
   `P<Symbol>`, literal values, and flags — never checker-private `TypeId`s or transient checker
   symbols).
2. **Evaluation depends only on program state and its inputs**, not on what the producer checker
   happened to check earlier or on ambient call-stack state.
3. **Evaluation emits no side effects** that a consumer would miss by skipping the body (diagnostics,
   TS2589/TS2590 complexity budgets, or non-local link mutations that escape the returned type).

### 2.1 Result categories

| category | history-independent? | shareable by copy-in? | notes |
| --- | --- | --- | --- |
| **Conditional-type instantiations** (`get_conditional_type_instantiation_ex`) | **Yes, when pure** | **Built (`cond`)** | High fan-out in Effect/Zod/tRPC utility types; naturally keyed by `(ConditionalRoot.node, args, alias, for_constraint)`. |
| **Type-alias instantiations** (`get_type_alias_instantiation`) | **Yes, when pure** | **Built (`alias`)** | Wraps mapped/union/intersection/conditional bodies; keyed by `(alias_symbol, args, alias)`. |
| **Declared types of `.d.ts` interfaces/classes/enums/type params** | Mostly yes (after global augmentation merge) | Implicitly reused as leaves | Cheap to create once per checker; `perf-shared-checker.md` measured all library declarations at only 3.6% of S. |
| **Mapped-type / anonymous-object instantiations** (`get_object_type_instantiation`) | Only the unpopulated shell (target decl + outer-param args + alias) | **Built as result/key nodes** (`InstantiatedObject`) | The shell is tiny; its resolved members are lazy and depend on member resolution (`members_resolving`). |
| **Generic call inference** (`infer_type_arguments`) | Sensitive to contextual types, `CheckMode`, relation cache "maybe" entries, and inference priority state | **No** (in prototype) | Keys are call signatures + argument types + contextual type + flags; high miss diversity across call sites and heavy relation-cache coupling. |
| **Type relations** (`is_related_to`) | **No** in general | **No** | Relation caches store `Maybe` / recursion-cutoff outcomes whose truth depends on active relation stacks and `is_deeply_nested_type` id ordering. |
| **Control-flow types** (`get_flow_type_of_reference`) | **No** | **No** | Local to a single file/function; never repeated across distinct files on different checkers. |
| **Resolved object members / signatures** (`resolve_structured_type_members`) | Only when cycle-free and outside `base_types_depth` | **No** (section 5) | Produces transient checker symbols, signatures, parameter lists, and index infos that reference back into the checker's link stores. |

### 2.2 Runtime history-independence detection

Static classification of a declaration alone is insufficient: even a `.d.ts` conditional type can hit
a resolution cycle, exceed the instantiation depth/count budget, read a flow-sensitive expression
type (via `typeof x`), or trigger a TS2590/TS2589 diagnostic depending on caller context.

The prototype therefore uses a **two-sided runtime purity guard** (`PublishGuard` in
`crates/tsrs_checker/src/sharedresults.rs`):

**Entry gate (`can_use_shared_results_now`, checked before both lookup and publish):**
- `base_types_depth == 0` — not inside class/interface base-type resolution;
- `members_resolving == 0` — not inside structured member resolution (where partially-resolved object
  shells exist on the stack);
- `instantiation_stack.len() < 20` and `instantiation_count < 1_000_000` — far from the TS2589
  instantiation depth/count cutoffs, so the evaluation cannot have been truncated by caller depth;
- `variance_type_parameter.is_none()` — not inside variance probing;
- `serialization_level == 0` and `inline_level == 0` — not inside type-node serialization;
- `skip_direct_inference_nodes.is_empty()` — not inside contextual inference suppression;
- `shared_results_state.materializing == 0` — no re-entrant lookup/publish while copying a DAG in.

**Exit gate (diff against `EffectMark` + transparent `FlowFrame` captured at entry):**
- `diagnostic_adds == mark.diagnostic_adds` — evaluation reported zero diagnostics;
- `too_complex_reports == mark.too_complex_reports` — no TS2590 union/intersection complexity cap;
- `resolution_cycles == mark.resolution_cycles` — no `push_type_resolution` cycle encountered;
- `members_reset_epoch == mark.members_reset_epoch` — no in-progress member reset;
- `union_front_cache.impure == mark.impure` — no unshareable/impure union-front state touched;
- `flow_memo.end_transparent(flow_frame)` returns `taint.is_pure()` and `flags & FLAG_TYPE_CACHE == 0`
  — evaluation did not depend on any flow-narrowed or value-cache-sensitive expression type;
- `can_use_shared_results_now()` still holds at exit;
- **Work floor**: `(total_instantiation_count - mark.total_instantiation_count) + (type_count - mark.type_count) >= min_work`
  (default `min_work = 2`), so trivial 1-step hits are not serialized or inserted.

If any check fails, the result is kept in the producer's local cache as normal and simply not
published (`PUB_SKIP_IMPURE` / `PUB_SKIP_LOW_WORK`).

---

## 3. What must be copied — and two subtle exactness bugs caught by shadow mode

Nothing is shared by pointer across checker arenas. Both lookup keys (`CanonKey`) and published
results (`CanonEntry`) are flat post-order DAGs of `CanonNode` values (`MAX_ENCODE_NODES = 256`,
`MAX_ENCODE_DEPTH = 32`) referencing only immutable program-arena handles (`P<Node>`, non-transient
binder `P<Symbol>`) and plain values:

- **Singletons (22 intrinsics):** `any`, `unknown`, `string`, `number`, `bigint`, `boolean`,
  `symbol`, `void`, `never`, `undefined`, `null`, `object`, regular/fresh `true`/`false`, widening
  `undefined`/`null`, `missing`, `optional`, `empty_object`, `empty_type_literal`. (Excluded:
  `error_type`, `wildcard_type`, `auto_type`, `silent_never_type`, `unresolved_type`.)
- **Literals:** `StringLiteral`, `NumberLiteral` (exact `f64::to_bits()`), `BigIntLiteral`, and
  `EnumLiteral` — each carrying its `fresh` bit (`is_fresh_literal_type`).
- **Declared roots:** `DeclaredEnum(P<Symbol>)`, `UniqueESSymbol(P<Symbol>)`,
  `DeclaredTypeParam(P<Symbol>)`, `ThisTypeParam(P<Symbol>)`, `DeclaredInterface(P<Symbol>)`,
  `SymbolValueType(P<Symbol>)` (verified against `value_symbol_links.resolved_type`).
- **Structural composites:** `TupleTarget` (`element_infos` + `readonly`), `TypeReference`
  (non-deferred only: `node.is_none()`, concrete `resolved_type_arguments`), `Union` (only
  `origin.is_none()`), `Intersection`, `Index` (`keyof` + `IndexFlags`), `IndexedAccess`
  (`AccessFlags` + optional `CanonAlias`), `TemplateLiteral`, `StringMapping` (`Uppercase<T>`, etc.).
- **AST-backed object/mapped shells:** `TypeNodeObject(P<Node>)` (uninstantiated `TypeLiteral`,
  `MappedType`, `FunctionType`, or `ConstructorType` whose `type_node_links.resolved_type == t`) and
  `InstantiatedObject { decl, args, alias }` (re-instantiating `decl` over its
  `outer_type_parameters` with `args`).

Every `CanonAlias` carries `(P<Symbol>, Box<[CanonId]>)`. Any type outside this set — transient
symbols, object/array literals, anonymous objects without a single `TypeNode` declaration, deferred
type references, unreduced conditionals, substitution/reverse-mapped/evolving-array types — fails
encoding and is recorded in the checker's per-checker `uncanon: FxHashSet<P<Type>>` negative cache so
repeated lookups bail out in O(1).

### Subtle exactness bugs caught by 22-project shadow mode

Running `TSRS_SHARED_RESULTS=shadow` over all 22 catalog projects immediately caught two real
edge cases that unit tests and single-project smoke runs missed:

1. **`string & {}` autocomplete-trick intersections (`IntersectionFlags::NoSupertypeReduction`).**
   `get_type_from_intersection_type_node` (`checker_12.rs:1244-1260`) passes
   `IntersectionFlags::NoSupertypeReduction` specifically for 2-member intersections of
   `empty_type_literal_type` with `String | Number | BigInt` or a pattern `TemplateLiteral` (e.g.
   csstype's `BgSize<TLength>`, `BgPosition<TLength>`, `OpenString<K>`, `StringLiteralUnion<...>`).
   Materializing `CanonNode::Intersection` with `IntersectionFlags::None` collapsed `string & {}`
   into `string`, changing `Border<0 | (string & {})>` to `Border<string | 0>` and dropping
   `ObjectFlags::ContainsIntersections` on enclosing unions across 10 of 22 projects. Reapplying
   the exact 2-member `NoSupertypeReduction` rule during materialization fixed all 10 projects.
2. **Cloned `TypeParameter` identity (`mikro-orm`).** `clone_type_parameter` creates a distinct
   `TypeParameter` whose `symbol()` still points to the original declared `TypeParameter` symbol,
   with `target = None`, `mapper = None`. Encoding any `TypeParameter` solely by `t.symbol()` aliased
   the clone back onto `get_declared_type_of_type_parameter(sym)`. Verifying
   `declared_type_links.get(sym).declared_type.get() == Some(t)` before encoding
   `DeclaredTypeParam`, `ThisTypeParam`, `DeclaredInterface`, `DeclaredEnum`, and `EnumLiteral`
   (and `unique_es_symbol_types.get(&sym) == Some(t)` for `UniqueESSymbol`) closed this completely.

After both fixes, shadow mode passed **375,923 / 375,923 checks across all 22 catalog projects**
with **0 panics**, plus `conform-fast.sh` (`14,077` pass, `0` diffs, `integration=ok`) and 4-checker
conformance (`0` panics).

---

## 4. How renumbering reproduces creation order with zero read-path tax

Why did `design-shared-type-layer.md` section 4 worry about `TypeId`s? Because `TypeId`s reach output
in two places:
- the final tie-breaker of `compare_types` (`utilities.rs:768`), which orders union constituents when
  structural keys tie;
- the increasing-id rule in `is_deeply_nested_type` (`relater_1.rs:1083`), which guards recursive
  relation and inference depth.

Copy-in preserves tsrs's **E-default** contract without any read-path indirection:

1. **Lookup-key independence from local `TypeId`s.** Because two checkers may assign different local
   `TypeId`s to equivalent union members, `Encoder` with `for_key = true` hashes each encoded child
   structurally (independent of `TypeId`), sorts union constituents by structural hash, and
   `canonicalize_key` re-indexes the key DAG in canonical DFS order. Two checkers with different
   traversal histories thus produce byte-identical `CanonKey`s.
2. **Consumer materialization in post-order.** `CanonEntry.nodes` is stored in post-order (children
   before parents, preserving the producer's constituent order for `for_key = false`). On a hit, the
   consumer walks `entry.nodes` from `0..len` and calls **its own** checker constructors
   (`get_string_literal_type`, `get_declared_type_of_class_or_interface`,
   `create_type_reference_ex`, `get_union_type_ex`, `get_intersection_type_ex`,
   `get_object_type_instantiation`, etc.):
   - Types the consumer already created are returned directly from its own interning maps with their
     existing `TypeId`s.
   - Types the consumer has not yet created are allocated in its own arena and numbered sequentially
     from its own `self.type_count` — children before parents, monotonically increasing, exactly as
     if the consumer had just constructed that type tree itself.
   - The returned root `P<Type>` is then stored in the consumer's local `root.instantiations` or
     `links.instantiations` cache, so subsequent hits on that checker are ordinary local cache hits.
3. **Zero read-path tax.** Because nothing in any consumer's arena ever points into a shared region:
   - No `ShCell` / `OvCell` / dirty bitmap / frozen-window address check exists on any type field.
   - All 27 link stores, all interning maps, and all instantiation tables stay single-level private
     structures.
   - When `TSRS_SHARED_RESULTS=0` (default), `Checker::shared_results_state` is `None`. Only two
     miss-path sites (`get_conditional_type_instantiation_ex` in `checker_11.rs` and
     `get_type_alias_instantiation` in `checker_12.rs`) test `self.shared_results_state.is_some()`
     before calling `#[cold] #[inline(never)]` enter/exit hooks (with guards kept on heap stacks
     inside `CheckerSharedState`, adding zero `Drop` glue and only a 1-byte `u8` token on the hot
     stack frame).

---

## 5. Measured costs (release build, `m8g.4xlarge`)

All numbers below are from full fat-LTO release builds (`build.sh ... release`, `codegen-units = 1`,
`lto = "fat"`) on one quiet `m8g.4xlarge` (Graviton4, 16 vCPU Neoverse-V2, 64 GiB, Ubuntu 24.04),
with `--noEmit --incremental false --pretty false`, alternating order on every pair/triple/quad.

### 5.1 Off-mode floor (`route1-release` vs `final-release` with `TSRS_SHARED_RESULTS=0`)

Comparing the full fat-LTO release build at `9637d8ae4` (`route1-release`, before the Route 2 commit)
against `10ae9a63d` (`final-release`, with `TSRS_SHARED_RESULTS=0`) via `ab-count-par.sh` across all
22 catalog projects (single-threaded user-space `instructions:u` + 1-checker and 4-checker output
identity):

- **Geomean instruction ratio:** **`0.99944`** (`-0.056%`), **`output_differences = 0`**.
- **21 of 22 projects** range from `0.99735` (`mikro-orm`, `-0.265%`) to `0.99991` (`date-fns`,
  `-0.009%`), including `t3code-server` (`0.99957`, `-0.043%`) and `opencode-core` (`0.99908`,
  `-0.092%`). Only `supabase-studio` moves slightly positive (`1.00287`, `+0.287%`, attributable to
  fat-LTO inlining layout on `get_type_alias_instantiation`, well below the 0.5% pass bar and 1% kill
  bar of `design-shared-type-layer.md` section 5.3).
- Compared to the frozen-pointer R1 floor (`+2.6%` single-threaded instructions with nothing shared),
  keeping every checker's arena private completely removes the read-path tax.

### 5.2 On-mode cost and work saved on `t3code-server` and `opencode-core` (`--fast`, 16 checkers)

Ten alternating quads per project (`base-release`, `final-release` off, `final-release` on, `bun 1.4.5`)
without `STATS=1` (0 output diffs in every pair), followed by one `STATS=1` release run for timing
breakdown:

| project (`--fast`, 16 checkers) | off wall / CPU / RSS | on wall / CPU / RSS | on vs off wall (95% CI) | on vs off CPU (95% CI) |
| --- | --- | --- | ---: | ---: |
| `t3code-server` | `1.057s` / `9.69s` / `1478 MB` | `1.071s` / `9.85s` / `1477 MB` | `+1.53% [+0.94%, +2.13%]` | `+1.30% [+0.40%, +2.21%]` |
| `opencode-core` | `1.487s` / `16.01s` / `2067 MB` | `1.502s` / `16.18s` / `2070 MB` | `+0.73% [-0.07%, +1.54%]` | `+0.81% [+0.41%, +1.21%]` |

On `t3code-server`'s critical-path file (`binCli.ts` cold check time via `TSRS_FILE_TIMES`, 5
alternating triples at 16 checkers), `TSRS_SHARED_RESULTS=1` moves median wall time from `803.3 ms`
to `811.2 ms` (`+0.76% [+0.28%, +1.24%]`).

Release `TSRS_SHARED_RESULTS_STATS=1` breakdown (totals summed across all checker threads):

| config | lookups (cond / alias) | hits (cond / alias) | publishes | hits/pub | insts / types saved | nodes copied | key_encode ms | lookup_lock ms | materialize ms | publish ms | total overhead ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `t3code-server --fast` (`w=2`) | 522,516 / 15,458 | 28,381 / 3,333 | 16,470 | 1.93 | 641,130 / 113,947 | 90,420 | 106.32 | 26.99 | 22.30 | 33.76 | **189.37** |
| `t3code-server` (4 chk, `w=2`) | 295,910 / 7,376 | 12,561 / 1,274 | 17,104 | 0.81 | 259,831 / 35,098 | 44,678 | 77.05 | 16.54 | 9.66 | 29.83 | **133.08** |
| `opencode-core --fast` (`w=2`) | 842,989 / 39,013 | 47,394 / 5,112 | 11,446 | 4.59 | 582,195 / 81,317 | 132,608 | 137.71 | 42.23 | 32.54 | 46.54 | **259.02** |
| `opencode-core` (4 chk, `w=2`) | 274,921 / 12,155 | 12,065 / 1,600 | 10,965 | 1.25 | 232,791 / 24,949 | 35,257 | 55.22 | 14.00 | 9.64 | 27.55 | **106.41** |
| `drizzle-orm` (4 chk, `w=2`) | 161,534 / 7,385 | 1,209 / 442 | 1,840 | 0.90 | 19,033 / 5,099 | 5,847 | 25.93 | 2.51 | 2.35 | 16.67 | **47.46** |
| `cal-diy` (4 chk, `w=2`) | 458,735 / 36,421 | 7,384 / 4,651 | 14,451 | 0.83 | 221,740 / 33,891 | 62,292 | 100.71 | 15.87 | 22.35 | 70.24 | **209.17** |

### 5.3 All 22 catalog projects (default 4 checkers, 5 alternating triples, `TSRS_SHARED_RESULTS=1` vs `0`)

| project | off wall (s) | on wall (s) | wall on/off (95% CI) | CPU on/off (95% CI) | RSS off -> on (MB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| `vscode` | 3.473 | 3.497 | `+0.88% [-0.29%, +2.07%]` | `+0.71% [-0.00%, +1.43%]` | 2057 -> 2066 |
| `xstate-main` | 0.273 | 0.280 | `+1.96% [+0.25%, +3.70%]` | `+2.64% [+1.41%, +3.88%]` | 233 -> 237 |
| `webpack` | 0.419 | 0.424 | `+0.98% [+0.46%, +1.49%]` | `+0.92% [+0.19%, +1.65%]` | 354 -> 356 |
| `mui-docs` | 1.594 | 1.590 | `-0.93% [-2.06%, +0.22%]` | `-0.54% [-1.52%, +0.46%]` | 1026 -> 1027 |
| `Compiler` | 0.087 | 0.087 | `+0.07% [-0.51%, +0.65%]` | `+0.79% [-3.24%, +4.98%]` | 77 -> 77 |
| `Compiler-Unions` | 0.135 | 0.135 | `+0.12% [-0.96%, +1.20%]` | `+0.00% [-2.31%, +2.37%]` | 80 -> 81 |
| `cal-diy` | 1.286 | 1.372 | **`+7.01% [+6.19%, +7.83%]`** | `+5.63% [+5.23%, +6.03%]` | 1118 -> 1136 |
| `formbricks-web` | 1.766 | 1.808 | `+2.69% [+2.16%, +3.23%]` | `+2.67% [+2.43%, +2.92%]` | 1682 -> 1695 |
| `supabase-studio` | 2.081 | 2.191 | `+4.59% [+1.75%, +7.51%]` | `+3.49% [+1.95%, +5.06%]` | 1212 -> 1214 |
| `t3code-server` | 2.393 | 2.425 | `+1.52% [+0.65%, +2.39%]` | `+1.97% [+1.28%, +2.65%]` | 1162 -> 1175 |
| `mikro-orm` | 3.204 | 3.295 | `+3.05% [+2.56%, +3.54%]` | `+4.22% [+3.64%, +4.80%]` | 1562 -> 1603 |
| `next-packages-next` | 0.845 | 0.887 | `+4.89% [+4.14%, +5.65%]` | `+4.34% [+3.75%, +4.92%]` | 525 -> 537 |
| `next-root` | 0.515 | 0.527 | `+1.79% [+0.41%, +3.18%]` | `+1.98% [+1.27%, +2.70%]` | 440 -> 447 |
| `storybook` | 0.405 | 0.410 | `+2.17% [-2.31%, +6.86%]` | `+2.56% [-1.87%, +7.19%]` | 406 -> 410 |
| `nuxt` | 0.359 | 0.368 | `+2.54% [+1.00%, +4.11%]` | `+1.89% [+0.96%, +2.82%]` | 380 -> 384 |
| `playwright` | 0.322 | 0.326 | `+1.38% [+0.59%, +2.18%]` | `+0.80% [-0.19%, +1.81%]` | 320 -> 324 |
| **`drizzle-orm`** | **0.329** | **0.287** | **`-12.30% [-13.17%, -11.43%]`** | **`-9.62% [-10.38%, -8.86%]`** | **363 -> 312 (-51)** |
| `typeorm` | 0.259 | 0.261 | `+0.59% [-0.06%, +1.24%]` | `+0.83% [+0.25%, +1.41%]` | 216 -> 217 |
| `date-fns` | 0.149 | 0.151 | `+0.74% [-0.98%, +2.49%]` | `+0.38% [-0.67%, +1.45%]` | 172 -> 171 |
| `opencode-core` | 1.803 | 1.837 | `+2.03% [+0.59%, +3.49%]` | `+1.91% [+1.17%, +2.65%]` | 841 -> 856 |
| `lobehub` | 8.066 | 8.296 | `+2.73% [+1.83%, +3.65%]` | `+2.58% [+2.02%, +3.14%]` | 3673 -> 3759 |
| `sentry` | 3.191 | 3.183 | `-0.28% [-0.92%, +0.38%]` | `+0.15% [-0.20%, +0.50%]` | 1620 -> 1633 |
| **22-project geomean** | — | — | **`+1.22% [+0.99%, +1.45%]`** | **`+1.34% [+1.10%, +1.57%]`** | — |

### 5.4 `.d.ts`-only vs project-included roots, and `min_work` sensitivity

| variant (`--fast`, release, `STATS=1`) | hits | publishes | insts saved | types saved | key_encode ms | publish ms | total overhead ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `t3code-server`, `min_work=2`, all roots | 31,714 | 16,470 | 641,130 | 113,947 | 106.32 | 33.76 | 189.37 |
| `t3code-server`, `min_work=2`, `DTS_ONLY=1` | 20,252 | 7,520 | 412,468 | 88,754 | 85.35 | 21.76 | 138.42 |
| `t3code-server`, `min_work=8`, all roots | 18,199 | 10,137 | 784,464 | 157,285 | 101.07 | 23.43 | 164.08 |
| `t3code-server`, `min_work=32`, all roots | 5,463 | 2,379 | 563,330 | 124,509 | 98.07 | 7.34 | 128.72 |
| `opencode-core`, `min_work=2`, all roots | 52,506 | 11,446 | 582,195 | 81,317 | 137.71 | 46.54 | 259.02 |
| `opencode-core`, `min_work=2`, `DTS_ONLY=1` | 29,848 | 6,643 | 279,735 | 42,078 | 94.59 | 47.07 | 186.05 |

Two clear patterns emerge:
- **`.d.ts`-only misses 36–52% of shareable work.** Restricting roots and referenced declarations
  to `.d.ts` files (`TSRS_SHARED_RESULTS_DTS_ONLY=1`) drops saved instantiations by 35.7% on
  `t3code-server` and 52.0% on `opencode-core` — matching `design-shared-type-layer.md` section 7.2
  (library generics instantiated with project types make up roughly half the duplication).
- **Raising `min_work` cuts publish cost but cannot cut `key_encode`.** Raising `min_work` from 2
  to 32 cuts `publish` time from `33.76 ms` to `7.34 ms` (and `min_work=8` actually *increases*
  saved instantiations from 641K to 784K because skipping tiny inner publishes lets larger outer
  evaluations cross the threshold), yet `key_encode` stays pinned at `98–106 ms` because a consumer
  must build a canonical lookup key on every Bloom-passing miss *before* knowing whether an entry
  was expensive enough to be published.

### 5.5 Why the arithmetic closes on `drizzle-orm` and misses on `t3code-server` / `cal-diy`

Comparing `drizzle-orm` (`-12.30%` wall, `-9.62%` CPU, `-51 MB` RSS) against `cal-diy` (`+7.01%`
wall, `+5.63%` CPU) and `t3code-server` (`+1.53%` `--fast` wall, `+1.30%` CPU) exposes the exact
break-even economics of copy-in:

- **`drizzle-orm`:** Only `1,651` hits save ~`170 ms` of CPU and `51 MB` of peak arena scratch
  (~`100 µs` and ~`31 KB` saved per hit!) while costing `47.46 ms` total overhead (~`29 µs` per hit),
  because Drizzle's recursive SQL column/table conditionals do heavy intermediate relation and
  mapped-type work that discards megabytes of scratch per call.
- **`t3code-server` (`--fast`):** `31,714` hits save `641,130` instantiations (`20.2` insts/hit),
  but after Route 1 already eliminated the `178 x 178` RPC scan locally, those `31,714` hits save
  only ~`40–60 ms` of total CPU across 16 threads while paying `189.37 ms` of encode + lock + copy +
  publish overhead (resulting in `+160 ms` net CPU, `+14 ms` wall).
- **`cal-diy` (4 checkers):** `495,156` lookups suffer `275,114` uncanonicalizable key failures
  (heavy anonymous Zod/tRPC object types) and `28,633` misses for only `12,035` hits (`0.83`
  hits/publish), paying `209.17 ms` overhead for minimal savings (`+7.01%` wall).

Without a way to predict cheaply *before encoding a key* which conditional/alias roots are
Drizzle-class (`>100 µs` per evaluation), enabling copy-in globally taxes the catalog by `+1.22%`
geomean wall and `+1.34%` CPU.

---

## 6. What a full version would take (and why not to build it)

Expanding this prototype from pure conditional + alias shells to a "full" copy-in sharing layer that
could move wall time on `t3code-server` or `opencode-core` would require four additional subsystems:

1. **In-flight deduplication / work coalescing (single-flight) for the `t = 0` stampede.**
   Without coalescing, all 16 checkers independently enter the same cold Effect/Schema instantiations
   at startup before any producer finishes. Adding single-flight requires per-key placeholders and
   condition variables (waiters block until the producer publishes), which re-introduces two problems
   `design-shared-type-layer.md` section 7.2 already flagged:
   - **Deadlock detection / cycle breaking** across threads (thread A holds placeholder X and needs
     Y while thread B holds Y and needs X);
   - **Tail latency from waits** (as `#202`'s lazy lists showed on `drizzle-orm`, where 2,439 waits
     added +9% wall before global lists were forced first).
2. **Resolved member, signature, and index-info copy-in.**
   Copying only type shells leaves every consumer to re-run `resolve_structured_type_members` and
   re-instantiate every property symbol, call/construct signature, and mapped-type member table.
   Copying resolved members into a consumer's arena means serializing and re-allocating transient
   `Symbol`s, `ValueSymbolLinks`, `Signature`s, parameter lists, and `IndexInfo`s, plus patching
   cyclic self-references inside object graphs — far larger copy payloads per hit, and **higher**
   peak RSS (every consumer still allocates its own private copy of every copied graph, plus the
   shared canonical store).
3. **Cross-checker generic inference memoization (`infer_type_arguments`).**
   Call-site inference accounts for ~70% inclusive time on `binCli.ts`, but its key includes the
   target signature (often instantiated from an anonymous object/method), all argument types,
   contextual type, and `CheckMode`, and its evaluation touches relation caches (`is_related_to`),
   nested inference contexts, and `infer_mode_taint`. Proving runtime purity across full relation
   walks would reject most calls or require snapshotting relation-cache dependency sets.
4. **Canonical-key interning on `Type` (incremental structural hashes).**
   To cut the `key_encode` time (`106.32 ms` on `t3code-server`, `137.71 ms` on `opencode-core`),
   every `Type` would need a cached canonical key/hash — which either adds a field to `Type`
   (bloating memory for single-thread and 4-checker runs) or a per-checker side map (still costing
   hash lookups on every miss).

**Estimated effort for a full version:** 6–10 weeks (single-flight + deadlock breaker: 2 weeks;
cyclic object/member/signature DAG codec + materializer: 3–4 weeks; incremental key hashing: 1 week;
shadow/conformance/determinism/fourslash validation across all categories: 2–3 weeks).

**Recommendation: stop at this prototype (keep off by default, or drop before upstreaming).**
The prototype answers the research question decisively:
- Copy-in **does** solve the two blockers of the frozen-pointer design (zero read-path tax and
  shadow-verified exactness across 375,923 checks on 22 projects + 14,077 conformance tests).
- Yet even on the two most duplication-heavy Effect/TypeScript codebases (`t3code-server` and
  `opencode-core`), copying finished conditional and alias instantiations is still a small net
  **loss** on wall time, CPU, and RSS, because `t = 0` concurrency limits hit multiplicity, key
  canonicalization taxes misses, Route 1 already removed the worst O(N^2) conditional evaluation
  cost, and the remaining CPU lives in member resolution, relations, and inference.
- Between private arenas (`tsrs` / `tsgo`) and a single shared concurrent type store (`bun check`),
  there is no cheap middle ground that wins on wall time without sacrificing either tsgo's exact
  per-checker state model or paying a multi-percent read-path/serialization tax. The productive path
  for closing the remaining gap on `t3code-server` and `opencode-core` is continuing Route 1: exact
  single-thread algorithmic wins on the critical path (which speed up 1, 4, and 16 checkers alike
  with zero concurrency overhead).
