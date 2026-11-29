# Fast-mode limits on recursive types

Six public TypeScript projects produced the same diagnostic bytes and exit status in all 3,456 fast-mode checks. The integration build differed from its one-checker answer in 3,167 of those checks. Three projects construct a finite numeric range that the integration build can mistake for an infinite type. The other three exceed a real compiler limit, but previously the error could be reported wherever the compiler first asked for the type. [Public determinism samples](https://github.com/RyanCavanaugh/determinism-samples)

## How checking one file changes another

Sample 20 defines a type that adds zeroes to a tuple until its length reaches 60. One file asks for the range starting at 30. Another asks for the whole range starting at zero. Changing only their order on **one checker** changes the integration build's answer.

| File checked first | First shared calculation | What the second file reads |
| --- | --- | --- |
| The file starting at 30 | At stack depth 3, the checker stores the union of the 29 integers from 31 through 59. | The file starting at zero reads that union at depth 63. Neither computation hits a limit. |
| The file starting at zero | At depth 63, the same entry is missing. The computation reaches a 48-element tuple at depth 97. Substituting the next type argument twice reaches the depth limit of 100. | The checker stores the error at depth 63. The shorter request then reads the error at depth 3. Both cutoffs produce the same TS5114 at the longer request. |

The shared key is the conditional type with **31 zeroes**, no alias, outside constraint evaluation. At 30, the shorter request still has its own alias in the key. The two cutoffs occurred after 344 and 345 instantiations, far short of the five-million-work limit.

## Which answer to keep

For a named conditional of the form `X extends Y ? Done : X | Self<Next>`, fast mode saves the current member and continues in the checker's existing tail-recursion loop. It also handles the union in the opposite order. It takes this path only when the existing checker permits tail recursion into the same conditional. The number of pending union members is measured from the start of this computation. A bound of 100 prevents an unreachable base case from building an increasingly large tuple.

The finite range now accepts 0 and 59 and rejects 60. The integration build accepts 60 after producing its error type. A nonterminating control still produced a diagnostic. On that control, the prototype using the existing 1,000-step tail limit peaked at 65.5 MiB. Bounding pending union members at 100 reduced the peak to 25.5 MiB, versus 23.4 MiB on the integration build. This control changes from the named circularity error TS5114 to the depth error TS2589.

A second change records the source type being evaluated when no type instantiation is active. When a type-reference or tuple inside a top-level alias without type parameters exceeds a limit, the checker can point to that syntax even if another file caused it to be evaluated. For an expression, a declaration file, an unchecked source file, or a referenced project, the existing location rules apply. The five-million-instantiation work limit retains its existing location. These rules apply under fast mode with canonical checker history. They reuse the existing caches and add one optional syntax pointer per checker and one counter per active conditional loop.

## Public sample results

Each of the 34 projects ran 40 times with 1, 4 and 16 requested checkers, on all 16 cores and restricted to two cores. Each of the 204 configurations was compared with the same binary's uncapped one-checker stdout, stderr and exit status. The 13 projects assigned to depth, expansion or work limits had 52 differing configurations on the integration build. The combined change cleared **24 of 52**, all from the following six projects.

| Sample | Candidate answer in every tested configuration |
| --- | --- |
| 20 | Accepts both file orders. The original one-checker answer was already clean. |
| 21 | Accepts the finite range. The one-checker answer loses TS5114. |
| 22 | Removes TS5114 on the finite range. The separate TS5114 on `ReturnType` remains. |
| 50 | Reports TS2799 once at the oversized tuple declaration. The one-checker answer is unchanged. |
| 53 | Reports TS2589 once at the oversized template declaration. The one-checker answer is unchanged. |
| 62 | Reports TS5114 once at the closed alias that requests the recursive type. The one-checker answer is unchanged. |

Across the campaign's original 100 differing configurations, 76 still differed. The independent repeat on this box also saw two intermittent configurations of a previously known flow-analysis case. Including that case, the totals were 102 and 78. One of its two observed configurations changed between binaries. The separate 3,456-check comparison exercised **every checker count from 1 through 32**, three file orders, both CPU limits, ordinary work stealing and two fixed assignments. These are observations over the schedules exercised.

Seven limit projects remained unstable. Sample 01 caches a missing base constraint. Samples 04 and 34 can skip a depth diagnostic in an expression. Sample 12 changes recursive relation results. Sample 52 has two constructor call sites that can own the same error. Sample 54 enters a pair of generic aliases through different uses. Sample 63 spends its five-million-instantiation work allowance differently depending on whether another request has already checked its suffix.

## Alternatives

| Rule tested independently | Original 52 configurations cleared | Change to the published one-checker answer |
| --- | ---: | --- |
| Fold a recursive union, including anonymous conditionals | 12 | Removes the finite-range error in 21 and 22, but adds TS2589 beside the existing return-type error in 22. |
| Fold only named self-recursive unions, using the 1,000-step tail bound | 12 | Removes the finite-range error in 21 and 22. The unbounded control uses substantially more memory. |
| Remember the maximum depth of a cached conditional and retry when the caller's depth would change the decision | 4 | Adds TS5114 in the previously clean order of 20, and adds TS2589 in 22. Making an intermittent error appear in every run is acceptable for fast mode, but the type in 20 is finite. |
| Look for a closed alias on the active declaration-resolution stack when reporting | 8 | Preserves all one-checker answers. It misses the owner of the oversized template in 53 because the resolution has already returned. |
| Remember the outer source type when reporting | 12 | Preserves all one-checker answers. |
| Save a depth diagnostic on an explicitly requested generic alias key and replay it on reuse | 0 | Adds another TS5114 for the range in 22. It cannot replay a failure when a different cache satisfies the request first. |
| Combine the named union rule, its 100-step bound and source-type ownership | 24 | Removes only the two false finite-range diagnostics in 21 and 22. |

Discarding all truncated results and starting nested constraints from scratch were already measured in the earlier limit investigation. They retained too little useful work or changed ordinary project diagnostics. The experiments here retain completed cache entries. [Earlier limit experiments](https://github.com/maschwenk/tsrs-perf/blob/hill-climb/det-marks-1129/notes/determinism-limit-events.md)

Resetting the stack at every cacheable recursive call would restart the very bound that stops a nonterminating computation. A fixed starting point works for the finite range because one loop owns the whole calculation, including its termination bound. Moving a diagnostic can fix the location of a genuine failure, but it cannot produce the missing range of integers.

## Performance

Both release builds ran on the same 16-core Graviton4 host. Each project ran once to warm the filesystem, then in eight alternating pairs, with a fresh home and temporary directory for every compiler process. Both arms used fast mode with incremental compilation disabled. Single-threaded instructions came from the hardware counter. Wall time and peak resident memory used the default fast-mode checker count. All three projects produced identical stdout, stderr and exit status in both modes on every measured run.

| Project | Single-threaded instructions, billions, base → candidate | Wall time, seconds, base → candidate | Paired wall change | Peak RSS, MiB, base → candidate |
| --- | ---: | ---: | ---: | ---: |
| mikro-orm | 39.7645 → 39.7663 | 0.809 → 0.805 | +0.18% | 1,572 → 1,571 |
| t3code-server | 36.9669 → 36.9651 | 1.664 → 1.667 | +0.25% | 1,545 → 1,534 |
| vscode | 74.0951 → 74.1107 | 1.132 → 1.138 | +0.06% | 1,978 → 1,981 |

Absolute values are medians for each build. The paired column is the median of the eight candidate/base ratios, which can differ from the ratio of the two medians. Individual pairs went in both directions on every project. The largest single-threaded instruction increase was 0.021%, on vscode.

## Output checks

Both Go-compatible and fast checker history passed all 13,700 applicable compiler and conformance cases. Another 1,748 cases are skipped by this runner. No fast-mode expected diagnostics, type baselines, symbol baselines, JavaScript, source maps or source-map recordings changed. The fourslash runner passed 4,149 top-level tests with 413 skipped.

The regression runner passed 88 of 88 fast fixtures, including the two added for the finite range and the diagnostic location. A separate run compared all 88 fixtures in default mode with both the integration binary and the pinned Go compiler. Output streams, exit statuses and files left by the compiler agreed in every fixture. On the 35 public sample projects, all three default runs also matched the Go compiler, including emitted files.

Two-file controls checked the boundary of the location change. In both file orders, a checked alias owned its error. For an alias in a declaration file or a source file marked `@ts-nocheck`, the checked consumer kept its error. A 110-member finite range still exceeded the intentional work bound, including when its shorter suffix was already cached.

## Reproducing the file-order difference

From the public sample checkout, point `TSRS` at a release executable and run the two commands from this directory. On the integration build, the first exits successfully and the second prints TS5114. The combined change accepts both.

```sh
cd 20-deep-instantiation-tail-first
jq '.files |= reverse' tsconfig.json > reverse.json
"$TSRS" --fast --checkers 1 --pretty false -p tsconfig.json
"$TSRS" --fast --checkers 1 --pretty false -p reverse.json
```
