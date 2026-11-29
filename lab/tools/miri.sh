#!/bin/bash
# Miri (Tree Borrows) on the small kernels of each arm, several seeds; plus negative controls (fixtures that violate a
# contract on purpose) to learn what Miri can see. Run on a box: bash tools/miri.sh > miri.log 2>&1
cd "$(dirname "$0")/.."
# Logs live outside the synced tree (the sync deletes unknown files in it).
export LAB_SMALL=1 LAB_THREADS=2
# Miri hides the host environment: forward the size switches; /proc reads (peak RSS) fail softly.
MF="-Zmiri-tree-borrows -Zmiri-strict-provenance -Zmiri-env-forward=LAB_SMALL -Zmiri-env-forward=LAB_THREADS -Zmiri-isolation-error=warn-nobacktrace -Zmiri-ignore-leaks"
# Leaks are ignored: the thread arenas are immortal by design (leaked, as in the tree today); Miri reports them.
for arm in arma armc armd; do
  for k in K1 K2 K3 K4; do
    for seed in 1 2 3; do
      if MIRIFLAGS="$MF -Zmiri-seed=$seed" cargo +nightly miri run -q -p $arm -- $k > /tmp/miri-$arm-$k-$seed.out 2>&1; then
        echo "MIRI PASS $arm $k seed=$seed $(grep checksum /tmp/miri-$arm-$k-$seed.out)"
      else
        echo "MIRI FAIL $arm $k seed=$seed"; tail -30 /tmp/miri-$arm-$k-$seed.out
      fi
    done
  done
done
for ex in armc:c2_use_after_free armc:c6_static_ref_outlives_owner armc:c4_scratch_escape; do
  arm=${ex%%:*}; e=${ex#*:}
  if MIRIFLAGS="$MF" cargo +nightly miri run -q -p $arm --example $e > /tmp/miri-$e.out 2>&1; then
    echo "NEGATIVE CONTROL NOT DETECTED $arm $e: $(tail -1 /tmp/miri-$e.out)"
  else
    echo "NEGATIVE CONTROL DETECTED $arm $e"; grep -m3 -E 'error|Undefined' /tmp/miri-$e.out
  fi
done
echo MIRI DONE
