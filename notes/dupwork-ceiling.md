# dupwork-ceiling: how much checker CPU is the same declaration-level work computed again in another checker (2026-11-29)

Measurement only. Branch `hill-climb/dupwork-1129` (never to be merged), census at d7638e5e, timings from base a43e95ed
(release + line tables). One m8g.4xlarge (16 vCPU), run tsrs-dupwork. Cold runs, `--incremental false`.

## What is new relative to earlier notes

- mem-per-checker-duplication.md and mem-shared-base.md measured duplicated **bytes and objects** (and, for
  instructions, only the 1 -> N growth). This note measures duplicated **time**: the self time of each miss-path
  computation, keyed by an identity that is the same in every checker, merged across checkers at exit.
- CPU/instruction inflation at N checkers vs 1 is 0.91-1.00 on all four projects: the CPU growth is extra work,
  not memory stalls. So the instruction growth 1 -> N is the ceiling for any sharing design.
- Two ceilings are separated: (a) total CPU removed, (b) critical path (slowest checker) removed.

## Method

`TSRS_DUPWORK=<file>` with `-p tsrs_checker --features tsrs_checker/dupwork`, `--extendedDiagnostics`,
`TSRS_FREE_LEAVES=0` (crates/tsrs_checker/src/dupwork.rs). Spans on the miss path of: typeOfSymbol (declared and
instantiated symbols), declaredTypeOfSymbol, signatureFromDeclaration, resolveStructuredTypeMembers, baseTypes,
structuredTypeRelatedTo, and checkSourceFile (time outside every span). Self time excludes nested spans; measured
bookkeeping and a calibrated per-span cost are subtracted. Keys: first declaration node of the shared AST; types by a
fingerprint over declaration nodes, intrinsic names, literal values and sorted union members; anything with a mapper
or a deferred node is unkeyed and never counted as a duplicate. Saved = every copy's self time except the copy that
finished first (keep-first). Instantiated symbols are keyed by target only (an upper bound; within-checker repeats
show the conflation). Origin: lib = default library file, node_modules = path contains /node_modules/, else project;
"decl files only" = keys declared in lib or node_modules that involve no project declaration.

The census adds 10-25% to checker time; only its shares are used, applied to the base binary's timings.

## Macro (base binary, rep 2; checker = process minus `--noCheck`)

| project | mode | checkers | wall s | CPU s | instr G | checker CPU s | checker instr G | dup share of checker instr (1 - I1/In) | CPU/instr inflation vs 1 | peak RSS MiB | n |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| t3code-server | default | 1 | 6.21 | 6.79 | 46.6 | 6.06 | 40.9 | 0% | 1.00 | 1081 | 1 |
| t3code-server | default | 2 | 5.24 | 7.82 | 54.5 | 7.10 | 48.8 | 16% | 0.98 | 1249 | 1 |
| t3code-server | default | 4 | 3.65 | 12.04 | 84.7 | 11.32 | 79.0 | 48% | 0.97 | 1825 | 1 |
| t3code-server | default | 8 | 2.88 | 15.25 | 110.4 | 14.53 | 104.7 | 61% | 0.94 | 2331 | 1 |
| t3code-server | default | 16 | 2.52 | 18.59 | 133.3 | 17.86 | 127.6 | 68% | 0.94 | 2858 | 1 |
| t3code-server | fast | 1 | 5.39 | 5.98 | 37.7 | 5.26 | 32.1 | 0% | 1.00 | 731 | 1 |
| t3code-server | fast | 2 | 3.58 | 7.61 | 48.9 | 6.89 | 43.2 | 26% | 0.97 | 905 | 1 |
| t3code-server | fast | 4 | 2.39 | 9.65 | 63.2 | 8.93 | 57.5 | 44% | 0.95 | 1110 | 1 |
| t3code-server | fast | 8 | 1.64 | 11.16 | 71.8 | 10.44 | 66.1 | 51% | 0.96 | 1321 | 1 |
| t3code-server | fast | 16 | 1.69 | 12.24 | 76.5 | 11.51 | 70.9 | 55% | 0.99 | 1532 | 1 |
| vscode | default | 1 | 12.16 | 14.01 | 85.5 | 11.90 | 69.5 | 0% | 1.00 | 2088 | 1 |
| vscode | default | 2 | 6.89 | 14.48 | 88.4 | 12.36 | 72.4 | 4% | 1.00 | 2230 | 1 |
| vscode | default | 4 | 3.88 | 14.92 | 92.5 | 12.81 | 76.5 | 9% | 0.98 | 2362 | 1 |
| vscode | default | 8 | 2.39 | 15.74 | 97.2 | 13.62 | 81.2 | 14% | 0.98 | 2545 | 1 |
| vscode | default | 16 | 1.66 | 17.44 | 106.3 | 15.32 | 90.3 | 23% | 0.99 | 2857 | 1 |
| vscode | fast | 1 | 11.11 | 13.07 | 75.8 | 10.81 | 59.3 | 0% | 1.00 | 1568 | 1 |
| vscode | fast | 2 | 5.86 | 13.42 | 77.7 | 11.16 | 61.2 | 3% | 1.00 | 1629 | 1 |
| vscode | fast | 4 | 3.18 | 13.83 | 79.9 | 11.56 | 63.4 | 6% | 1.00 | 1716 | 1 |
| vscode | fast | 8 | 1.83 | 14.57 | 83.8 | 12.31 | 67.4 | 12% | 1.00 | 1850 | 1 |
| vscode | fast | 16 | 1.18 | 15.28 | 87.7 | 13.01 | 71.2 | 17% | 1.00 | 1988 | 1 |
| mikro-orm | default | 1 | 7.54 | 7.74 | 52.2 | 7.06 | 46.3 | 0% | 1.00 | 1235 | 1 |
| mikro-orm | default | 2 | 4.81 | 8.33 | 57.4 | 7.65 | 51.6 | 10% | 0.97 | 1372 | 1 |
| mikro-orm | default | 4 | 2.67 | 9.34 | 66.5 | 8.66 | 60.6 | 24% | 0.94 | 1618 | 1 |
| mikro-orm | default | 8 | 1.78 | 11.00 | 79.8 | 10.31 | 74.0 | 37% | 0.92 | 1938 | 1 |
| mikro-orm | default | 16 | 1.33 | 13.42 | 97.8 | 12.73 | 92.0 | 50% | 0.91 | 2410 | 1 |
| mikro-orm | fast | 1 | 6.02 | 6.24 | 40.2 | 5.61 | 35.0 | 0% | 1.00 | 866 | 1 |
| mikro-orm | fast | 2 | 3.20 | 6.54 | 43.0 | 5.91 | 37.8 | 7% | 0.98 | 972 | 1 |
| mikro-orm | fast | 4 | 1.81 | 7.11 | 47.3 | 6.48 | 42.1 | 17% | 0.96 | 1090 | 1 |
| mikro-orm | fast | 8 | 1.12 | 8.19 | 54.2 | 7.56 | 49.0 | 29% | 0.96 | 1299 | 1 |
| mikro-orm | fast | 16 | 0.78 | 9.71 | 63.7 | 9.08 | 58.5 | 40% | 0.97 | 1574 | 1 |
| lobehub | default | 1 | 34.59 | 37.03 | 314.6 | 33.97 | 292.9 | 0% | 1.00 | 2950 | 1 |
| lobehub | default | 2 | 29.28 | 42.72 | 364.6 | 39.66 | 342.8 | 15% | 1.00 | 3456 | 1 |
| lobehub | default | 4 | 22.26 | 54.04 | 473.0 | 50.98 | 451.3 | 35% | 0.97 | 4399 | 1 |
| lobehub | default | 8 | 19.19 | 71.35 | 630.3 | 68.29 | 608.6 | 52% | 0.97 | 5911 | 1 |
| lobehub | default | 16 | 18.93 | 100.13 | 863.3 | 97.07 | 841.5 | 65% | 0.99 | 8493 | 1 |
| lobehub | fast | 1 | 34.53 | 36.99 | 293.7 | 33.92 | 272.8 | 0% | 1.00 | 2382 | 1 |
| lobehub | fast | 2 | 21.13 | 42.29 | 341.4 | 39.22 | 320.5 | 15% | 0.98 | 2757 | 1 |
| lobehub | fast | 4 | 18.32 | 50.55 | 415.1 | 47.48 | 394.2 | 31% | 0.97 | 3395 | 1 |
| lobehub | fast | 8 | 16.93 | 64.20 | 540.5 | 61.13 | 519.6 | 48% | 0.95 | 4500 | 1 |
| lobehub | fast | 16 | 16.61 | 87.51 | 739.4 | 84.44 | 718.5 | 62% | 0.95 | 6454 | 1 |

## Ceilings (16 vCPU box; free sharing, no rebalancing)

- keyed: lower bound, only work proven to be finished first by another checker.
- decl files: keyed, lib/node_modules keys involving no project declaration (a shared library layer).
- upper: checker CPU falls to the 1-checker total, slowest checker shrinks in proportion (capped by the keyed cut).
  It ignores single-file floors: on lobehub (one expression, ~12 s, on one checker at base) the upper wall is not
  reachable; the real upper there is about 1.3x wall.

| project | mode | N | wall s | CPU s | dup share of check time (all keys / decl files only) | (a) CPU removed s: all / decl | (b) slowest checker s before -> after (all) | ceiling all: wall x, CPU x | ceiling decl files: wall x, CPU x | upper (all growth 1->N removed): wall x, CPU x |
| --- | --- | ---: | ---: | ---: | --- | --- | --- | --- | --- | --- |
| lobehub | default | 16 | 18.93 | 100.13 | 19% / 9% | 18.56 / 8.26 | 27.72 -> 26.29 | 1.05x, 1.23x | 1.02x, 1.09x | 2.71x, 2.70x |
| lobehub | default | 4 | 22.26 | 54.04 | 9% / 4% | 4.56 / 2.21 | 23.04 -> 22.17 | 1.04x, 1.09x | 1.02x, 1.04x | 1.48x, 1.46x |
| lobehub | default | 8 | 19.19 | 71.35 | 14% / 6% | 9.41 / 4.36 | 19.53 -> 18.80 | 1.04x, 1.15x | 1.02x, 1.07x | 1.95x, 1.93x |
| lobehub | fast | 16 | 16.61 | 87.51 | 20% / 8% | 16.63 / 6.89 | 16.74 -> 15.51 | 1.08x, 1.23x | 1.03x, 1.09x | 2.37x, 2.37x |
| lobehub | fast | 4 | 18.32 | 50.55 | 9% / 4% | 4.04 / 1.96 | 18.79 -> 18.26 | 1.03x, 1.09x | 1.01x, 1.04x | 1.38x, 1.37x |
| lobehub | fast | 8 | 16.93 | 64.20 | 14% / 6% | 8.43 / 3.76 | 18.05 -> 16.88 | 1.07x, 1.15x | 1.03x, 1.06x | 1.75x, 1.74x |
| mikro-orm | default | 16 | 1.33 | 13.42 | 12% / 2% | 1.50 / 0.27 | 1.29 -> 1.13 | 1.09x, 1.13x | 1.01x, 1.02x | 1.43x, 1.73x |
| mikro-orm | default | 4 | 2.67 | 9.34 | 8% / 1% | 0.65 / 0.11 | 2.75 -> 2.56 | 1.06x, 1.08x | 1.01x, 1.01x | 1.18x, 1.21x |
| mikro-orm | default | 8 | 1.78 | 11.00 | 10% / 2% | 1.04 / 0.19 | 1.80 -> 1.64 | 1.07x, 1.10x | 1.01x, 1.02x | 1.31x, 1.42x |
| mikro-orm | fast | 16 | 0.78 | 9.71 | 14% / 2% | 1.24 / 0.17 | 0.73 -> 0.64 | 1.07x, 1.15x | 1.01x, 1.02x | 1.24x, 1.56x |
| mikro-orm | fast | 4 | 1.81 | 7.11 | 8% / 1% | 0.52 / 0.08 | 1.85 -> 1.71 | 1.06x, 1.08x | 1.01x, 1.01x | 1.12x, 1.14x |
| mikro-orm | fast | 8 | 1.12 | 8.19 | 11% / 2% | 0.82 / 0.12 | 1.09 -> 1.00 | 1.06x, 1.11x | 1.01x, 1.02x | 1.21x, 1.31x |
| t3code-server | default | 16 | 2.52 | 18.59 | 55% / 12% | 9.91 / 2.18 | 2.65 -> 1.42 | 1.79x, 2.14x | 1.11x, 1.13x | 2.70x, 2.74x |
| t3code-server | default | 4 | 3.65 | 12.04 | 40% / 8% | 4.51 / 0.88 | 3.82 -> 2.21 | 1.69x, 1.60x | 1.09x, 1.08x | 1.81x, 1.77x |
| t3code-server | default | 8 | 2.88 | 15.25 | 51% / 11% | 7.34 / 1.53 | 3.08 -> 1.81 | 1.66x, 1.93x | 1.09x, 1.11x | 2.26x, 2.25x |
| t3code-server | fast | 16 | 1.69 | 12.24 | 46% / 14% | 5.30 / 1.67 | 1.78 -> 1.00 | 1.68x, 1.76x | 1.15x, 1.16x | 2.01x, 2.05x |
| t3code-server | fast | 4 | 2.39 | 9.65 | 38% / 8% | 3.41 / 0.74 | 2.51 -> 2.11 | 1.18x, 1.55x | 1.03x, 1.08x | 1.64x, 1.61x |
| t3code-server | fast | 8 | 1.64 | 11.16 | 44% / 11% | 4.59 / 1.19 | 1.74 -> 1.07 | 1.55x, 1.70x | 1.10x, 1.12x | 1.84x, 1.87x |
| vscode | default | 16 | 1.66 | 17.44 | 19% / 4% | 2.86 / 0.58 | 1.43 -> 1.22 | 1.14x, 1.20x | 1.03x, 1.03x | 1.23x, 1.24x |
| vscode | default | 4 | 3.88 | 14.92 | 8% / 2% | 1.06 / 0.22 | 3.92 -> 3.60 | 1.08x, 1.08x | 1.02x, 1.01x | 1.08x, 1.06x |
| vscode | default | 8 | 2.39 | 15.74 | 12% / 3% | 1.67 / 0.34 | 2.27 -> 2.00 | 1.12x, 1.12x | 1.02x, 1.02x | 1.13x, 1.12x |
| vscode | fast | 16 | 1.18 | 15.28 | 12% / 4% | 1.60 / 0.48 | 0.90 -> 0.84 | 1.06x, 1.12x | 1.02x, 1.03x | 1.15x, 1.17x |
| vscode | fast | 4 | 3.18 | 13.83 | 6% / 2% | 0.65 / 0.18 | 3.05 -> 2.88 | 1.05x, 1.05x | 1.01x, 1.01x | 1.06x, 1.06x |
| vscode | fast | 8 | 1.83 | 14.57 | 10% / 3% | 1.19 / 0.33 | 1.65 -> 1.51 | 1.08x, 1.09x | 1.02x, 1.02x | 1.11x, 1.11x |

## Where 1 -> 16 growth goes (`--fast`, self time of the census binary, s)

- t3code-server (+7.4 s): typeOfSymbol declared +3.64 (project consts whose initializers are Effect/Layer pipelines),
  instantiated symbols +1.03, relations fingerprinted +0.77 / unkeyed +0.64, members unkeyed +0.41.
- mikro-orm (+4.5 s): relations on unkeyed pairs +2.40 (entity generics with mappers), typeOfSymbol +0.45,
  instantiated symbols +0.38, outside spans +0.36.
- vscode (+3.0 s): typeOfSymbol +0.88, outside spans +0.68, relations +0.60.
- lobehub default (+74 s at base, which still has the insert_type copy fixed in #1131): outside spans +28, typeOfSymbol
  +18, unkeyed relations +9.7, unkeyed members +7.7.

## Library warm-up (item 5)

Self time on keys declared in lib + node_modules: 5-8% of each checker's time on vscode and mikro-orm, 9-12% on
lobehub, 14-22% on t3code. That is the most a library-only layer can remove from each checker.

## Reading

- A shared declared-type layer cannot reach 2x by itself. On a library-only layer the ceiling is 1.01-1.16x wall and
  1.02-1.16x CPU everywhere. Including project declarations (exported consts, interfaces, signatures) gives 1.55-1.79x
  wall on t3code only, 1.04-1.14x on the others.
- The large remaining duplicates (mikro-orm relations, lobehub members/relations, instantiated symbols) are between
  instantiations that carry mappers. Reaching them needs structural identity for instantiations (hash-consed types,
  as Bun does), not a declaration layer. That is the 1.2-1.6x CPU gap between "keyed" and "upper" on mikro-orm and lobehub.
- On vscode and mikro-orm `--fast` wall is already close to total/16, so a share mostly cuts total CPU; on t3code
  it also cuts the critical path (slowest checker at fast 16: 1.78 -> 1.00 s, with 1.32 s of 1.67 s on one checker
  being keys another checker finished first).

## Not measured

- Wall ceilings are models, not runs. Sharing is assumed free (no lock, no read-path cost, no waiting on an
  in-flight computation); earlier notes measured read-path floors of +1.5-4.8%.
- One macro repetition per cell is used (rep 1 overlapped a build); instructions agree between reps to <0.5%.
- The private monorepo was not measured.

## Reproduce

Scripts and raw tables in notes/dupwork-1129/: `macro.sh <bin> out.tsv 2`, `build-dw.sh <sha>`, `micro.sh`, then
`node ceiling.mjs macro-base.tsv census`, `node growth.mjs census <proj> fast 16`.
