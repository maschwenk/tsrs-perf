# Huge pages and code layout on Linux arm64

Allowing mimalloc to request huge pages makes checking faster on a Graviton4, at a cost in peak memory. The compiler already requests huge pages for its larger thread-arena chunks. The added advice applies to the allocator heap, where a worker touching a partially occupied 2 MiB page brings the whole page into memory.

In three paired plain-release runs on the five projects, advice on the heap reduced elapsed time by 7.1% in default mode and 7.4% in fast mode. Peak RSS rose 12.1% and 21.4%. The largest individual cost was 34.3% on t3code-server in fast mode. Minor faults fell 96% and 90%, system CPU time fell 56% and 49%, and userspace instructions changed by less than 0.2% on average. These measurements explain why an allocator change can save time on a flat CPU profile. They also put the improvement far below the campaign's twofold target.

Moving executable mappings onto anonymous huge pages reduced instruction TLB walks by roughly 60% and moved average wall time by less than 1%. Prefaulting every large worker chunk increased peak memory by about 10% in default mode and 17% in fast mode, again with less than 1% change in average wall time. Both results were within the resolution of this three-round screen.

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

The earlier x86 measurements that motivated the original policy are in [the allocator memory note](mem-no-thp.md). The reason to repeat them was the different processor, page-fault profile and worker count.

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
