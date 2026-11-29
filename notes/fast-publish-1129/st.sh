#!/usr/bin/env bash
# On the box: single-threaded --fast instructions, base vs candidate (and candidate with sharing off).
set -uo pipefail
A=$HOME/builds/6fdd5f14062a4f52cc5d6aac48ddb8bc9111c9b8-release/tsrs
B=$1; shift
W=~/bench-work/solutions
PRIV=$(node -e 'console.log(JSON.parse(require("fs").readFileSync(process.argv[1])).cwd)' ~/scorer-state/private-project.json)
declare -A CWD=( [t3code-server]=$W/t3code-server [vscode]=$W/vscode [mikro-orm]=$W/mikro-orm [lobehub]=$W/lobehub [private]=$PRIV )
declare -A CFG=( [t3code-server]=apps/server [vscode]=src [mikro-orm]=tests [lobehub]=tsconfig.type-check.json [private]=${PRIV_CONFIG:?set PRIV_CONFIG to the private project config} )
ins() { # bin env... -> instructions
  local bin=$1; shift
  env "$@" perf stat -x, -e instructions:u -o /tmp/st.perf "$bin" -p "${CFG[$proj]}" --noEmit --incremental false --pretty false --fast --singleThreaded > /dev/null 2>&1
  grep instructions /tmp/st.perf | cut -d, -f1
}
for proj in "$@"; do
  cd "${CWD[$proj]}"
  a=$(ins $A X=1); b=$(ins $B TSRS_SHARE_RELATIONS=keyonly); c=$(ins $B TSRS_SHARE_RELATIONS_DEPTH=1000 TSRS_SHARE_RELATIONS=keyonly)
  node -e 'const [p,a,b,c]=process.argv.slice(1);console.log(p,"base",(a/1e9).toFixed(2),"G  cand",(b/1e9).toFixed(2),"G",((b/a-1)*100).toFixed(2)+"%  cand-sharing-off",(c/1e9).toFixed(2),"G",((c/a-1)*100).toFixed(2)+"%")' $proj $a $b $c
done
