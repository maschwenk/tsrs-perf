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

## Cost on real projects

Each step was paired against the same starting commit on one 16-vCPU Graviton4 instance. Each pair used release binaries with the same flags, a fresh home and temporary directory, and no incremental or emitted files. The order alternated. After one warmup pair, there were five pairs per project for single-threaded instructions, five separate pairs for default-checker peak RSS, and ten pairs for 16-checker fast-mode wall time. Every measured pair matched on exit status, stdout and stderr.

| Cumulative change | Single instructions, webpack | typeorm | t3code-server | Fast wall, t3code-server | Fast wall, vscode |
| --- | ---: | ---: | ---: | ---: | ---: |
| Movable checkers | +0.002% | +0.100% | −0.017% | +0.95% | +0.09% |
| With owned symbol tables | −0.163% | −0.018% | −0.240% | +0.76% | +0.21% |
| With owned request handles | −0.169% | −0.019% | −0.239% | +1.33% | +0.97% |

| Project | Single instructions before | After | Default peak RSS before | After | Paired RSS change |
| --- | ---: | ---: | ---: | ---: | ---: |
| webpack | 10,032,856,714 | 10,016,111,932 | 417,200 KiB | 419,980 KiB | +0.87% |
| typeorm | 5,765,281,912 | 5,764,266,435 | 243,784 KiB | 246,104 KiB | +0.61% |
| t3code-server | 45,511,935,519 | 45,402,947,311 | 1,875,764 KiB | 1,898,056 KiB | +1.19% |

Fast-mode median wall time rose from 1.838 s to 1.864 s on t3code-server and from 1.201 s to 1.211 s on vscode. The percentages are medians of the paired changes. The individual before and after columns are medians within each arm. The largest single-threaded instruction increase at any step was 0.10% and the largest default peak RSS increase was 1.61%.

## Testing both pointer formats

The CI thread-sanitizer build uses native pointers. Its 13 cases passed with zero reports. With the shipping four-byte handle representation, the first instrumented binary aborted before the first workload because the shipping arena address falls in ThreadSanitizer's reserved address space. Linux x86-64 thread-sanitizer builds now reserve the same 32 GiB of eight-byte slots at 4 GiB. The shipping address stays at 64 TiB plus 4 GiB. The compressed build then passed the same 13 cases with zero reports. These workloads cover parallel checking, build, watch and the language server.

The regression suite passed all 86 fixtures. Conformance passed 13,700 cases in each history and all 38 scheduling runs. The Go language-service harness reported 4,149 passing cases and 413 skipped cases. The compiler, language-server and project integration binaries passed 39, 81 and 147 tests respectively. Source lint and workspace Clippy passed.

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

References: campaign `a43e95ed`, lane start `6397e178`, movable checker `83289f74`, symbol tables `7a99e443`, sanitizer arena `9a7a6b9e`, owned handles `f1043e22`. The sanitizer workload is in `tasks/thread_sanitizer` and its CI configuration is in `.github/workflows/ci.yml`.
