# Huge pages and code layout on Linux arm64

Enabling mimalloc heap huge pages in the Linux arm64 executable gave **1.069× default speed and 1.086× fast speed** in the five-project plain-release comparison on a 16-core Graviton4. Peak RSS increased **12.2% and 21.6%**. The candidate was faster in all ten project/mode medians. Keep the existing default for a memory-sensitive deployment. Users who accept the memory cost can already test heap huge pages with `MIMALLOC_ALLOW_THP=1`.

The compiler already requests huge pages for its larger thread-arena chunks. The added advice applies to the allocator heap, where a worker touching a partially occupied 2 MiB page brings the whole page into memory.

The environment-setting screen used the same unchanged plain-release executable on both sides. In three paired rounds on the five projects, it reduced elapsed time by 7.1% in default mode and 7.4% in fast mode. Peak RSS rose 12.1% and 21.4%. The largest individual cost was 34.3% on t3code-server in fast mode. Minor faults fell 96% and 90%, system CPU time fell 56% and 49%, and userspace instructions changed by less than 0.2% on average. These measurements explain why an allocator change can save time on a flat CPU profile. They also put the improvement far below the campaign's twofold target.

Moving executable mappings onto anonymous huge pages reduced instruction TLB walks by roughly 60% and moved average wall time by less than 1%. Prefaulting every large worker chunk increased peak memory by about 10% in default mode and 17% in fast mode, again with less than 1% change in average wall time. Both results were within the resolution of this three-round screen.

Doubling the initial and maximum thread-arena chunk sizes yielded 0.996× / 1.000× with approximately unchanged peak RSS. A 2 MiB-aligned executable with explicit advice yielded 0.999× / 1.000×. On this kernel, a live mapping sample showed 0 KiB of file huge pages even in the advised executable segment. The anonymous-copy variant obtained 20 MiB of executable huge pages on the same workload. BOLT already aligns its new executable segment to 2 MiB in the shipped build.

Two allocator probes tried to retain the speed at lower peak RSS. Starting workers' arena searches at the same location still cost about 12% / 22% in peak memory. Giving physical pages to newly committed allocator slices raised peak memory by 19% / 36% and made the compiler slower. Neither probe belongs in the binary.

## Two ways to reduce the memory cost

These are two alternating rounds on t3code-server and vscode, comparing each setting with the same unchanged release executable on one 16-core machine. Numbers are geometric means of the two projects. Speedup is baseline wall time divided by variant wall time. The memory column gives the change in peak RSS against that baseline.

| Allocator settings | Default speedup | Default memory | Fast speedup | Fast memory |
| --- | ---: | ---: | ---: | ---: |
| Enable heap huge pages | 1.056× | +17.1% | 1.082× | +34.7% |
| Also start with 32 MiB reservations | 1.058× | +16.7% | 1.082× | +33.2% |
| Also disable eager commit, using normal reservation sizes | 0.991× | −0.1% | 0.985× | +0.5% |
| Smaller reservations and immediate purging at 64 KiB | 1.020× | +14.5% | 1.034× | +28.4% |

The smaller reservations retained nearly all the peak-memory cost. Deferring commit brought peak memory back to baseline and erased the speed gain. Both modes produced the same stdout, stderr and exit status across these comparisons.

## Build policy under test

The experimental branch enables mimalloc's native huge-page default on Linux arm64. It keeps the earlier explicit allocator policy on Android and other Linux architectures. On Linux arm64 the startup hook leaves the process's inherited huge-page policy alone. The change adds no flag, thread, cache, training input or release step. An explicit `MIMALLOC_ALLOW_THP` continues to be handled by mimalloc.

## Correctness

The candidate matched the pinned Go compiler on all five projects in default mode and the integration baseline on all five in fast mode. Each comparison used the exit status and the exact stdout and stderr bytes. The reference checkout matched the pin `3e9236361fa97a9e6c685f4833ac457ae2d8c50a`.

The candidate's CI-profile conformance runner passed all 13,700 supported error baselines in each history with 1,748 skips. It exited successfully for all configured baseline types in both runs. The plain-release candidate passed all 86 regression fixtures at this integration tip. The source lint and all-target Clippy passed on the lane box.

With `--singleThreaded`, two additional alternating pairs per project gave 6.7% lower elapsed time and 3.6% higher peak RSS on the five-project geometric mean. Retired userspace instructions changed by −0.1% on the mean. By project the changes were −0.1% on t3code-server, −0.1% on vscode, −0.4% on mikro-orm, less than 0.1% on lobehub and +0.1% on a large private monorepo. All 20 runs agreed on output and exit status within each project.

The earlier x86 measurements that motivated the original policy are in [the allocator memory note](mem-no-thp.md). The reason to repeat them was the different processor, page-fault profile and worker count.

## Reproducing the comparisons

The unchanged revision is `6fdd5f14062a4f52cc5d6aac48ddb8bc9111c9b8`. The binary-policy candidate is `666d14066e2af9a63e4f10a42914ade30938475e`. Both plain binaries were built with `cargo build --locked --release -p tsrs_cli --bin tsrs` from their respective clean trees. The older campaign baseline lacks the in-place union improvement shared by both revisions in this comparison.

From a prepared project's root, set `bin` to the absolute path to either binary and `config` to its TypeScript configuration. One observation in the follow-up used this invocation. Set the positional arguments to empty for default mode or to `--fast` for fast mode. Alternate both binaries on the same host and compare medians of within-round ratios.

```sh
run_tmp=$(mktemp -d)
env -i PATH="$PATH" LANG=C.UTF-8 HOME="$run_tmp" TMPDIR="$run_tmp" \
  perf stat -x, -o "$run_tmp/counters" \
    -e instructions:u,cycles,stall_frontend,stall_backend,itlb_walk,dtlb_walk,page-faults -- \
  /usr/bin/time -o "$run_tmp/time" -f '%e %U %S %M %R %F' \
  "$bin" -p "$config" --noEmit --incremental false --pretty false "$@"
```

The host used a 4 KiB base page, a 2 MiB huge page and Linux 7.0.0-1014-aws. The ordinary kernel mode was `madvise`. The host-wide `always` row measures a system configuration. The shipped executable used conformance, xstate-main and webpack for profile-guided training, then BOLT profiles from xstate-main and webpack. All five timed projects were outside the training set.

The following are the unchanged release executable's reference medians from the first screen. Each cell reports elapsed seconds / total CPU seconds / system CPU seconds.

| Project | Default | Fast |
| --- | ---: | ---: |
| t3code-server | 3.97 / 13.26 / 0.50 | 1.88 / 13.58 / 0.43 |
| vscode | 4.31 / 16.89 / 0.60 | 1.23 / 16.86 / 0.73 |
| mikro-orm | 2.96 / 10.51 / 0.42 | 0.89 / 11.14 / 0.42 |
| lobehub | 12.23 / 47.20 / 1.43 | 6.01 / 83.33 / 1.85 |
| A large private monorepo | 30.05 / 102.35 / 3.22 | 8.68 / 126.07 / 3.23 |

<!-- release -->
## Plain release on 16 cores

Three alternating rounds on one m8g.4xlarge. The reference was the second copy of the unchanged binary in the rotation. Its first copy had unusually large system times on the first use of two projects. The fast t3code-server cell of the second round was rerun in its entirety because its timing supervisor paused. Runs used a new home and temporary directory, no daemon, no emit and incremental compilation disabled. The OS file cache stayed warm after the first pass. For this initial screen the timer surrounded perf and the compiler. Exit status and stdout were checked for both modes.

Each cell shows default / fast. Speedup is reference wall time divided by variant wall time. Each project contributes equally to the geometric mean.

| Variant | t3code-server | vscode | mikro-orm | lobehub | A large private monorepo | Five-project mean |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Unchanged executable | 0.992 / 0.996 | 1.004 / 1.009 | 0.989 / 0.989 | 0.998 / 1.007 | 0.981 / 1.004 | 0.993 / 1.001 |
| Heap huge pages | 1.068 / 1.083 | 1.076 / 1.088 | 1.083 / 1.102 | 1.057 / 1.085 | 1.097 / 1.043 | 1.076 / 1.080 |
| System-wide huge pages | 1.074 / 1.090 | 1.068 / 1.090 | 1.077 / 1.102 | 1.057 / 1.087 | 1.092 / 1.114 | 1.073 / 1.097 |
| Executable on anonymous huge pages | 0.953 / 1.014 | 1.017 / 0.993 | 0.999 / 1.006 | 1.008 / 1.003 | 0.999 / 1.000 | 0.995 / 1.003 |
| Populate large thread chunks | 0.972 / 1.000 | 1.018 / 0.993 | 0.978 / 0.995 | 1.002 / 1.009 | 0.995 / 1.028 | 0.993 / 1.005 |
| Eager commit, no delayed purge | 0.979 / 1.005 | 0.992 / 1.005 | 0.976 / 0.993 | 1.005 / 0.999 | 1.010 / 1.034 | 0.992 / 1.007 |

Peak RSS changes, with positive values indicating more resident memory.

| Variant | t3code-server | vscode | mikro-orm | lobehub | A large private monorepo | Five-project mean |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Unchanged executable | +0.1% / +0.3% | -0.0% / +0.1% | -0.5% / +0.2% | +0.1% / +0.4% | -0.1% / +0.3% | -0.1% / +0.3% |
| Heap huge pages | +18.7% / +34.3% | +15.6% / +31.4% | +16.0% / +29.9% | +7.7% / +9.1% | +3.3% / +5.6% | +12.1% / +21.4% |
| System-wide huge pages | +18.3% / +37.8% | +15.9% / +33.7% | +17.0% / +29.6% | +7.3% / +9.7% | +3.3% / +5.5% | +12.2% / +22.6% |
| Executable on anonymous huge pages | +0.3% / -0.1% | +0.6% / +0.4% | +0.7% / -0.0% | +0.3% / +0.9% | +0.0% / +0.0% | +0.4% / +0.2% |
| Populate large thread chunks | +12.1% / +19.2% | +12.4% / +35.5% | +14.0% / +22.2% | +7.9% / +6.2% | +2.5% / +4.0% | +9.7% / +16.9% |
| Eager commit, no delayed purge | +0.1% / -0.9% | +0.2% / +0.3% | +0.6% / +1.0% | +0.8% / +1.0% | +0.3% / +0.1% | +0.4% / +0.3% |

<details><summary>Paired CPU, memory and hardware counters by project</summary>

All entries are percentage changes from the reference. CPU is user plus system time. Hardware counters include kernel work except for retired instructions, which count user mode only.

| Variant | Project | Mode | Wall | RSS | CPU | System | Minor faults | Instructions | Cycles | Front-end stalls | Instruction TLB walks | Data TLB walks |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Unchanged executable | t3code-server | default | +0.8% | +0.1% | +0.2% | -2.0% | -0.0% | -0.3% | +0.2% | +0.9% | -9.0% | -0.9% |
| Unchanged executable | t3code-server | fast | +0.4% | +0.3% | +1.0% | +2.0% | +0.9% | -0.1% | +0.9% | +0.9% | +30.3% | +0.1% |
| Unchanged executable | vscode | default | -0.4% | -0.0% | +0.7% | +4.4% | +0.3% | -0.1% | +0.7% | +0.4% | -0.0% | -2.0% |
| Unchanged executable | vscode | fast | -0.9% | +0.1% | +0.0% | +0.0% | -0.1% | -0.2% | +0.0% | -0.6% | -6.9% | -0.4% |
| Unchanged executable | mikro-orm | default | +1.1% | -0.5% | +0.4% | -2.4% | -1.6% | +0.2% | +0.7% | +0.5% | +19.3% | +1.3% |
| Unchanged executable | mikro-orm | fast | +1.1% | +0.2% | +2.4% | -4.8% | +0.3% | +0.0% | +2.5% | +1.0% | +7.9% | -1.0% |
| Unchanged executable | lobehub | default | +0.2% | +0.1% | -0.4% | +4.4% | +0.1% | +0.2% | -0.4% | +0.3% | +11.4% | -0.2% |
| Unchanged executable | lobehub | fast | -0.7% | +0.4% | -0.8% | -1.9% | +0.7% | +0.3% | -0.8% | -0.7% | -20.7% | -0.9% |
| Unchanged executable | a large private monorepo | default | +1.9% | -0.1% | +0.8% | +1.9% | -0.5% | +0.2% | +0.8% | +1.0% | -1.1% | -0.4% |
| Unchanged executable | a large private monorepo | fast | -0.4% | +0.3% | -0.2% | -0.6% | +1.0% | -0.1% | -0.2% | -0.7% | -5.2% | -1.1% |
| Unchanged executable | Five-project geometric mean | default | +0.7% | -0.1% | +0.3% | +1.2% | -0.3% | +0.0% | +0.4% | +0.6% | +3.7% | -0.5% |
| Unchanged executable | Five-project geometric mean | fast | -0.1% | +0.3% | +0.5% | -1.1% | +0.6% | -0.0% | +0.5% | -0.0% | -0.3% | -0.7% |
| Heap huge pages | t3code-server | default | -6.4% | +18.7% | -5.7% | -60.0% | -96.2% | -0.3% | -5.3% | -8.5% | -94.7% | -91.1% |
| Heap huge pages | t3code-server | fast | -7.6% | +34.3% | -6.6% | -48.0% | -83.9% | -0.8% | -6.0% | -6.4% | -87.4% | -87.8% |
| Heap huge pages | vscode | default | -7.1% | +15.6% | -5.7% | -48.3% | -95.9% | -0.1% | -5.2% | -5.6% | -94.3% | -91.8% |
| Heap huge pages | vscode | fast | -8.0% | +31.4% | -3.5% | -32.9% | -64.2% | +0.4% | -3.0% | -4.3% | -86.2% | -84.3% |
| Heap huge pages | mikro-orm | default | -7.6% | +16.0% | -6.3% | -63.8% | -95.3% | -0.2% | -5.7% | -7.4% | -96.4% | -94.9% |
| Heap huge pages | mikro-orm | fast | -9.3% | +29.9% | -4.3% | -59.2% | -94.2% | +0.7% | -3.5% | -6.0% | -90.6% | -91.1% |
| Heap huge pages | lobehub | default | -5.4% | +7.7% | -4.9% | -43.9% | -96.3% | +0.1% | -4.6% | -6.3% | -94.7% | -94.1% |
| Heap huge pages | lobehub | fast | -7.8% | +9.1% | -5.5% | -51.9% | -97.9% | -0.8% | -5.2% | -6.0% | -97.3% | -95.6% |
| Heap huge pages | a large private monorepo | default | -8.8% | +3.3% | -7.8% | -60.9% | -97.1% | +0.1% | -7.4% | -8.4% | -93.2% | -95.7% |
| Heap huge pages | a large private monorepo | fast | -4.2% | +5.6% | -5.7% | -50.3% | -83.6% | -0.1% | -5.5% | -5.7% | -94.4% | -95.7% |
| Heap huge pages | Five-project geometric mean | default | -7.1% | +12.1% | -6.1% | -56.0% | -96.2% | -0.1% | -5.7% | -7.3% | -94.8% | -93.8% |
| Heap huge pages | Five-project geometric mean | fast | -7.4% | +21.4% | -5.1% | -49.1% | -89.8% | -0.1% | -4.7% | -5.7% | -92.4% | -92.0% |
| System-wide huge pages | t3code-server | default | -6.9% | +18.3% | -5.1% | -65.3% | -96.3% | -0.1% | -4.6% | -8.0% | -92.7% | -91.1% |
| System-wide huge pages | t3code-server | fast | -8.2% | +37.8% | -5.5% | -46.0% | -95.7% | -0.7% | -5.0% | -5.2% | -93.3% | -89.7% |
| System-wide huge pages | vscode | default | -6.4% | +15.9% | -5.9% | -45.0% | -96.0% | -0.1% | -5.6% | -5.7% | -96.8% | -92.2% |
| System-wide huge pages | vscode | fast | -8.3% | +33.7% | -3.3% | -45.9% | -96.5% | +0.1% | -2.9% | -4.2% | -93.6% | -87.5% |
| System-wide huge pages | mikro-orm | default | -7.1% | +17.0% | -6.2% | -69.0% | -95.9% | -0.1% | -5.6% | -6.8% | -95.7% | -94.9% |
| System-wide huge pages | mikro-orm | fast | -9.3% | +29.6% | -5.0% | -54.8% | -94.3% | +1.7% | -4.2% | -5.5% | -86.2% | -91.0% |
| System-wide huge pages | lobehub | default | -5.4% | +7.3% | -4.7% | -44.5% | -96.1% | +0.1% | -4.4% | -5.7% | -91.6% | -93.9% |
| System-wide huge pages | lobehub | fast | -8.0% | +9.7% | -5.1% | -50.8% | -97.9% | +0.2% | -4.9% | -6.1% | -95.8% | -95.4% |
| System-wide huge pages | a large private monorepo | default | -8.4% | +3.3% | -7.9% | -59.3% | -98.1% | +0.0% | -7.7% | -8.1% | -91.4% | -95.6% |
| System-wide huge pages | a large private monorepo | fast | -10.3% | +5.5% | -5.6% | -59.1% | -98.6% | -0.6% | -5.3% | -5.9% | -95.5% | -96.2% |
| System-wide huge pages | Five-project geometric mean | default | -6.8% | +12.2% | -6.0% | -57.8% | -96.6% | -0.0% | -5.6% | -6.9% | -94.1% | -93.7% |
| System-wide huge pages | Five-project geometric mean | fast | -8.8% | +22.6% | -4.9% | -51.6% | -97.0% | +0.1% | -4.5% | -5.4% | -93.5% | -92.8% |
| Executable on anonymous huge pages | t3code-server | default | +4.9% | +0.3% | +2.4% | -5.2% | +2.9% | -0.1% | +2.2% | +0.4% | -64.1% | -5.3% |
| Executable on anonymous huge pages | t3code-server | fast | -1.4% | -0.1% | -2.6% | +6.0% | +3.1% | -1.1% | -2.8% | -1.8% | -60.8% | -8.9% |
| Executable on anonymous huge pages | vscode | default | -1.7% | +0.6% | -2.2% | +4.4% | +3.3% | -0.1% | -2.3% | -1.1% | -68.5% | -5.5% |
| Executable on anonymous huge pages | vscode | fast | +0.7% | +0.4% | +0.2% | +1.4% | +1.7% | -0.0% | +0.3% | -0.2% | -64.1% | -5.3% |
| Executable on anonymous huge pages | mikro-orm | default | +0.1% | +0.7% | +0.1% | +0.0% | +4.0% | -0.2% | +0.1% | +1.1% | -63.6% | -4.7% |
| Executable on anonymous huge pages | mikro-orm | fast | -0.6% | -0.0% | -1.2% | +4.8% | +2.6% | -0.4% | -1.9% | -1.0% | -59.0% | -8.6% |
| Executable on anonymous huge pages | lobehub | default | -0.8% | +0.3% | -0.1% | +0.6% | -0.2% | +0.1% | -0.3% | -1.0% | -50.5% | -3.2% |
| Executable on anonymous huge pages | lobehub | fast | -0.3% | +0.9% | -0.6% | -3.4% | +2.5% | -0.7% | -0.8% | -1.1% | -68.3% | -3.9% |
| Executable on anonymous huge pages | a large private monorepo | default | +0.1% | +0.0% | +0.4% | -0.9% | +0.4% | -0.0% | +0.5% | -0.4% | -54.1% | -2.9% |
| Executable on anonymous huge pages | a large private monorepo | fast | +0.0% | +0.0% | +0.3% | +0.6% | +0.2% | -0.3% | +0.2% | +0.3% | -67.7% | -3.2% |
| Executable on anonymous huge pages | Five-project geometric mean | default | +0.5% | +0.4% | +0.1% | -0.3% | +2.1% | -0.1% | +0.0% | -0.2% | -60.7% | -4.3% |
| Executable on anonymous huge pages | Five-project geometric mean | fast | -0.3% | +0.2% | -0.8% | +1.8% | +2.0% | -0.5% | -1.0% | -0.8% | -64.2% | -6.0% |
| Populate large thread chunks | t3code-server | default | +2.8% | +12.1% | +2.0% | -4.1% | +0.5% | +0.1% | +1.8% | +1.1% | +47.1% | +0.7% |
| Populate large thread chunks | t3code-server | fast | -0.0% | +19.2% | -1.1% | +7.0% | -0.8% | -0.7% | -1.3% | -0.1% | +221.0% | +9.1% |
| Populate large thread chunks | vscode | default | -1.8% | +12.4% | -1.8% | +10.5% | +0.6% | -0.1% | -1.8% | +0.2% | +82.8% | +4.6% |
| Populate large thread chunks | vscode | fast | +0.7% | +35.5% | +0.7% | +0.0% | -0.1% | +0.1% | +0.7% | +1.6% | +56.6% | +8.0% |
| Populate large thread chunks | mikro-orm | default | +2.2% | +14.0% | +2.6% | +10.6% | +1.3% | +0.1% | +2.6% | +1.5% | +62.4% | +3.2% |
| Populate large thread chunks | mikro-orm | fast | +0.5% | +22.2% | -0.2% | +2.0% | +0.3% | -0.3% | -0.9% | -0.1% | +90.6% | +2.5% |
| Populate large thread chunks | lobehub | default | -0.2% | +7.9% | -0.1% | +0.7% | -0.1% | -0.2% | -0.3% | -0.4% | +84.8% | +1.6% |
| Populate large thread chunks | lobehub | fast | -0.9% | +6.2% | -1.4% | -4.3% | +1.7% | -2.1% | -1.4% | +0.1% | +50.6% | +1.7% |
| Populate large thread chunks | a large private monorepo | default | +0.5% | +2.5% | -0.0% | +0.3% | -0.1% | -0.0% | +0.0% | +0.9% | +82.8% | +0.1% |
| Populate large thread chunks | a large private monorepo | fast | -2.7% | +4.0% | +0.0% | +1.5% | +0.6% | +0.0% | -0.0% | +1.5% | +83.0% | +1.8% |
| Populate large thread chunks | Five-project geometric mean | default | +0.7% | +9.7% | +0.5% | +3.4% | +0.4% | -0.0% | +0.4% | +0.7% | +71.3% | +2.0% |
| Populate large thread chunks | Five-project geometric mean | fast | -0.5% | +16.9% | -0.4% | +1.2% | +0.3% | -0.6% | -0.6% | +0.6% | +92.5% | +4.6% |
| Eager commit, no delayed purge | t3code-server | default | +2.2% | +0.1% | +1.6% | +0.0% | -0.1% | -0.1% | +1.5% | +1.1% | -8.6% | +1.1% |
| Eager commit, no delayed purge | t3code-server | fast | -0.5% | -0.9% | -0.5% | +2.4% | -1.1% | -0.6% | -0.7% | -0.6% | +30.0% | -3.3% |
| Eager commit, no delayed purge | vscode | default | +0.8% | +0.2% | -0.8% | +1.7% | +0.5% | +0.1% | -0.9% | -1.2% | -18.4% | -2.6% |
| Eager commit, no delayed purge | vscode | fast | -0.5% | +0.3% | +0.3% | -1.4% | -0.0% | -0.0% | +0.4% | +0.1% | +10.2% | +0.9% |
| Eager commit, no delayed purge | mikro-orm | default | +2.4% | +0.6% | +2.4% | +2.4% | +2.2% | -0.1% | +2.5% | +1.3% | -15.1% | -0.2% |
| Eager commit, no delayed purge | mikro-orm | fast | +0.7% | +1.0% | +1.2% | -2.0% | +0.7% | +1.0% | +1.1% | +1.1% | +14.7% | +0.8% |
| Eager commit, no delayed purge | lobehub | default | -0.5% | +0.8% | -0.4% | +0.6% | -3.9% | +0.2% | -0.5% | -0.3% | +1.8% | -0.5% |
| Eager commit, no delayed purge | lobehub | fast | +0.1% | +1.0% | +0.7% | -1.1% | +0.6% | +0.5% | +0.7% | -0.6% | -16.4% | -0.4% |
| Eager commit, no delayed purge | a large private monorepo | default | -1.0% | +0.3% | -0.3% | +0.9% | -5.2% | +0.0% | -0.3% | -0.7% | +2.1% | -0.1% |
| Eager commit, no delayed purge | a large private monorepo | fast | -3.3% | +0.1% | -0.7% | +2.2% | -1.7% | -0.5% | -0.8% | +0.1% | -8.5% | -1.3% |
| Eager commit, no delayed purge | Five-project geometric mean | default | +0.8% | +0.4% | +0.5% | +1.1% | -1.4% | +0.1% | +0.5% | +0.0% | -8.0% | -0.5% |
| Eager commit, no delayed purge | Five-project geometric mean | fast | -0.7% | +0.3% | +0.2% | -0.0% | -0.3% | +0.0% | +0.2% | +0.0% | +4.7% | -0.7% |

</details>
<!-- /release -->

<!-- shipped -->
## Shipped build on 16 cores

The reference here is the integration commit built with profile-guided optimization followed by BOLT. The same source and training profile produced the pre-BOLT and block-layout executables. The latter keeps the BOLT flags used for release and disables function ordering. Removing BOLT gives the inverse comparison to adding BOLT. In a direct paired comparison, enabling BOLT gave 1.019× default and 1.021× fast. Enabling just its function ordering gave 1.015× and 1.003×. Executable huge pages and heap huge pages are separate interventions on the shipped executable. Each compiler invocation was timed inside perf with GNU time. Exit status, stdout and stderr matched in all 180 runs.

Each cell shows default / fast. Speedup is reference wall time divided by variant wall time. Each project contributes equally to the geometric mean.

| Variant | t3code-server | vscode | mikro-orm | lobehub | A large private monorepo | Five-project mean |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain release | 0.872 / 0.875 | 0.842 / 0.874 | 0.887 / 0.918 | 0.883 / 0.868 | 0.886 / 0.917 | 0.874 / 0.890 |
| Profile-guided executable before BOLT | 0.985 / 0.975 | 0.978 / 0.972 | 0.989 / 0.987 | 0.978 / 0.985 | 0.977 / 0.977 | 0.981 / 0.979 |
| Executable on anonymous huge pages | 0.994 / 0.994 | 1.003 / 0.981 | 1.000 / 0.987 | 0.992 / 1.006 | 0.996 / 1.012 | 0.997 / 0.996 |
| Heap huge pages | 1.081 / 1.081 | 1.066 / 1.117 | 1.093 / 1.129 | 1.062 / 1.094 | 1.093 / 1.129 | 1.079 / 1.110 |
| BOLT with function ordering disabled | 0.982 / 0.994 | 0.983 / 0.981 | 0.989 / 1.000 | 0.987 / 0.996 | 0.985 / 1.012 | 0.985 / 0.997 |

Peak RSS changes, with positive values indicating more resident memory.

| Variant | t3code-server | vscode | mikro-orm | lobehub | A large private monorepo | Five-project mean |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain release | -0.3% / -0.6% | +0.3% / +0.3% | -0.9% / -1.3% | +0.2% / +0.5% | +0.1% / -0.5% | -0.1% / -0.3% |
| Profile-guided executable before BOLT | +0.1% / +0.3% | +0.4% / +0.2% | -0.7% / -1.7% | +0.0% / -0.2% | +0.1% / +0.2% | -0.0% / -0.2% |
| Executable on anonymous huge pages | +1.4% / +1.3% | +1.5% / +1.4% | +0.5% / +0.9% | +0.7% / +0.1% | +0.2% / -0.1% | +0.8% / +0.7% |
| Heap huge pages | +17.9% / +36.9% | +15.9% / +31.4% | +15.6% / +28.6% | +7.7% / +8.5% | +3.4% / +4.8% | +12.0% / +21.3% |
| BOLT with function ordering disabled | -0.2% / +0.4% | +0.4% / +0.3% | -1.2% / -1.1% | +0.1% / -0.0% | +0.1% / -0.6% | -0.2% / -0.2% |

<details><summary>Paired CPU, memory and hardware counters by project</summary>

All entries are percentage changes from the reference. CPU is user plus system time. Hardware counters include kernel work except for retired instructions, which count user mode only.

| Variant | Project | Mode | Wall | RSS | CPU | System | Minor faults | Instructions | Cycles | Front-end stalls | Instruction TLB walks | Data TLB walks |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain release | t3code-server | default | +14.7% | -0.3% | +16.1% | +8.3% | -0.5% | +15.1% | +16.2% | +51.1% | -27.3% | -0.5% |
| Plain release | t3code-server | fast | +14.3% | -0.6% | +13.5% | +4.7% | -0.9% | +15.1% | +13.8% | +42.2% | -54.8% | -2.8% |
| Plain release | vscode | default | +18.7% | +0.3% | +18.1% | +4.9% | +0.5% | +19.0% | +18.4% | +49.8% | -60.1% | -7.6% |
| Plain release | vscode | fast | +14.4% | +0.3% | +16.6% | +4.2% | +0.2% | +18.1% | +16.9% | +46.3% | -60.3% | -4.9% |
| Plain release | mikro-orm | default | +12.8% | -0.9% | +12.8% | -5.0% | -2.4% | +14.5% | +13.0% | +37.0% | -35.9% | -4.5% |
| Plain release | mikro-orm | fast | +9.0% | -1.3% | +10.5% | +7.5% | -1.9% | +11.0% | +10.5% | +33.4% | -40.9% | -6.4% |
| Plain release | lobehub | default | +13.3% | +0.2% | +14.9% | +2.9% | -1.2% | +16.2% | +14.7% | +45.1% | -46.5% | -3.8% |
| Plain release | lobehub | fast | +15.1% | +0.5% | +14.0% | +2.9% | +1.4% | +16.7% | +14.1% | +42.4% | -44.8% | -3.5% |
| Plain release | a large private monorepo | default | +12.8% | +0.1% | +13.6% | +3.9% | +0.4% | +14.3% | +13.7% | +42.5% | -44.7% | -1.6% |
| Plain release | a large private monorepo | fast | +9.0% | -0.5% | +10.8% | +0.6% | -0.9% | +12.5% | +10.9% | +41.1% | -51.7% | -2.9% |
| Plain release | Five-project geometric mean | default | +14.4% | -0.1% | +15.1% | +2.9% | -0.7% | +15.8% | +15.2% | +45.0% | -44.0% | -3.6% |
| Plain release | Five-project geometric mean | fast | +12.3% | -0.3% | +13.1% | +3.9% | -0.5% | +14.6% | +13.2% | +41.0% | -51.0% | -4.1% |
| Profile-guided executable before BOLT | t3code-server | default | +1.5% | +0.1% | +2.2% | -4.4% | +0.1% | -0.2% | +2.3% | +12.9% | -2.0% | +4.1% |
| Profile-guided executable before BOLT | t3code-server | fast | +2.5% | +0.3% | +2.4% | +0.0% | -0.2% | +0.5% | +2.4% | +11.8% | -17.0% | +1.8% |
| Profile-guided executable before BOLT | vscode | default | +2.3% | +0.4% | +2.5% | +5.3% | +1.1% | +0.3% | +2.5% | +10.5% | -15.9% | -1.6% |
| Profile-guided executable before BOLT | vscode | fast | +2.9% | +0.2% | +2.7% | -1.4% | +0.2% | +0.3% | +2.5% | +11.2% | -16.6% | +2.6% |
| Profile-guided executable before BOLT | mikro-orm | default | +1.2% | -0.7% | +1.7% | -2.5% | -1.1% | -0.1% | +1.7% | +11.1% | -8.7% | +1.5% |
| Profile-guided executable before BOLT | mikro-orm | fast | +1.3% | -1.7% | +1.3% | -7.1% | -2.1% | -0.6% | +1.3% | +10.6% | -5.4% | +4.0% |
| Profile-guided executable before BOLT | lobehub | default | +2.2% | +0.0% | +2.0% | +3.5% | -0.4% | +0.2% | +2.0% | +13.1% | -25.4% | +0.2% |
| Profile-guided executable before BOLT | lobehub | fast | +1.6% | -0.2% | +1.2% | +1.7% | -0.2% | -0.2% | +1.2% | +11.7% | -8.5% | +2.5% |
| Profile-guided executable before BOLT | a large private monorepo | default | +2.3% | +0.1% | +1.8% | +2.6% | +0.4% | +0.1% | +2.2% | +11.2% | -16.5% | +0.8% |
| Profile-guided executable before BOLT | a large private monorepo | fast | +2.4% | +0.2% | +2.4% | +1.3% | -0.4% | +0.8% | +2.3% | +11.9% | +2.9% | +3.8% |
| Profile-guided executable before BOLT | Five-project geometric mean | default | +1.9% | -0.0% | +2.0% | +0.8% | +0.0% | +0.1% | +2.1% | +11.7% | -14.1% | +1.0% |
| Profile-guided executable before BOLT | Five-project geometric mean | fast | +2.1% | -0.2% | +2.0% | -1.2% | -0.5% | +0.2% | +1.9% | +11.4% | -9.2% | +3.0% |
| Executable on anonymous huge pages | t3code-server | default | +0.6% | +1.4% | +0.3% | -2.1% | +6.0% | +0.1% | +0.6% | -2.5% | -87.8% | -9.6% |
| Executable on anonymous huge pages | t3code-server | fast | +0.6% | +1.3% | -0.3% | +6.8% | +6.8% | -0.7% | -0.7% | -3.6% | -87.6% | -13.6% |
| Executable on anonymous huge pages | vscode | default | -0.3% | +1.5% | -0.6% | +6.7% | +7.0% | -0.3% | -0.5% | -3.9% | -88.5% | -12.0% |
| Executable on anonymous huge pages | vscode | fast | +1.9% | +1.4% | -0.5% | +0.0% | +3.8% | -0.5% | -0.7% | -4.0% | -84.7% | -13.3% |
| Executable on anonymous huge pages | mikro-orm | default | +0.0% | +0.5% | -0.7% | +0.0% | +3.5% | +0.2% | -0.7% | -3.3% | -86.1% | -9.6% |
| Executable on anonymous huge pages | mikro-orm | fast | +1.3% | +0.9% | -1.0% | +7.5% | +6.7% | -1.2% | -0.7% | -3.5% | -87.6% | -13.5% |
| Executable on anonymous huge pages | lobehub | default | +0.8% | +0.7% | +0.1% | +1.5% | +2.5% | +0.2% | -0.0% | -3.4% | -87.6% | -7.9% |
| Executable on anonymous huge pages | lobehub | fast | -0.6% | +0.1% | -0.5% | +0.0% | +1.1% | -0.4% | -0.5% | -4.5% | -88.4% | -8.1% |
| Executable on anonymous huge pages | a large private monorepo | default | +0.4% | +0.2% | -0.1% | +3.5% | +1.5% | +0.2% | -0.1% | -2.7% | -88.2% | -4.0% |
| Executable on anonymous huge pages | a large private monorepo | fast | -1.2% | -0.1% | -0.7% | +3.8% | +0.3% | -0.6% | -0.7% | -4.1% | -89.0% | -6.0% |
| Executable on anonymous huge pages | Five-project geometric mean | default | +0.3% | +0.8% | -0.2% | +1.9% | +4.1% | +0.1% | -0.1% | -3.1% | -87.7% | -8.6% |
| Executable on anonymous huge pages | Five-project geometric mean | fast | +0.4% | +0.7% | -0.6% | +3.6% | +3.7% | -0.7% | -0.7% | -3.9% | -87.5% | -11.0% |
| Heap huge pages | t3code-server | default | -7.5% | +17.9% | -5.7% | -63.0% | -96.2% | +0.0% | -5.0% | -9.3% | -88.5% | -91.0% |
| Heap huge pages | t3code-server | fast | -7.5% | +36.9% | -4.4% | -45.5% | -83.7% | -0.4% | -3.7% | -5.6% | -91.0% | -88.5% |
| Heap huge pages | vscode | default | -6.2% | +15.9% | -5.1% | -49.1% | -95.9% | +0.2% | -4.7% | -6.7% | -91.1% | -92.0% |
| Heap huge pages | vscode | fast | -10.5% | +31.4% | -4.2% | -30.7% | -64.1% | +0.1% | -3.7% | -5.0% | -85.4% | -85.0% |
| Heap huge pages | mikro-orm | default | -8.5% | +15.6% | -6.7% | -65.0% | -95.5% | +0.5% | -6.0% | -9.3% | -92.4% | -94.8% |
| Heap huge pages | mikro-orm | fast | -11.4% | +28.6% | -5.3% | -59.0% | -94.2% | +0.6% | -4.7% | -6.9% | -89.8% | -90.3% |
| Heap huge pages | lobehub | default | -5.8% | +7.7% | -5.4% | -43.3% | -96.8% | -0.0% | -5.2% | -8.1% | -90.5% | -94.1% |
| Heap huge pages | lobehub | fast | -8.6% | +8.5% | -6.0% | -50.0% | -98.0% | -1.1% | -5.6% | -7.5% | -90.5% | -95.1% |
| Heap huge pages | a large private monorepo | default | -8.5% | +3.4% | -8.4% | -57.7% | -96.7% | +0.1% | -7.8% | -9.7% | -85.7% | -95.3% |
| Heap huge pages | a large private monorepo | fast | -11.4% | +4.8% | -7.5% | -51.3% | -83.9% | -0.9% | -7.2% | -7.4% | -88.7% | -95.3% |
| Heap huge pages | Five-project geometric mean | default | -7.3% | +12.0% | -6.3% | -56.4% | -96.2% | +0.1% | -5.7% | -8.6% | -89.9% | -93.6% |
| Heap huge pages | Five-project geometric mean | fast | -9.9% | +21.3% | -5.5% | -48.1% | -89.9% | -0.3% | -5.0% | -6.5% | -89.2% | -91.8% |
| BOLT with function ordering disabled | t3code-server | default | +1.8% | -0.2% | +1.4% | -4.2% | -0.0% | -0.1% | +1.4% | +8.6% | +303.2% | +22.4% |
| BOLT with function ordering disabled | t3code-server | fast | +0.6% | +0.4% | +1.5% | +6.8% | +0.1% | +0.6% | +1.4% | +7.2% | +296.4% | +30.1% |
| BOLT with function ordering disabled | vscode | default | +1.7% | +0.4% | +1.1% | -4.9% | +0.8% | +0.0% | +1.1% | +8.8% | +231.7% | +20.6% |
| BOLT with function ordering disabled | vscode | fast | +1.9% | +0.3% | +1.4% | -1.4% | +0.1% | +0.0% | +1.4% | +8.7% | +326.0% | +29.3% |
| BOLT with function ordering disabled | mikro-orm | default | +1.2% | -1.2% | +1.0% | -5.0% | -1.7% | +0.3% | +0.8% | +7.1% | +265.0% | +15.4% |
| BOLT with function ordering disabled | mikro-orm | fast | +0.0% | -1.1% | +0.5% | +2.4% | -1.2% | -0.2% | +0.5% | +6.2% | +259.9% | +26.4% |
| BOLT with function ordering disabled | lobehub | default | +1.3% | +0.1% | +1.3% | +1.4% | +1.0% | +0.1% | +1.0% | +7.9% | +231.1% | +13.2% |
| BOLT with function ordering disabled | lobehub | fast | +0.4% | -0.0% | +0.5% | +2.2% | +0.1% | +0.6% | +0.5% | +6.6% | +246.2% | +14.9% |
| BOLT with function ordering disabled | a large private monorepo | default | +1.5% | +0.1% | +0.6% | +0.6% | +0.7% | +0.2% | +0.6% | +7.1% | +232.2% | +7.7% |
| BOLT with function ordering disabled | a large private monorepo | fast | -1.2% | -0.6% | +0.0% | +2.2% | -0.9% | -0.5% | +0.0% | +6.3% | +212.3% | +9.3% |
| BOLT with function ordering disabled | Five-project geometric mean | default | +1.5% | -0.2% | +1.0% | -2.4% | +0.1% | +0.1% | +1.0% | +7.9% | +251.6% | +15.8% |
| BOLT with function ordering disabled | Five-project geometric mean | fast | +0.3% | -0.2% | +0.8% | +2.4% | -0.4% | +0.1% | +0.8% | +7.0% | +266.0% | +21.7% |

</details>
<!-- /shipped -->

<!-- alternatives -->
## Allocator and linker alternatives on 16 cores

These three-round comparisons use GNU time around the compiler and both output streams. The baseline is the unmodified plain release. The worker-chunk variant doubles the initial size from 1 to 2 MiB and the cap from 64 to 128 MiB. The lazy-population probe asks mimalloc to commit on demand, then supplies physical pages on writable commits of at most 16 MiB. The packed variant starts allocator searches at the same arena and bitmap position across workers with heap huge pages enabled. It changes where workers look for space. The allocator still creates new arenas on demand.

Each cell shows default / fast. Speedup is reference wall time divided by variant wall time. Each project contributes equally to the geometric mean.

| Variant | t3code-server | vscode | mikro-orm | lobehub | A large private monorepo | Five-project mean |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 2 MiB-aligned executable with file advice | 0.995 / 1.000 | 1.000 / 0.992 | 1.000 / 1.000 | 1.002 / 0.998 | 1.001 / 0.995 | 0.999 / 0.997 |
| All huge pages disabled | 0.926 / 0.919 | 0.939 / 0.901 | 0.930 / 0.904 | 0.954 / 0.935 | 0.938 / 0.911 | 0.937 / 0.914 |
| Larger worker chunks | 0.992 / 1.000 | 1.000 / 0.992 | 1.000 / 1.000 | 0.997 / 1.002 | 0.989 / 1.005 | 0.996 / 1.000 |
| Populate newly committed allocator slices | 0.959 / 0.905 | 0.957 / 0.831 | 0.970 / 0.842 | 0.989 / 0.978 | 0.982 / 0.969 | 0.971 / 0.903 |
| Pack workers together on heap huge pages | 1.062 / 1.071 | 1.053 / 1.083 | 1.077 / 1.104 | 1.055 / 1.081 | 1.084 / 1.104 | 1.066 / 1.088 |
| Binary with heap huge pages enabled | 1.059 / 1.071 | 1.056 / 1.083 | 1.074 / 1.090 | 1.062 / 1.081 | 1.094 / 1.108 | 1.069 / 1.086 |

Peak RSS changes, with positive values indicating more resident memory.

| Variant | t3code-server | vscode | mikro-orm | lobehub | A large private monorepo | Five-project mean |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 2 MiB-aligned executable with file advice | +0.1% / -0.9% | -0.4% / +0.3% | +0.5% / +0.8% | +0.1% / +0.4% | -0.0% / +0.0% | +0.1% / +0.1% |
| All huge pages disabled | -0.8% / -1.0% | -0.7% / -0.3% | -0.5% / +0.2% | -0.3% / +0.4% | +0.0% / -0.1% | -0.5% / -0.2% |
| Larger worker chunks | +0.1% / +0.5% | +0.1% / +0.2% | +0.2% / +0.4% | +0.0% / -0.6% | +0.1% / +0.2% | +0.1% / +0.1% |
| Populate newly committed allocator slices | +30.3% / +61.9% | +25.6% / +56.8% | +25.7% / +52.5% | +11.3% / +12.8% | +4.7% / +7.6% | +19.1% / +36.3% |
| Pack workers together on heap huge pages | +18.3% / +35.1% | +14.9% / +31.6% | +15.6% / +30.2% | +7.9% / +9.2% | +3.4% / +5.5% | +11.9% / +21.7% |
| Binary with heap huge pages enabled | +18.6% / +34.9% | +15.1% / +31.6% | +16.8% / +30.5% | +7.7% / +9.0% | +3.5% / +5.2% | +12.2% / +21.6% |

<details><summary>Paired CPU, memory and hardware counters by project</summary>

All entries are percentage changes from the reference. CPU is user plus system time. Hardware counters include kernel work except for retired instructions, which count user mode only.

| Variant | Project | Mode | Wall | RSS | CPU | System | Minor faults | Instructions | Cycles | Front-end stalls | Instruction TLB walks | Data TLB walks |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2 MiB-aligned executable with file advice | t3code-server | default | +0.5% | +0.1% | +0.3% | -2.0% | +0.2% | -0.2% | +0.4% | +1.2% | +166.2% | +6.3% |
| 2 MiB-aligned executable with file advice | t3code-server | fast | +0.0% | -0.9% | -0.9% | -2.4% | -0.9% | -1.0% | -1.0% | -0.2% | +91.9% | +7.5% |
| 2 MiB-aligned executable with file advice | vscode | default | +0.0% | -0.4% | +0.3% | -7.9% | -1.3% | +0.2% | +0.2% | +1.8% | +100.4% | +7.7% |
| 2 MiB-aligned executable with file advice | vscode | fast | +0.8% | +0.3% | +0.1% | -10.4% | +0.3% | +0.1% | +0.1% | +2.1% | +119.5% | +8.1% |
| 2 MiB-aligned executable with file advice | mikro-orm | default | +0.0% | +0.5% | +0.6% | +11.4% | +1.4% | -0.2% | +0.3% | +0.4% | +53.0% | +3.8% |
| 2 MiB-aligned executable with file advice | mikro-orm | fast | +0.0% | +0.8% | +1.1% | +2.5% | +1.1% | +0.2% | +0.9% | +2.0% | +133.2% | +8.3% |
| 2 MiB-aligned executable with file advice | lobehub | default | -0.2% | +0.1% | -0.3% | -2.9% | -0.3% | -0.0% | -0.2% | +1.1% | +105.9% | +4.8% |
| 2 MiB-aligned executable with file advice | lobehub | fast | +0.2% | +0.4% | -0.9% | +0.6% | +1.3% | -1.0% | -0.8% | +1.4% | +89.6% | +3.4% |
| 2 MiB-aligned executable with file advice | a large private monorepo | default | -0.1% | -0.0% | -0.0% | -0.6% | +0.3% | +0.0% | -0.1% | +1.7% | +92.2% | +2.4% |
| 2 MiB-aligned executable with file advice | a large private monorepo | fast | +0.5% | +0.0% | +0.1% | -1.8% | -0.3% | +0.1% | +0.3% | +1.6% | +95.9% | +3.1% |
| 2 MiB-aligned executable with file advice | Five-project geometric mean | default | +0.1% | +0.1% | +0.2% | -0.6% | +0.1% | -0.1% | +0.1% | +1.2% | +100.4% | +5.0% |
| 2 MiB-aligned executable with file advice | Five-project geometric mean | fast | +0.3% | +0.1% | -0.1% | -2.4% | +0.3% | -0.3% | -0.1% | +1.4% | +105.3% | +6.0% |
| All huge pages disabled | t3code-server | default | +8.0% | -0.8% | +6.3% | +73.5% | +171.8% | +0.0% | +5.8% | +6.4% | +155.1% | +216.2% |
| All huge pages disabled | t3code-server | fast | +8.8% | -1.0% | +4.8% | +92.9% | +175.0% | -1.6% | +4.3% | +7.6% | +61.3% | +186.0% |
| All huge pages disabled | vscode | default | +6.5% | -0.7% | +6.0% | +92.1% | +235.2% | +0.1% | +5.4% | +7.8% | +60.8% | +95.1% |
| All huge pages disabled | vscode | fast | +11.0% | -0.3% | +4.9% | +57.9% | +121.3% | +0.2% | +4.6% | +7.0% | +75.2% | +106.7% |
| All huge pages disabled | mikro-orm | default | +7.5% | -0.5% | +6.2% | +100.0% | +159.7% | -0.2% | +5.6% | +8.2% | +38.1% | +73.9% |
| All huge pages disabled | mikro-orm | fast | +10.6% | +0.2% | +5.9% | +87.5% | +166.2% | +0.1% | +5.1% | +7.4% | +58.3% | +99.1% |
| All huge pages disabled | lobehub | default | +4.8% | -0.3% | +3.9% | +61.4% | +159.3% | -0.3% | +3.4% | +6.5% | +36.4% | +67.5% |
| All huge pages disabled | lobehub | fast | +6.9% | +0.4% | +2.9% | +90.9% | +166.0% | -1.2% | +2.6% | +8.8% | +59.1% | +63.4% |
| All huge pages disabled | a large private monorepo | default | +6.7% | +0.0% | +5.8% | +82.6% | +155.5% | -0.2% | +5.0% | +7.6% | +42.7% | +40.5% |
| All huge pages disabled | a large private monorepo | fast | +9.8% | -0.1% | +5.4% | +90.5% | +136.4% | -0.1% | +5.0% | +9.6% | +58.4% | +53.1% |
| All huge pages disabled | Five-project geometric mean | default | +6.7% | -0.5% | +5.6% | +81.4% | +174.8% | -0.1% | +5.0% | +7.3% | +61.6% | +90.7% |
| All huge pages disabled | Five-project geometric mean | fast | +9.4% | -0.2% | +4.8% | +83.4% | +152.1% | -0.5% | +4.3% | +8.1% | +62.3% | +96.7% |
| Larger worker chunks | t3code-server | default | +0.8% | +0.1% | -0.3% | -3.9% | -2.5% | +0.2% | -0.1% | +1.9% | +103.6% | -1.2% |
| Larger worker chunks | t3code-server | fast | +0.0% | +0.5% | -0.2% | +2.4% | -2.9% | +0.0% | -0.3% | +1.4% | +44.2% | -1.9% |
| Larger worker chunks | vscode | default | +0.0% | +0.1% | +0.3% | -1.6% | -2.3% | +0.1% | +0.4% | +3.4% | +93.0% | +9.1% |
| Larger worker chunks | vscode | fast | +0.8% | +0.2% | +0.4% | -4.1% | -1.1% | -0.2% | +0.3% | +3.9% | +101.2% | +5.7% |
| Larger worker chunks | mikro-orm | default | +0.0% | +0.2% | +0.3% | +5.6% | -1.2% | -0.3% | +0.4% | +0.8% | +57.1% | +3.9% |
| Larger worker chunks | mikro-orm | fast | +0.0% | +0.4% | +0.3% | -2.5% | -2.2% | +0.3% | +0.4% | +1.7% | +92.5% | +5.7% |
| Larger worker chunks | lobehub | default | +0.3% | +0.0% | -0.1% | +0.7% | -1.6% | -0.3% | +0.0% | +2.3% | +72.1% | +1.7% |
| Larger worker chunks | lobehub | fast | -0.2% | -0.6% | -0.2% | +2.3% | -1.9% | -0.1% | -0.2% | +2.8% | +78.4% | +3.2% |
| Larger worker chunks | a large private monorepo | default | +1.1% | +0.1% | +1.0% | +0.9% | -0.1% | -0.1% | +1.0% | +3.4% | +52.3% | +0.6% |
| Larger worker chunks | a large private monorepo | fast | -0.5% | +0.2% | -0.2% | +1.2% | -0.1% | -0.0% | -0.1% | +2.4% | +79.8% | +2.1% |
| Larger worker chunks | Five-project geometric mean | default | +0.4% | +0.1% | +0.2% | +0.3% | -1.5% | -0.1% | +0.3% | +2.4% | +74.5% | +2.8% |
| Larger worker chunks | Five-project geometric mean | fast | +0.0% | +0.1% | +0.0% | -0.2% | -1.6% | +0.0% | +0.0% | +2.4% | +78.1% | +2.9% |
| Populate newly committed allocator slices | t3code-server | default | +4.2% | +30.3% | +1.9% | +26.5% | +84.1% | +0.1% | +1.4% | +2.1% | +151.1% | +8.2% |
| Populate newly committed allocator slices | t3code-server | fast | +10.6% | +61.9% | +1.4% | +57.1% | +169.1% | -1.7% | +0.6% | +0.3% | +79.0% | +7.6% |
| Populate newly committed allocator slices | vscode | default | +4.5% | +25.6% | +2.5% | +28.8% | +87.2% | +0.0% | +2.1% | +4.6% | +138.9% | +13.2% |
| Populate newly committed allocator slices | vscode | fast | +20.3% | +56.8% | +3.1% | +34.2% | +108.9% | -0.1% | +2.3% | +5.0% | +139.4% | +18.3% |
| Populate newly committed allocator slices | mikro-orm | default | +3.1% | +25.7% | +1.1% | +27.8% | +66.7% | +0.1% | +0.8% | +0.4% | +63.2% | +6.7% |
| Populate newly committed allocator slices | mikro-orm | fast | +18.8% | +52.5% | +3.2% | +50.0% | +139.1% | +0.1% | +2.0% | +2.1% | +117.0% | +11.7% |
| Populate newly committed allocator slices | lobehub | default | +1.1% | +11.3% | +0.5% | +7.9% | +29.2% | -0.1% | +0.4% | +4.0% | +103.5% | +5.8% |
| Populate newly committed allocator slices | lobehub | fast | +2.2% | +12.8% | +0.3% | +5.6% | +33.6% | -0.8% | +0.0% | +3.6% | +72.3% | +6.2% |
| Populate newly committed allocator slices | a large private monorepo | default | +1.8% | +4.7% | +1.5% | +4.3% | +12.2% | -0.2% | +1.3% | +4.8% | +89.2% | +3.6% |
| Populate newly committed allocator slices | a large private monorepo | fast | +3.2% | +7.6% | +0.6% | +0.0% | +16.8% | +0.0% | +0.4% | +3.8% | +105.3% | +5.3% |
| Populate newly committed allocator slices | Five-project geometric mean | default | +2.9% | +19.1% | +1.5% | +18.6% | +52.8% | -0.0% | +1.2% | +3.2% | +106.7% | +7.4% |
| Populate newly committed allocator slices | Five-project geometric mean | fast | +10.8% | +36.3% | +1.7% | +27.3% | +83.8% | -0.5% | +1.1% | +2.9% | +101.1% | +9.7% |
| Pack workers together on heap huge pages | t3code-server | default | -5.8% | +18.3% | -5.6% | -61.2% | -96.2% | -0.0% | -5.0% | -6.9% | -68.0% | -90.5% |
| Pack workers together on heap huge pages | t3code-server | fast | -6.6% | +35.1% | -3.6% | -44.4% | -83.9% | +0.3% | -3.1% | -3.3% | -74.9% | -87.7% |
| Pack workers together on heap huge pages | vscode | default | -5.0% | +14.9% | -3.9% | -51.6% | -95.9% | -0.1% | -3.4% | -2.0% | -79.9% | -91.3% |
| Pack workers together on heap huge pages | vscode | fast | -7.6% | +31.6% | -2.8% | -33.8% | -64.0% | -0.4% | -2.4% | -0.2% | -61.8% | -83.3% |
| Pack workers together on heap huge pages | mikro-orm | default | -7.2% | +15.6% | -5.5% | -61.1% | -95.3% | +0.1% | -4.9% | -6.2% | -89.6% | -94.5% |
| Pack workers together on heap huge pages | mikro-orm | fast | -9.4% | +30.2% | -3.7% | -55.0% | -94.2% | +0.3% | -3.1% | -4.3% | -76.3% | -89.7% |
| Pack workers together on heap huge pages | lobehub | default | -5.2% | +7.9% | -4.4% | -44.3% | -96.4% | -0.3% | -4.5% | -3.8% | -76.4% | -93.3% |
| Pack workers together on heap huge pages | lobehub | fast | -7.5% | +9.2% | -4.5% | -51.7% | -98.0% | -0.4% | -4.2% | -3.1% | -80.9% | -95.2% |
| Pack workers together on heap huge pages | a large private monorepo | default | -7.7% | +3.4% | -7.5% | -57.1% | -96.5% | -0.1% | -7.0% | -5.2% | -72.4% | -94.9% |
| Pack workers together on heap huge pages | a large private monorepo | fast | -9.4% | +5.5% | -6.2% | -50.5% | -83.8% | -0.3% | -5.9% | -2.8% | -75.4% | -95.2% |
| Pack workers together on heap huge pages | Five-project geometric mean | default | -6.2% | +11.9% | -5.4% | -55.5% | -96.1% | -0.1% | -5.0% | -4.8% | -78.7% | -93.1% |
| Pack workers together on heap huge pages | Five-project geometric mean | fast | -8.1% | +21.7% | -4.2% | -47.6% | -89.8% | -0.1% | -3.8% | -2.8% | -74.5% | -91.3% |
| Binary with heap huge pages enabled | t3code-server | default | -5.5% | +18.6% | -5.2% | -57.8% | -96.2% | +0.2% | -4.6% | -7.8% | -71.1% | -90.1% |
| Binary with heap huge pages enabled | t3code-server | fast | -6.6% | +34.9% | -4.3% | -42.9% | -83.9% | -0.7% | -3.9% | -5.3% | -82.0% | -88.1% |
| Binary with heap huge pages enabled | vscode | default | -5.3% | +15.1% | -4.2% | -46.0% | -96.0% | -0.1% | -3.9% | -3.5% | -81.7% | -91.5% |
| Binary with heap huge pages enabled | vscode | fast | -7.6% | +31.6% | -3.5% | -35.1% | -64.0% | +0.3% | -3.0% | -2.4% | -72.0% | -84.6% |
| Binary with heap huge pages enabled | mikro-orm | default | -6.9% | +16.8% | -5.6% | -60.0% | -95.3% | -0.6% | -4.9% | -6.2% | -87.5% | -95.0% |
| Binary with heap huge pages enabled | mikro-orm | fast | -8.2% | +30.5% | -3.3% | -60.0% | -94.2% | +0.5% | -2.7% | -3.9% | -76.6% | -90.3% |
| Binary with heap huge pages enabled | lobehub | default | -5.8% | +7.7% | -5.0% | -42.9% | -97.0% | -0.0% | -4.6% | -4.8% | -81.6% | -94.0% |
| Binary with heap huge pages enabled | lobehub | fast | -7.5% | +9.0% | -5.1% | -49.4% | -97.9% | -2.2% | -4.9% | -3.4% | -83.2% | -94.9% |
| Binary with heap huge pages enabled | a large private monorepo | default | -8.6% | +3.5% | -8.2% | -63.5% | -98.6% | +0.0% | -7.8% | -6.8% | -79.6% | -95.9% |
| Binary with heap huge pages enabled | a large private monorepo | fast | -9.8% | +5.2% | -6.9% | -52.3% | -83.7% | -0.4% | -6.3% | -4.4% | -83.2% | -95.7% |
| Binary with heap huge pages enabled | Five-project geometric mean | default | -6.4% | +12.2% | -5.7% | -54.7% | -96.9% | -0.1% | -5.2% | -5.8% | -81.0% | -93.6% |
| Binary with heap huge pages enabled | Five-project geometric mean | fast | -8.0% | +21.6% | -4.6% | -48.6% | -89.7% | -0.5% | -4.2% | -3.9% | -79.8% | -91.7% |

</details>
<!-- /alternatives -->

<!-- cap -->
## Four-core check

Each arm ran with taskset -c 0-3 and used its normal checker policy within that CPU limit. All ten medians favored the candidate. The smallest individual difference was 1.020× on lobehub in fast mode. The peak-memory cost remained above the 5% flag on the five-project mean in each mode. All 60 runs matched on exit status and both output streams within each project and mode.

Each cell shows default / fast. Speedup is reference wall time divided by variant wall time. Each project contributes equally to the geometric mean.

| Variant | t3code-server | vscode | mikro-orm | lobehub | A large private monorepo | Five-project mean |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Binary with heap huge pages enabled | 1.074 / 1.056 | 1.051 / 1.047 | 1.073 / 1.056 | 1.060 / 1.020 | 1.101 / 1.083 | 1.072 / 1.052 |

Peak RSS changes, with positive values indicating more resident memory.

| Variant | t3code-server | vscode | mikro-orm | lobehub | A large private monorepo | Five-project mean |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Binary with heap huge pages enabled | +10.4% / +16.9% | +7.3% / +10.8% | +11.9% / +17.1% | +4.8% / +6.0% | +2.1% / +3.2% | +7.2% / +10.7% |

<details><summary>Paired CPU, memory and hardware counters by project</summary>

All entries are percentage changes from the reference. CPU is user plus system time. Hardware counters include kernel work except for retired instructions, which count user mode only.

| Variant | Project | Mode | Wall | RSS | CPU | System | Minor faults | Instructions | Cycles | Front-end stalls | Instruction TLB walks | Data TLB walks |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Binary with heap huge pages enabled | t3code-server | default | -6.9% | +10.4% | -5.3% | -68.3% | -98.1% | +0.3% | -5.1% | -7.0% | -82.4% | -92.3% |
| Binary with heap huge pages enabled | t3code-server | fast | -5.3% | +16.9% | -4.1% | -53.6% | -81.1% | -0.3% | -3.8% | -2.9% | -84.8% | -92.9% |
| Binary with heap huge pages enabled | vscode | default | -4.9% | +7.3% | -4.2% | -54.0% | -97.8% | +0.1% | -3.9% | -3.0% | -81.9% | -92.5% |
| Binary with heap huge pages enabled | vscode | fast | -4.5% | +10.8% | -3.8% | -32.0% | -60.2% | +0.1% | -3.4% | -1.8% | -81.5% | -90.5% |
| Binary with heap huge pages enabled | mikro-orm | default | -6.8% | +11.9% | -5.8% | -74.3% | -97.4% | -0.1% | -5.5% | -6.7% | -88.1% | -95.3% |
| Binary with heap huge pages enabled | mikro-orm | fast | -5.3% | +17.1% | -5.0% | -66.7% | -96.2% | +0.0% | -4.5% | -4.5% | -89.3% | -95.2% |
| Binary with heap huge pages enabled | lobehub | default | -5.6% | +4.8% | -4.8% | -50.4% | -98.1% | -0.0% | -4.5% | -4.9% | -84.7% | -94.5% |
| Binary with heap huge pages enabled | lobehub | fast | -2.0% | +6.0% | -4.7% | -43.9% | -97.6% | +0.2% | -4.5% | -3.8% | -86.9% | -95.1% |
| Binary with heap huge pages enabled | a large private monorepo | default | -9.2% | +2.1% | -8.1% | -65.5% | -98.9% | -0.0% | -7.6% | -6.9% | -81.8% | -96.3% |
| Binary with heap huge pages enabled | a large private monorepo | fast | -7.7% | +3.2% | -7.0% | -44.4% | -77.0% | +0.0% | -6.7% | -2.9% | -86.9% | -96.4% |
| Binary with heap huge pages enabled | Five-project geometric mean | default | -6.7% | +7.2% | -5.7% | -63.6% | -98.1% | +0.0% | -5.3% | -5.7% | -84.0% | -94.4% |
| Binary with heap huge pages enabled | Five-project geometric mean | fast | -5.0% | +10.7% | -4.9% | -49.5% | -89.1% | +0.0% | -4.6% | -3.2% | -86.1% | -94.3% |

</details>
<!-- /cap -->
