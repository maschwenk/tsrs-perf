#!/usr/bin/env bash
# Macro sweep: total CPU, instructions, wall, peak RSS per (project, mode, checkers).
# Usage: bash macro.sh <tsrs binary> <out.tsv> <reps>
set -uo pipefail
bin=$1; out=$2; reps=${3:-3}
W=~/bench-work/solutions
declare -A P=( [t3code-server]="apps/server" [vscode]="src" [mikro-orm]="tests" [lobehub]="tsconfig.type-check.json" )
echo -e "project\tmode\tcheckers\trep\twall_s\ttask_clock_ms\tinstructions\tuser_s\tsys_s\tmaxrss_kib\texit" > "$out"
for rep in $(seq 1 "$reps"); do
for proj in t3code-server vscode mikro-orm lobehub; do
  for mode in default fast; do
    for n in nocheck 1 2 4 8 16; do
      args=(-p "${P[$proj]}" --noEmit --incremental false --pretty false)
      [ "$mode" = fast ] && args+=(--fast)
      if [ "$n" = nocheck ]; then args+=(--noCheck --checkers 1); else args+=(--checkers "$n"); fi
      cd "$W/$proj"
      /usr/bin/time -f "%e %U %S %M %x" -o /tmp/time.txt perf stat -x, -e task-clock,instructions -o /tmp/perf.txt "$bin" "${args[@]}" > /dev/null 2>&1
      read -r wall user sys rss code < <(tail -1 /tmp/time.txt)
      tc=$(grep task-clock /tmp/perf.txt | cut -d, -f1)
      ins=$(grep instructions /tmp/perf.txt | cut -d, -f1)
      echo -e "$proj\t$mode\t$n\t$rep\t$wall\t$tc\t$ins\t$user\t$sys\t$rss\t$code" | tee -a "$out"
    done
  done
done
done
echo MACRO DONE
