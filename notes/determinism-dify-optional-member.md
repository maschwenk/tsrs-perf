# Why fast mode sometimes accepted an invalid Dify assignment

Fast mode can reject an optional interface property where a required one is needed by reading the
declaration. Expanding the interface's generic base types to answer that question made Dify's result
depend on which schema a checker visited first. On one Graviton4 machine, the release build with the
declaration check printed identical bytes in all 20 Dify configurations of the dev scorer. The
integration tip differed from its own one-checker result in 10 of the same 20 configurations.

## Reproduction

Dify was at `7b69dea2c802e7798089021f5ec150c22fe899aa`, using the scorer's dependency installation
and `packages/contracts/tsconfig.json`. From the root of that checkout, one command for the
two-core failure on the integration tip is

```sh
taskset -c 14-15 tsrs --fast -p packages/contracts/tsconfig.json \
  --checkers 2 --noEmit --incremental false --pretty false
```

The starting binary printed five distinct outputs in 400 unseeded runs. Every run exited 2.
The circular-instantiation diagnostic (TS5115) moved between lines 2448 and 2494 of the generated
schema file. In some runs a suppression on line 93 or 154 of the consuming test became unused
(TS2578). In an independent set of 45 unseeded runs, 25 differed from the one-checker reference.
Each table entry gives mismatches in five repetitions.

| CPU cores | 2 checkers | 8 checkers | 32 checkers |
| ---: | ---: | ---: | ---: |
| 1 | 5 | 0 | 5 |
| 2 | 5 | 0 | 4 |
| 4 | 5 | 0 | 1 |

Reversing two files reproduces the difference with a single checker. One evaluates
`z.record(z.string(), z.json())`. The other builds an object with an optional string field and
`.catchall(z.json())`, then assigns `null` to the field through the schema's input type.
With the record first, both tsrs and the pinned tsgo report the bad assignment. With the object
first, both accept it. The same files and the same compiler binaries were used in both orders.

## What happens

1. Zod computes whether a recursive JSON union member satisfies a shape with a required
   `optin` property. The record member's interface declares `optin` optional. tsrs already
   rejects that combination in its property comparison, after looking up the property.
2. To look up the property, the checker expands the record interface's inherited type arguments.
   Computing the inherited record input asks whether the recursive value is optional, taking it
   back to the original comparison. A trace on Dify showed the same four frames repeating to the
   100-frame limit. At one cut the instantiation counter was only 512. The checker reports the cut
   at whichever schema first required this calculation. Another file can request the schema's
   type before the checker visits its declarations in source order.
3. At that depth, an otherwise shallow conditional type, Zod's `input<T>`, returns the internal
   error type. The checker saves it under the ordinary conditional-instantiation key. A later,
   shallow lookup can then accept an invalid value. In a controlled probe, bypassing writes to
   just that cache when the result was the error type restored the missing assignment diagnostic.
   Bypassing the relation cache or the type-alias instantiation cache alone did not. The recursion
   warning still moved between the two schema expressions.

The candidate uses the declaration's optional flag in a fast-mode assignability check
before looking up the member's type. It applies during instantiation, when checking an unresolved
interface against required properties. Comparability permits optional properties and detailed
error reporting uses the existing diagnostic path. The experiment adds no counter, cache or
scheduler change. Dify now exits 0 with empty output. Removing the two suppression comments
exposes the same two TS2322 errors at 1, 2 and 32 checkers. One rejects `null` where the input
allows a string or an omitted value. The other rejects a function nested inside a JSON value.

The dependency-free regression fixture is `testdata/regressions/optional-member-recursive-base`.
On the integration tip a single checker prints the real TS2345 and a TS5115 with `a.ts` first.
Putting `b.ts` first suppresses the TS5115 there. The candidate prints only the same TS2345 in
both orders. The Go compiler used for verification matched the Cargo source pin
`3e9236361fa97a9e6c685f4833ac457ae2d8c50a`.

## The earlier 39 conformance differences

The rejected experiment (`b17125e7`) avoids retaining a variable's type after a limit fires. It
also avoids storing several intermediate results. On this box its Dify output had two variants in
45 runs. Neither printed TS2578. Fifteen runs put TS5115 on the other schema, leaving exactly the
choice of the first evaluation unresolved. The conditional-cache probe above accounts for the lost
assignment without requiring a change to variable caching.

| Earlier failed baseline entries | Count | Example |
| --- | ---: | --- |
| Diagnostic text | 3 | An invalid destructuring initializer gains TS2322 and TS2454. A recursive `typeof` fixture gains conflicting-declaration errors. The `witness` fixture loses several TS2403 errors and changes another's text. |
| Inferred type text | 21 | In `circularReferenceInReturnType`, references to `res1` print `string` in place of `any`. |
| Symbol text | 3 | In `propertyAccessOnTypeParameterWithConstraints4`, `b.foo` gains a link to its declaration. |
| Two timeouts counted under six output kinds each | 12 | `intersectionConstructorReductionCrash` also timed out on the prior baseline. Here it passed. The rejected build exceeded the 6.4 GiB worker limit on `recursiveMappedTypes`. |

The earlier scorer counted 31 previously passing entries lost. On this box all 27 textual diffs
were identical at 1, 4 and 8 checkers under each of three seeded assignments. The same 21 test
variants matched their expected baselines in all nine configurations on the integration tip.
These measurements support keeping the conformance expectations.

Each affected source test was a single file. As a further check, an independent observer file
read the original globals in different orders, before or after the original declarations, at
one and four checkers. The original declarations in `recursiveTypesWithTypeof` consistently
produced seven errors on the integration tip and eleven with the cache change. The corresponding
counts on `witness` were 21 and 16. The destructuring example produced 26 and 28. Its relevant
variables were local to a block. None of these tests demonstrated an intermittent error becoming
consistent.

## Verification

The Dify-only dev scorer completed 87 candidate runs, including 66 CPU-capped runs. An additional
768 runs covered every checker count from 1 through 32, the original and reversed root-file
lists, and CPU affinities of 1, 2, 4 and 16 cores. Each combination ran twice unseeded and once
with a fixed random assignment. All 768 exited 0 with empty stdout and stderr. Default mode
matched the pinned Go compiler and the starting commit byte-for-byte, including exit status, at
1, 2, 3, 4, 5, 6, 7, 8, 12, 16 and 32 checkers.

Both histories passed 13,700 of 13,700 error baselines. All 12,998 type and 12,998 symbol
baselines passed in each history. The release binary passed all 87 regression fixtures and
1,653 scheduling comparisons across eight shards. The assertion-enabled ThreadSanitizer build
passed all 13 repository workloads and the four-core, 16-checker Dify invocation.

The campaign's original 52 differing configurations included eight on Dify. A later frozen
baseline records ten Dify configurations among 54 differences. All 20 Dify configurations were
stable here. Only a full eligible score can establish a new campaign total. The changed
one-checker reference (exit 2 with TS5115 to exit 0) requires review under the scorer's rules.

To repeat the 20-configuration comparison with the campaign scorer and its staged corpus, run
the following once per release binary. `frozen_src` and `frozen_bin` refer to the campaign
baseline; `candidate` can be the integration tip or the changed compiler.

```sh
SCORER_CORPUS_WORK="$corpus" node "$scorer/components/determinism.mjs" \
  --tier dev --projects dify --base-src "$frozen_src" --base-bin "$frozen_bin" \
  --cand-bin "$candidate" --work "$work" --out "$work/result.json"
```

Two full dev score requests aborted before the candidate build because the shared measurement
workers detected changes to their benchmark inputs. A queue-runner restart interrupted a third
request. These runs produced no campaign-wide score.
