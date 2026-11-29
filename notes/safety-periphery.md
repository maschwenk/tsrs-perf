# Borrowing printer output and AST fields

The branch removes 18 unsafe tokens from the source. The campaign counter falls from 356 to 346 outside operating-system interfaces. The largest change is in the generated syntax tree. Eight field accesses now use the concrete payload type, and one checked borrow replaces their separate pointer calculations. Printing no longer stores the caller's writer or source-map pointer in the reusable printer.

| Step | Non-boundary sites before → after | All scored sites before → after | Change within the group |
| --- | ---: | ---: | --- |
| Tests | 356 → 358 | 471 → 468 | 28 → 22 source sites, with every test retained. |
| Parser example | 358 → 357 | 468 → 467 | 9 → 8 source sites. |
| Generated fields | 357 → 350 | 467 → 460 | 12 → 4 generated sites, with one new checked header borrow. |
| File decoding | 350 → 349 | 460 → 459 | 6 → 5 string sites. |
| Printer | 349 → 346 | 459 → 456 | 4 → 1 printer sites. |

Three test files still have their assertions but lost their last unsafe operation. The counter carries all three old sites forward. Two formerly matched frozen operating-system allowances. This raises the test step's non-boundary count by two even though the source loses six sites. The final lexical total is 453 against 471 at the starting revision.

## Which obligations disappeared

The test and example files remain in place. Each row describes a removed source site. The field projections share the node representation the parser already uses. They eliminate a second calculation of the address of a field within the payload. The underlying arena still relies on its own invariants.

| Removed site | Why the old code needed a proof | What the replacement guarantees |
| --- | --- | --- |
| Scenario test worker | A spawned thread required a process-lifetime reference to an element of a local vector. | The thread builder borrows the scenario under the outer thread scope. The same stack size, panic handling, join and baseline comparison remain. |
| macOS descriptor-limit watch test | A post-fork callback ran before exec and had to use only async-signal-safe operations. | The child shell sets both descriptor limits and replaces itself with the watch process. Its arguments are passed as separate words. |
| Unix signal tests | The test passed a raw PID to the C signal function. | The system signal utility receives the child's numeric ID and the same signal. The tests still check status, output and when the API server exits. |
| Watch descriptor reuse | Querying a raw descriptor for validity needed the native file-control call. | The isolated test reuses the same numerical descriptor and observes closure from the other end of a pipe. A successful one-byte write proves that the reader remains open. A broken pipe proves it closed. |
| API memory test, allocator declaration | The test declared the native function and had to match glibc's ABI. | It imports the signature from the workspace's existing libc version. The in-process call and its RSS assertion remain. |
| CLI memory test, allocator declaration | The second test declared the same native function independently. | It imports the same glibc binding and measures the same process immediately after trimming. |
| Parser oracle resource declaration | The example declared the native ABI, guessed a buffer size and indexed counters by hand. | The example uses the existing libc declaration, the native structure's size and alignment, and the offsets of the two named fields. The native write still has one explicit unsafe call. |
| Flow-node base | A byte offset selected an embedded flow-node base. | A match borrows the declared field of the selected variant. |
| Exportable base | A byte offset selected an embedded exportable base. | A match borrows the declared field of the selected variant. |
| Locals-container base | A byte offset selected an embedded locals-container base. | A match borrows the declared field of the selected variant. |
| Function-like base | A byte offset selected an embedded function-like base. | A match borrows the declared field of the selected variant. |
| Class-like base | A byte offset selected an embedded class-like base. | A match borrows the declared field. The reparser also borrows its input for the result. |
| Body base | A byte offset selected an embedded body base. | A match borrows the declared field of the selected variant. |
| Literal-like base | A byte offset selected an embedded literal-like base. | A match borrows the declared field of the selected variant. |
| Template-literal-like base | A byte offset selected an embedded template-literal-like base. | A match borrows the declared field of the selected variant. |
| Virtual file decoding | A second copy of the validation and unchecked transfer had the same obligation. | The decoder reuses the existing validated SIMD conversion and applies replacement to the original bytes on error. BOM and UTF-16 handling are unchanged. |
| Printer writer read | A raw pointer erased the lifetime of the caller's writer. | The active print job holds the mutable borrow and can reborrow it for reads. |
| Printer writer mutation | The raw pointer's exclusive access depended on restoring the printer field after emission. | The mutable borrow belongs to one call and cannot survive unwinding. The semicolon adapter borrows the same writer. |
| Printer source map | Mutating the generator through a raw pointer required that the caller still owned it. | The job borrows the caller's generator for the duration of the write. |

The generator adds one new unsafe operation on the AST header. It checks the payload tag in release builds and returns a borrow tied to the live header. The ordinary and rare-tail allocations have the same payload offset. The arena exposes the provenance of the entire chunk when it creates it. After that typed borrow, the compiler checks each field projection. The eight removed sites had separate field-type and field-offset obligations. Seven sites disappear after counting the new header operation.

## Remaining sites

| Sites | What still requires them |
| ---: | --- |
| 8 arena tests and 2 reservation tests | The tests exercise raw free-list operations, region reuse, committed-page contents and an ignored Miri negative control. Those are the allocator lane's contracts. |
| 3 checker or program tests | Two test pools hand out an externally owned checker and must take it back on release. The third test frees an unshared program after checking the region containing its bound locals. They need the corresponding ownership APIs. |
| 1 poison test | The observation is a volatile read of previously freed, deliberately retained storage. Reading a live copy would test a different property. |
| 8 OS calls and declarations in tests | Two trim the glibc allocator before measuring RSS. Three inspect the security descriptor on a live Windows named pipe. Two read a macOS kernel wakeup record. One changes the open-file limit midway through the kqueue test. These operations already have the OS allowance. |
| 8 parser example sites | Seven implement and delegate the global allocator so the oracle can count allocation and reallocation calls. One calls the kernel to sample the process's hardware counters. Both measurements remain in the example. |
| 4 generated field sites | Two read the required or optional node name. One reads modifiers. One reads the declaration base. The selected patch retains these offset tables after the full typed rewrite exceeded the speed budget. |
| 1 validated UTF-8 transfer | The existing SIMD routine proves the byte buffer is valid UTF-8 before transferring its ownership to a string. The standard checked conversion was slower on all three ASCII lengths. |
| 4 JavaScript string sites | A byte-backed rune encoder reached four type errors at the scanner's string and regular-expression escape boundaries. Token values, literal constructors and the packed text handle currently require Rust strings. Lone surrogates cannot cross that boundary as valid UTF-8. Keeping their bytes requires changing the packed text representation and its consumers together. |
| 1 visitor hook | The returned visitor captures an emit context that may belong to a reclaimable scratch region. Using the factory's existing context handle would leave the same lifetime obligation. The visitor needs to borrow the scratch owner or retain a lease. |

## Rejected changes

Matching the entire syntax-tree variant for every field added 3.27%, 3.34% and 1.73% single-threaded instructions on webpack, typeorm and t3code-server in a two-pair screen. Dispatching on the tag directly reduced those figures to 1.64%, 1.68% and 0.89%. An explicit field-presence table increased them to 2.00%, 2.10% and 1.09%. Keeping the offset tables for names and modifiers alone still added 0.69% and 0.76% on the first two projects. Keeping only names and declarations cost 0.90% and 0.93% on those projects. This led to keeping all three hot lookups.

The checked standard-library conversion increased the instructions spent validating ASCII by 40%, 172% and 188% for 128-byte, 4-KiB and 64-KiB buffers. Each arm converted 128 MiB of data per run in four alternating pairs, recycling the same buffer. File decoding therefore uses the existing SIMD conversion. Both the ASCII case-conversion fast path and the validated buffer transfer keep their original implementation.

A trial that initialized a word buffer before the macOS wakeup query removed a separate initialization assertion. Editing the native-call function made its remaining call lose the frozen boundary allowance and fail the boundary gate. The branch keeps the original typed kernel record in that test. A separate trial used Rustix to set the macOS watcher limit, but still needed the operating-system operation to change the hard limit midway through the test.

## Verification

Each of the five code commits ran both compiler histories against the pinned Go reference on the same Linux Arm machine. Each history passed 13,700 conformance cases. Each commit also passed 86 regression fixtures, 4,149 top-level Fourslash tests, the all-target Clippy check with warnings denied, and the source inventory lint. Fourslash reported 413 skips. Regenerating the AST on the machine and formatting it reproduced the checked-in file exactly. All five gates in the full unsafe component passed for each commit, including the dependency scan, which found 16,576 sites on both arms.

The scenario runner also ran the same 550 pinned Go scenarios before and after the scoped-thread change. Both runs had 523 passes, the same 27 failing identities and zero crashes. One already-failing incremental case varied in an internal symbol number across both the candidate comparison and a repeat of the unchanged base. The final branch also passed 18 printer tests, nine API/CLI memory tests, and three Unix signal tests.

All nine positive Miri arena tests passed on the base and the candidate, with two ignored by the ordinary test filter. The 13 ThreadSanitizer workloads passed on the candidate product code. Both tools used plain pointers. The AST build-and-walk test also passed under Miri on both revisions. Miri warns that exposed provenance can hide pointer errors. A separate type check accepted a literal field borrowed for the input node’s lifetime and rejected a process-lifetime return. The Darwin file-watcher tests passed a macOS-target Clippy check on Linux, and a host-side pipe probe exercised 1,000 rounds of descriptor reuse. The macOS ABI check confirmed that the named instruction and cycle fields match the original word offsets. The native Darwin tests still need a macOS runtime. On Linux, the parser example produced the same tree hash and the same 54 and 49 allocation counts in two rounds on the public webpack declaration file. Both file-system BOM tests passed. In a separate focused test, the retained file decoder compared equal on invalid input and on UTF-8 and UTF-16 BOMs, and used 1.92%, 0.25% and 0.02% fewer instructions on 128-byte, 4-KiB and 64-KiB ASCII buffers.

The benchmark built release binaries in the same checkout on one Graviton machine. For each project and step it ran four pairs, alternating which binary ran first. Each process received a fresh home and temporary directory. Exit status and both output streams matched the pinned Go compiler on every measured invocation. Single-threaded instructions came from `perf stat -e instructions:u`, and maximum RSS came from GNU time with the default checker count. The table reports the median for each binary and the median of the four paired ratios. Tests and example changes produced a byte-identical release compiler.

| Step | Project | Single-thread instructions, billions (base → step) | Paired change | Default peak RSS, MiB (base → step) | Paired change |
| --- | --- | ---: | ---: | ---: | ---: |
| Tests | webpack | 10.1589 → 10.1594 | +0.005% | 406.3 → 407.4 | +0.363% |
| Tests | typeorm | 5.8350 → 5.8344 | -0.006% | 236.7 → 236.2 | -0.299% |
| Tests | t3code-server | 45.8444 → 45.8474 | +0.005% | 1837.7 → 1829.9 | -0.480% |
| Example | webpack | 10.1588 → 10.1589 | +0.000% | 407.2 → 407.2 | +0.330% |
| Example | typeorm | 5.8345 → 5.8345 | -0.001% | 237.5 → 236.8 | -0.468% |
| Example | t3code-server | 45.8468 → 45.8457 | -0.002% | 1833.8 → 1831.7 | -0.104% |
| Generated | webpack | 10.1584 → 10.1982 | +0.392% | 403.9 → 406.8 | +0.718% |
| Generated | typeorm | 5.8344 → 5.8618 | +0.467% | 237.0 → 235.8 | -0.579% |
| Generated | t3code-server | 45.8496 → 45.9303 | +0.175% | 1830.5 → 1829.9 | +0.076% |
| Strings | webpack | 10.1583 → 10.1975 | +0.384% | 406.1 → 406.2 | -0.056% |
| Strings | typeorm | 5.8343 → 5.8620 | +0.472% | 235.0 → 236.4 | +0.653% |
| Strings | t3code-server | 45.8462 → 45.9564 | +0.240% | 1832.2 → 1830.9 | +0.058% |
| Printer | webpack | 10.1595 → 10.1972 | +0.372% | 408.4 → 405.6 | -0.365% |
| Printer | typeorm | 5.8353 → 5.8619 | +0.456% | 235.7 → 236.3 | +0.262% |
| Printer | t3code-server | 45.8530 → 45.9412 | +0.184% | 1832.5 → 1832.3 | +0.052% |

## Reproduction

Use an export of the campaign reference for the lexical count. On the Linux benchmark machine the same component without `--lexical-only` checks compiler-generated code and the dependency tree.

```sh
node "$SCORER/components/unsafe.mjs" --cand-src "$PWD" --base-src "$BASE_EXPORT" --work "$COUNT_WORK" --out "$COUNT_WORK/result.json" --lexical-only
git diff 5d79934b d161bb9f -- tools/gen-ast/gen-ast.ts
node tools/gen-ast/gen-ast.ts
rustfmt --edition 2024 crates/tsrs_ast/src/generated.rs
git diff --exit-code -- crates/tsrs_ast/src/generated.rs
```

For the executable comparison, prepare the catalog once. Build each revision in the same directory and copy its binary aside. Run the following two measurements from the project directory, once per arm in each pair. The typeorm catalog entry includes its checked-in overlay.

```sh
node bench/bench.mjs prepare --projects webpack,typeorm,t3code-server --work-dir "$BENCH_WORK"
cargo build --locked --release -p tsrs_cli
perf stat -e instructions:u -- "$BINARY" -p . --noEmit --incremental false --pretty false --singleThreaded
/usr/bin/time -f %M "$BINARY" -p . --noEmit --incremental false --pretty false
```

References: integration base `6fdd5f14062a4f52cc5d6aac48ddb8bc9111c9b8`, campaign reference `a43e95ed`, implementation `939422c01ce4192d732fd8631e874d59d7b2c877`, Go reference `3e9236361fa97a9e6c685f4833ac457ae2d8c50a`, webpack `b54c5e2aa26d`, typeorm `fe9239428751`, t3code-server `9bd1d8009a6b`.
