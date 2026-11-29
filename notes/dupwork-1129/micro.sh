#!/usr/bin/env bash
# Micro census: TSRS_DUPWORK report per (project, mode, checkers).
set -uo pipefail
W=~/bench-work/solutions
declare -A P=( [t3code-server]="apps/server" [vscode]="src" [mikro-orm]="tests" [lobehub]="tsconfig.type-check.json" )
mkdir -p ~/dw
for proj in ${PROJECTS:-t3code-server vscode mikro-orm lobehub}; do
  for mode in default fast; do
    for n in ${COUNTS:-1 4 16}; do
      args=(-p "${P[$proj]}" --noEmit --incremental false --pretty false --extendedDiagnostics --checkers "$n")
      [ "$mode" = fast ] && args+=(--fast)
      cd "$W/$proj"
      TSRS_FREE_LEAVES=0 TSRS_DUPWORK=~/dw/$proj-$mode-$n.tsv perf stat -x, -e task-clock,instructions -o ~/dw/$proj-$mode-$n.perf ~/tsrs-dw "${args[@]}" > ~/dw/$proj-$mode-$n.out 2>&1
      echo "$proj $mode $n exit=$? $(head -1 ~/dw/$proj-$mode-$n.tsv 2>/dev/null)"
    done
  done
done
echo MICRO DONE
