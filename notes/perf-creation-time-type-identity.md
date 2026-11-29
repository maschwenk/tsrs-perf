# Naming types when the checker creates them

Keep the existing checker. Giving types names that other checkers recognize was cheap, but the shared table recovered too few answers to pay for looking them up. Ordering recursive comparisons by those names made rxjs more repeatable and changed which diagnostics other projects received.

Computing a name from a type's constructor added 0.21–0.35% to the instructions retired by a single checker on three projects. It gave both sides of a comparison a name in 68–72% of outermost comparisons on LobeHub and a large private monorepo. Some of those comparisons already had an answer in the current checker. Among the comparisons that actually needed an answer, coverage on the two workloads was 73% and 43%.

## Cost and coverage before sharing

The two compilers were built at the same path with the same Rust toolchain and locked release profile on one m8g.4xlarge. Each invocation checked a whole project from a fresh process with a fresh home and incremental compilation disabled. For cost, one warm pair preceded three alternating measured pairs. Linux perf counted user-mode instructions across the process and GNU time recorded peak resident memory. The percentages in the table are medians of paired changes. The timings are medians in seconds.

| One checker, fast mode | Baseline instructions | With names | Instruction change | Peak RSS change | Baseline wall | With names |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| t3code-server | 36.967 billion | 37.045 billion | +0.21% | +1.38% | 5.32 s | 5.37 s |
| MikroORM | 39.763 billion | 39.902 billion | +0.35% | +2.18% | 5.86 s | 5.91 s |
| VS Code | 74.096 billion | 74.295 billion | +0.27% | +1.08% | 11.89 s | 12.01 s |

The coverage instrument counted a comparison when the relater entered with both type stacks empty. A miss means the checker's own relation table had no answer yet. The last two columns measure different populations. On LobeHub a larger percentage of misses had names than the overall percentage.

| 16 checkers, fast mode | Both types named, all outermost checks | Both types named, outermost misses |
| --- | ---: | ---: |
| t3code-server | 29.34% | 24.66% |
| MikroORM | 26.99% | 29.31% |
| VS Code | 46.58% | 40.29% |
| LobeHub | 68.00% | 72.70% |
| A large private monorepo | 72.20% | 43.25% |

The construction-only build returned the same stdout, stderr and exit status as the original compiler on all five projects with both one and 16 checkers. Each checker kept a reverse map of every nonzero name it assigned. It found zero instances of one name being assigned to distinct local types or a local type acquiring two names. A separate check rebuilt the expected name from the arguments of native reference and union interner hits and compared it with the returned type. A passing run measures these executions. It cannot rule out an accidental 64-bit collision on some other input.

## What can have a name

The type header grew from 24 bytes to 32. Zero means that the available inputs cannot identify this type. Constructors propagate zero through composite types. Built-ins have separate fixed roles, including sentinels with identical displayed names. A declaration contributes its binder role, source file, syntax kind and span. A symbol without one unambiguous original declaration is unnamed. A reference combines its generic target with its ordered arguments. A tuple target includes labels, element flags and readonly status. For unions, member order can depend on local type numbers, so the constructor combines the member names independently of order. It declines unions with a separate origin which the recipe cannot describe.

A type with a stable declaration can refer recursively to that declaration without expanding its members. A deferred reference can use its source node and target when there is no mapper. For some mapped or anonymous instantiations the constructor already knows the complete effective arguments used in its own cache. Other cases stay unnamed, including most fresh inference parameters, contextual functions, and anonymous objects. The constructor never forces a type to resolve in order to name it.

Two additional designs failed the one-checker equality requirement in the 16-checker runs. Naming fresh conditional objects from their declaration, mapper and component types gave multiple local types the same name on all five projects. MikroORM recorded 1,352 conflicts across those types and their dependents. Including a literal's location, flags, property names and property types raised the total to 3,140 on that project and 16,664 on VS Code. These disagreements were present before any answer was reused. Adding more hash bits would preserve them. Some independently allocated objects have exactly the same description at creation while their checker's interning tables continue to distinguish them.

The measurements above use the conservative recipes. The wider recipes are preserved in the branch history for inspection.

A later construction trial identified a class or interface assembled from several declarations. The binder can create a different merged symbol in each checker. The recipe verified the binder owner of every participating declaration, then named the complete sorted set of source anchors. With 16 checkers this raised coverage of all outermost comparisons to 52.72% on t3code-server, 38.58% on MikroORM, 59.92% on VS Code, 75.11% on LobeHub and 77.08% on a large private monorepo. Coverage of misses was 42.45%, 37.96%, 52.70%, 74.40% and 47.61% respectively. There were zero observed conflicts or splits in all five one-checker and 16-checker audits, including checks against the native class/interface cache. Every one of those invocations returned the original output.

With the original recursion behavior selected and sharing disabled, this wider construction trial cost 0.36%, 0.50% and 0.34% more single-checker instructions than the baseline on t3code-server, MikroORM and VS Code. Paired peak RSS increased by 1.52%, 2.07% and 0.96%. These measurements include storing constructor height. The written-reference pass was disabled.

## Sharing the results of type comparisons

The next build tried to answer a local miss with a definitive result from another checker in the same program. The name selects a bucket. Before reusing its answer, the reader compares exact constructor descriptions of both types with those stored by the writer. Shared declaration and syntax-node addresses have meaning only during that program's lifetime. The table owns its descriptions and never dereferences another checker's type objects. A disagreement in either description forces a local comparison. The first version certifies built-ins, declarations, simple literals, tuple targets, ordinary generic references with certifiable arguments and some unions. Complex mappers can have a name without an exact certificate.

A comparison must start outside another active comparison, without a pending type resolution, variance calculation or diagnostic request. The writer rejects results produced under a recursion or complexity limit, a provisional assumption, changed diagnostic count, or an existing local cache entry of unknown provenance. Each checker retains its own ordinary relation table. The shared table is scoped to one program, uses 32 mutex-protected shards and is only installed for eligible multi-checker fast runs.

On the five-project audit the active build matched the original compiler's stdout, stderr and exit status. A separate run recomputed potential hits locally. It found no disagreeing certified results. The audit counted 1,329 matches against another checker's answer on t3code-server, 1,224 on MikroORM, 12,723 on VS Code and 2,621 on LobeHub. On a large private monorepo only 0.14% of the comparisons missing a local answer found a reusable answer from another checker. On LobeHub, 635,162 attempts reached certification but lacked an exact type description on at least one side. A structural name, a certified type description, and a result computed independently of checker history are three distinct requirements.

The timed build omitted the audit. All timed pairs returned identical output. Speed is baseline wall divided by candidate wall, calculated per pair before taking the median. Instruction and peak RSS changes use candidate divided by baseline. Each project has three measured pairs and one warm pair.

| 16 checkers, fast mode | Baseline wall | With sharing | Speed | Instructions | Peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| t3code-server | 1.58 s | 1.59 s | 0.994× | +1.00% | +2.54% |
| MikroORM | 0.76 s | 0.77 s | 0.987× | +0.71% | +2.67% |
| VS Code | 1.07 s | 1.09 s | 0.982× | +0.84% | +2.78% |
| LobeHub | 5.42 s | 5.43 s | 0.998× | +0.22% | +2.07% |
| A large private monorepo | 7.53 s | 7.59 s | 0.989× | +0.83% | +2.87% |
| Five-project geometric mean | | | **0.990×** | **+0.72%** | **+2.59%** |

No project had a faster paired median. The 1.0% mean movement falls inside the scorer’s 1.46% dev same-binary variation and the campaign’s 2.92% reporting threshold. In the per-project calibration, the MikroORM and VS Code movements exceeded twice their respective variations. Some paired wall-time ranges include equality. The next experiment removed the table so that its cost and effects on checker history could be separated from the recursion test.

In default mode the two compilers returned identical bytes in every timed pair. The shared table is disabled in that mode, while the extra word remains in each allocated type. Across the five projects the paired peak RSS was 1.013× baseline and instructions were 1.002× baseline. The paired median wall-time multiples, in the same project order as the table, were 0.991×, 0.992×, 0.992×, 0.996× and 1.045× baseline speed. The five-project geometric mean was 1.003×. This trial gives no mechanism for attributing the last project's timing to reuse.

The CI-profile shared-table build passed all 13,700 active diagnostic baselines in each of the Go and canonical checker histories. The full baseline run also passed every active type, symbol, emit and map comparison. It passed all 86 fast-mode regression fixtures. Its server passed all 4,149 active fourslash groups against the pinned Go harness, with 413 skipped. On rxjs, the sharing build had the same 19 differing configurations out of 20 as the original compiler. It matched the original t3code-server output in 20 of 20 unseeded runs at 32 checkers.

An independent replay tested whether making exact operand certificates cheaper would unlock the remaining repeated work. A checker recorded a structural key only after reaching a definitive answer under the existing purity checks. Another checker that found this key before starting its own comparison counted all recursive relation calls made until that comparison returned. It always computed the answer locally. This deliberately gives credit for every matching hash, including operands the shared table cannot certify. In two 16-checker runs it credited 0.14% of all recursive relation calls on t3code-server, 0.10% on MikroORM, 1.49–1.50% on VS Code, 3.32–3.52% on LobeHub and 0.12–0.13% on a large private monorepo. This measures calls and their nesting. The time spent inside individual calls varies.

The final sharing trial used the merged-declaration names. Its exact certificates could compare merged binders by every declaration and binder role, a class's own `this` parameter by its declaring type, and a deferred reference without a mapper by its syntax node and target. It also allowed deeper certificates. On the same replay, the fractions of recursive calls covered were 0.22%, 0.18%, 2.01%, 3.35% and 0.22% in table order. The active table reused an answer for 0.21% of outermost misses on a large private monorepo, up from 0.14%. The independently recomputed sample found zero disagreements, and both the active and replay runs preserved full output on all five projects.

The first timed build of the wider table gave fast-mode speeds of 0.988×, 0.975×, 0.982×, 0.982× and 0.975× in table order. Their geometric mean was 0.980×, with 0.62% more retired instructions and 2.81% more peak RSS. Default-mode mean speed was 0.985× with 0.17% more instructions and 1.27% more peak RSS. The baseline built at the wider trial's checkout path was byte-identical to the original baseline executable. All five timed projects returned identical output in both modes, and all five matched the pinned Go compiler in default mode. Both checker histories passed all 13,700 diagnostic baselines, all 86 regression fixtures passed, and 4,149 fourslash groups passed. As in the first sharing trial, 19 of 20 rxjs configurations differed and the t3code-server check passed all 20 unseeded runs at 32 checkers.

The final fork build includes the source-lint and Clippy fixes. A new three-pair fast-mode run on the same box produced the following results. Each timed pair matched the baseline's complete output.

| 16 checkers, final sharing build | Speed versus baseline | Retired instructions | Peak RSS |
| --- | ---: | ---: | ---: |
| t3code-server | 0.994× | +0.62% | +2.20% |
| MikroORM | 0.976× | +0.77% | +2.97% |
| VS Code | 0.973× | +0.84% | +4.32% |
| LobeHub | 0.987× | +0.76% | +2.33% |
| A large private monorepo | 0.982× | +0.91% | +3.07% |
| Five-project geometric mean | **0.982×** | **+0.78%** | **+2.97%** |

## Recursion and diagnostic wording

The original guard treats larger checker-local type numbers as evidence of newer, deeper instantiations. The trial saved the height of each named constructor tree in padding in the 32-byte type header. A named parent gets one more than its deepest named child, with saturation. An unnamed type has height zero. Consecutive occurrences of the same recursion origin compare the tuple of height and structural name. The first occurrence marks the beginning of a sequence. Only subsequent nondecreasing steps count toward the depth limit. The trial also removes the flag recording whether the first request for an eager generic reference came from a type annotation. Default mode keeps the original guard and flag.

On the pinned rxjs checkout the baseline differed from its own single-checker output in 19 of 20 configurations. The new rule differed in 3 of 20. All differently scheduled runs with the original root-file order agreed, including unseeded runs at 32 checkers and CPU-affinity limits. **Sixteen configurations became stable.** The three remaining differences all used the same permuted list of root files and included a difference at one checker. For example, one missing-properties error listed `[create], [take], [bufferTime], [bufferToggle]` in one file order and `[create], [debounce], [throwIfEmpty], [race]` in the other. The relater formats that diagnostic with the first four unmatched properties it receives.

The new single-checker reference kept all 22,030 original rxjs diagnostic headers, but changed the explanations of 38. The fast regression suite also detected a changed elaboration in `derived-variance-expanding-elaboration`. Counting the first occurrence as a level instead changed diagnostic headers on rxjs. Sorting by the structural name at the final type-order tie produced the same single-checker output as the step rule in the initial probe.

On t3code-server the baseline printed the same six diagnostics in 20 of 20 unseeded runs at 32 checkers. Removing the annotation flag alone reproduced the extra TS2375 in 19 of 20 runs. The step rule printed the original six diagnostics in all 20 runs, with the original bytes. Counting levels also matched in these 20 runs.

The three-file reduction from `notes/determinism-type-reference-from-type-node.md` shows the information lost. With one checker the pinned Go compiler and baseline both printed `buf().buf().grp` when the otherwise unused annotation came first and `buf().grp` when it came last. The same type declarations, arguments and comparison are present in both programs. The step rule printed `buf().buf().buf().grp` in both orders. A type's constructor describes the instantiation. It cannot encode whether an earlier file happened to create it from syntax during the original run.

Default-mode stdout, stderr and exit status matched both the baseline and the pinned Go compiler on all five projects. In fast mode the recursion build passed 85 of 86 regression fixtures. Its five-project timing run stopped on output mismatches on MikroORM and a large private monorepo. The three projects with three valid pairs had median speed multiples of 0.995× on t3code-server, 1.000× on VS Code and 0.972× on LobeHub. A five-project timing average for the recursion change would compare different work.

Resolving simple written type references before starting the worker checkers recovered the baseline's annotation-first explanation in the three-file reduction. This pass bound a keyword-only type argument list to its declaration and gave all workers the same read-only set of written instantiations. On rxjs it had no effect on which scheduling configurations differed. With the old numeric recursion rule, this approach also produced the extra t3code-server diagnostic in 18 of 20 runs. Restricting the new ordering to pairs of named types preserved the original single-checker rxjs text but still differed in 19 of 20 configurations. On MikroORM that restriction still changed the diagnostics.

Ordering cross-file declaration ties and the property lists used in diagnostics by source path and span closed the remaining three rxjs cells. With the step rule and the written-reference pass, all 20 configurations agreed, including the permuted roots. All 19 previously differing configurations became stable against the new reference. Compared with the original one-checker output, one header changed and 103 explanations under otherwise matching headers changed. The single-checker three-file reduction and the separate formatting change account for two independent ways in which construction names alone do not reproduce the original text.

Removing the written-reference pass produced the same rxjs reference and the same 20 of 20 stable configurations. Both versions returned the original t3code-server output in 20 of 20 unseeded 32-checker runs. Both passed 83 of 86 fast regression fixtures. In addition to the changed recursion explanation, ordering changed which properties appeared before diagnostic truncation in two unique-symbol fixtures. The smaller variant still changed fast-mode output on MikroORM and a large private monorepo.

Reconsider sharing if a workload census can attribute significant baseline instructions to repeated comparisons whose exact operands and independently computed answers are available. The current writer rejects a comparison as soon as it reads a local answer of unknown provenance. A next experiment could count the instructions recoverable if a local answer carried a record that its own inputs and dependencies were definitive. Counting every relation between named types overstates this opportunity. For determinism, a viable rule has to reproduce the intended annotation and property order as well as stop thread schedules from changing it. The branch keeps the shared table as the measured prototype. The recursion and formatting trials are available from the revisions below.

## Reproducing the comparison

Use one staged Graviton box and the release profile in the repository. Build the integration baseline and the trial in succession from the same checkout path. Copy each executable before replacing it. The timing script expects the baseline at `~/identity-base`, the current trial at `~/identity-candidate`, and the bench projects at their staged locations. Run the cost measurement on the construction-only revision and the fast-mode measurement on the sharing revision. Use the measurement script from the tip for both.

```sh
cargo build --release --locked -p tsrs_cli
```

```sh
node notes/type-identity-1129/measure.mjs cost 3 t3code-server mikro-orm vscode
node notes/type-identity-1129/measure.mjs fast 3
```

For the coverage audit, copy the executable built by the following command to `~/identity-audit`. The audit also checks compiler output. The production executable omits the counters.

```sh
cargo build --release --locked -p tsrs_cli -p tsrs_checker --features tsrs_checker/identity-audit
node notes/type-identity-1129/measure.mjs audit
node notes/type-identity-1129/measure.mjs audit-single
```

To repeat the recursion comparison on the staged rxjs checkout, copy the recursion executable to `~/identity-rank` and run the following commands. The runner verifies that permuting the root list preserves the set of files in the program. Each cell compares complete output and exit status against one checker on the same build. The separate 32-checker test compares against the baseline's original diagnostics.

```sh
node notes/type-identity-1129/stability.mjs base rxjs matrix
node notes/type-identity-1129/stability.mjs rank rxjs matrix steps
node notes/type-identity-1129/stability.mjs rank t3code-server regression steps
```

For the declaration-order trial, put its executable at `~/identity-written` and run `node notes/type-identity-1129/stability.mjs written rxjs matrix written-steps sort`.

References: [integration baseline](https://github.com/maschwenk/tsrs-perf/commit/6fdd5f14062a4f52cc5d6aac48ddb8bc9111c9b8), [construction-only trial](https://github.com/maschwenk/tsrs-perf/commit/ed2a4215), [shared table](https://github.com/maschwenk/tsrs-perf/commit/e66d85e815091bffadd8f40b388793362db1352e), [recursion trial](https://github.com/maschwenk/tsrs-perf/commit/d52ad37a), [declaration-order trial](https://github.com/maschwenk/tsrs-perf/commit/59bdb7c3), and [merged-declaration trial](https://github.com/maschwenk/tsrs-perf/commit/eac5b325).

