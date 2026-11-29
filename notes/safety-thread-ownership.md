# Moving a checker between workers

A worker now owns the checker it borrows from the language-server pool. The pool can see that it is busy and remember its identity, but cannot access its contents until the worker returns it. The compiler's built-in pool gets the same exclusivity from a mutex guard. Both handoffs require Rust to verify that the checker can move across threads.

This branch removes 27 unsafe sites outside operating-system interfaces. The campaign started at 356 sites, the core branch had already reached 319, and this branch reaches 292. Eleven of the 27 removals were handwritten declarations about which types can cross threads. Nine such declarations remain outside operating-system code.

| Cumulative change | Non-interface sites | All sites | Tokens inside unsafe |
| --- | ---: | ---: | ---: |
| Starting core branch | 319 | 434 | 8,560 |
| Movable checkers and synchronized mapped-type cache | 311 | 426 | 8,553 |
| Owned symbol-table containers | 297 | 412 | 8,331 |
| Owned language-server checker handles | 292 | 407 | 8,220 |

The campaign's lexical scorer uses the original commit to fix the operating-system boundary and account for test coverage. The two existing integration test files that used the old pool constructor still run. The scorer carries forward their last unsafe sites, so neither contributes to the reduction.

## Which promises went away

In Rust, `Send` means ownership can move to another thread. `Sync` means multiple threads can hold ordinary shared references. The arena handle still grants both traits without checking the payload. Any box or container below that contains an arena handle inherits that outstanding obligation.

| Removed declaration | What the code used to promise | What enforces it now |
| --- | --- | --- |
| Built-in checker slot, `Send` | A worker may take over the previous worker's checker and region. | The slot is a standard mutex. Its contents must satisfy the mutex's thread-transfer bound. |
| Built-in checker slot, `Sync` | Workers cannot enter the same checker concurrently. | Each holder needs the slot's mutex guard. |
| External checker box, `Send` | Moving the box to a worker moves all its checker state. | Moving the owned box requires its contents to implement `Send`. Deferred callbacks have that bound, immutable shared slices use atomic reference counts, and synthetic node factories are local to their operations. A fork sees the seed's link data without sharing its mutable ID generator. |
| External checker box, `Sync` | The box could be shared by reference while the project pool enforced exclusivity separately. | The checker box only moves. The request handle owns it until release, and the pool accepts it back by value. |
| Seed worker's result, `Send` | The parent may take over the worker's final checker. | Joining the worker returns its owning box. The join handle checks the result's transfer bound. |
| Published seed, `Send` | A reference to the seed could be transferred as frozen state. | A process-lifetime static owns the box received from the worker. Sharing the published checker still has a separate explicit `Sync` declaration. |
| Frozen cell, `Send` | The cell may move when its contents can move. | The underlying standard-library `UnsafeCell<T>` has that same bound. |
| Symbol entry buffer, `Send` | Its raw allocation had one owner and its entries could move. | A standard vector owns the allocation and requires movable entries. |
| Symbol entry buffer, `Sync` | Readers could traverse only initialized entries without mutating the buffer. | A shared vector exposes a shared slice with the element type's sharing bound. |
| Symbol index, `Send` | Moving a tagged word transferred ownership of a boxed index, if present. | An optional box owns the index. The filter occupies its own integer. |
| Symbol index, `Sync` | A shared tagged word could be interpreted and read as the right payload. | Rust distinguishes the optional hash table from the integer filter. The box inherits the table's sharing bound. |

Sixteen more sites disappear. Copying the frozen seed's mapped-type property cache now takes a mutex. Seven raw vector operations become ordinary vector allocation, growth, access and drop. Three raw index operations become optional-box access and drop. The final five were the unsafe external handle constructor, its two dereferences and the project pool's two calls to the constructor.

The mapped-type cache publishes its completed index slice once. Its relaxed atomic marks recursive entry by the active checker. The marker carries no data between workers. A fork takes its own copy before updating the seed's table. The symbol table keeps its small-table filter and indexed lookup and uses two more machine words per table on a 64-bit build.

External Rust pool implementations must migrate from `CheckerHandle::from_raw` and `PooledChecker::as_non_null` to `CheckerHandle::from_owned(checker, release)`. The release callback receives the checker by value. The language-server pool records a held checker's address only for existing identity queries. Cancellation disposes of the returned checker through the existing region and data-lease rules.

The project pool also holds its program owner while it waits for a checker. Previously it dropped its first reference before acquiring the semaphore, then tried to take another reference after constructing the checker. The request handle now acquires its reference before the first reference goes out of scope. The program's teardown operation still relies on all users having finished with any escaped arena data.

## What still needs a proof

| Remaining declaration | Count | Why a hand-written promise remains |
| --- | ---: | --- |
| Arena handle, `Send` and `Sync` | 2 | Every worker can reach arena objects through this handle, including ordinary mutable cells. Giving it a payload sharing bound produced seven compiler errors in the first failing syntax-tree crate alone. The node header also gives access to an erased trailing payload. A proof must cover what the node can reach. |
| Frozen cell, `Sync` | 1 | Shared symbol tables still expose mutation through a shared reference. Binder and checker phases must obey the writer-ownership convention. |
| Published checker seed, `Sync` | 1 | The optional shared graph allows workers to fork a frozen checker. A private field restricts access, but fork construction still has to read the seed without mutating it. |
| Region allocator, `Send` and `Sync` | 2 | Regions move between workers. Their reentrant lock guards allocation and dropping a region can run destructors for its contents. |
| Spare arena, `Send` | 1 | A worker transfers exclusive ownership of raw allocator state to its successor. |
| Memory reporter and debug freeze registry, `Send` | 2 | Each registry retains addresses of per-thread allocators and depends on the writers having stopped before it inspects them. |

The other four declarations cover macOS file-event stream and callback handles. Across the whole tree the declaration count goes from 24 to 13.

The seed is the one remaining declaration outside the core allocator, cell and handle modules. A fork keeps references to the seed's lookup maps after construction. Putting the whole seed behind a mutex would make those references outlive its guard. Removing this declaration requires a separately typed, immutable owner for the maps that outlive construction.

## Cost on real projects

Each step was paired against the same starting commit on one 16-vCPU Graviton4 instance. Each pair used release binaries with the same flags, a fresh home and temporary directory, and no incremental or emitted files. The order alternated. After one warmup pair, there were five pairs per project for single-threaded instructions, five separate pairs for default-checker peak RSS, and ten pairs for 16-checker fast-mode wall time. Every measured pair matched on exit status, stdout and stderr.

| Cumulative change | Single instructions, webpack | typeorm | t3code-server | Fast wall, t3code-server | Fast wall, vscode |
| --- | ---: | ---: | ---: | ---: | ---: |
| Movable checkers | +0.002% | +0.100% | −0.017% | +0.95% | +0.09% |
| With owned symbol tables | −0.163% | −0.018% | −0.240% | +0.76% | +0.21% |
| With owned request handles | −0.169% | −0.019% | −0.239% | +1.33% | +0.97% |
| With the program held across checkout | −0.166% | −0.023% | −0.238% | +0.98% | +0.45% |
| With checked reads of frozen seed pages | −0.163% | −0.016% | −0.243% | +0.31% | +0.36% |

| Project | Single instructions before | After | Default peak RSS before | After | Paired RSS change |
| --- | ---: | ---: | ---: | ---: | ---: |
| webpack | 10,032,554,183 | 10,016,311,460 | 416,920 KiB | 419,496 KiB | +0.62% |
| typeorm | 5,765,323,824 | 5,764,303,338 | 246,372 KiB | 244,732 KiB | +0.98% |
| t3code-server | 45,511,827,608 | 45,401,772,356 | 1,875,632 KiB | 1,898,888 KiB | +1.29% |

Fast-mode median wall time was 1.842 s before and 1.854 s after on t3code-server, and 1.199 s before and 1.203 s after on vscode. The percentages are medians of the paired changes. The individual before and after columns are medians within each arm. The largest single-threaded instruction increase at any step was +0.10% and the largest default peak RSS increase was +1.61%.

Three separate builds of the starting code changed just one mapped-type cache field apiece. With lazy members enabled and one checker, t3code-server performed 99,520 mapped member lookups and 3,118 mapped index queries. Five alternating pairs per change gave instruction differences of −0.001% for the relaxed recursion marker, +0.017% for locking the member map, and −0.002% for publishing the index slice once. Each pair matched on diagnostics and exit status.

## Testing both pointer formats

The CI thread-sanitizer build uses native pointers. Its 13 cases passed with zero reports. With the shipping four-byte handle representation, the first instrumented binary aborted before the first workload because the shipping arena address falls in ThreadSanitizer's reserved address space. Linux x86-64 thread-sanitizer builds now reserve the same 32 GiB of eight-byte slots at 4 GiB. The shipping address stays at 64 TiB plus 4 GiB. The compressed build then passed the same 13 cases with zero reports. These workloads cover parallel checking, build, watch and the language server.

The regression suite passed all 86 fixtures. Conformance passed 13,700 cases in each history and all 38 scheduling runs. The Go language-service harness reported 4,149 passing cases and 413 skipped cases. The compiler, language-server and project integration binaries passed 39, 81 and 147 tests respectively. Source lint and workspace Clippy passed.

### Reads of the optional frozen checker graph

The regular sanitizer gate leaves the optional shared graph off. In a checked build with it enabled, webpack aborted on the starting commit and on the branch before the final fix. The fault also occurred with region logging off. The Graviton backtrace showed an atomic compare-and-exchange in a symbol-table lookup. The reader was incrementing the checked borrow count on a page the seed had already made read-only.

Only checked seed tables now allocate their borrow count separately. Readers still take and release counted borrows. The table stays on its read-only arena page, and a request for mutable access to a published seed table is rejected. In the default release configuration the optional count has no storage or instructions. A process-isolated integration case freezes a real region, reads the same table from two threads, and checks that a mutable borrow is rejected.

On both Graviton and x86, the checked build then completed webpack with 16 checkers. The instrumented freeze log confirmed that a seed was published. Diagnostics and exit status matched a run of the same binary with sharing switched off. The protected-page regression passed in both pointer formats.

The x86 ThreadSanitizer builds also ran this 16-checker workload with the graph on and off. Both pointer formats reported zero races, logged the freeze when enabled and returned the same diagnostics and exit status as their matching graph-off run. Before the fix, the extra compressed sanitizer run had stalled for more than five minutes after logging the freeze and was stopped. The non-sanitized checked build supplied the fault backtrace.

On the same x86 machine, Miri passed 9 native-pointer arena cases, 14 compressed arena and packed cases, 5 syntax-tree and symbol cases, and 14 compressed cases under Tree Borrows, on both the starting and final code. These are 42 executions across four configurations. The separate negative control on each revision produced the expected strongly protected reference error.

## Reproduce on a build box

Use the catalog project revisions, Rust 1.100.1 and the Go oracle at the commit pinned in the workspace manifest. Check out the original campaign commit at `$CAMPAIGN`, the lane starting commit at `$BASE` and the final code at `$CANDIDATE`. The scorer's boundary comparison always uses the original campaign checkout. For each candidate use a new work and output directory.

```sh
node "$SCORER/components/unsafe.mjs" --cand-src "$CANDIDATE" --base-src "$CAMPAIGN" \
  --work /tmp/checker-thread-count --out /tmp/checker-thread-count.json --lexical-only
```

Build the CLI in both the starting and candidate checkouts with `cargo build --release --locked -p tsrs_cli`. Prepare projects with `node bench/bench.mjs prepare --projects webpack,typeorm,t3code-server,vscode`. From each prepared solution directory, use the relative project from the catalog with each binary. Omit the single-threaded flag when measuring default peak RSS. For fast mode use `--fast --checkers 16`.

```sh
perf stat -e instructions:u -- /usr/bin/time -f '%M' "$CLI" -p "$PROJECT" \
  --noEmit --incremental false --pretty false --singleThreaded
```

For the sanitizer, use the x86-64 Linux setup, nightly and workload preparation in the repository's CI workflow. Build and run once per feature list, keeping each run's results in a separate directory.

```sh
export RUSTUP_TOOLCHAIN=nightly-2026-10-04
cargo build --profile dev --locked -p tsrs_thread_sanitizer
for features in tsrs_core/plain-ptrs,tsrs_cli/system-alloc tsrs_cli/system-alloc; do
  RUSTFLAGS=-Zsanitizer=thread CARGO_PROFILE_CI_DEBUG=line-tables-only CARGO_PROFILE_CI_STRIP=false \
    cargo build --profile ci --locked -p tsrs_cli -Zbuild-std \
    --features "$features" --target x86_64-unknown-linux-gnu
  target/debug/tsrs_thread_sanitizer target/x86_64-unknown-linux-gnu/ci/tsrs \
    --projects xstate-main,webpack
done
```

References: campaign `a43e95ed`, lane start `6397e178`, movable checker `83289f74`, symbol tables `7a99e443`, sanitizer arena `9a7a6b9e`, owned handles `f1043e22`, program keepalive `140f8be3`, protected-page fix `db7ba321`, feature-test lint `187e9f9b`. The sanitizer workload is in `tasks/thread_sanitizer` and its CI configuration is in `.github/workflows/ci.yml`.
