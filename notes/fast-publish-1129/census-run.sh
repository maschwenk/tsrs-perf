#!/usr/bin/env bash
# On the box: TSRS_PUBLISH=census|on stats for one binary over projects, --fast 16.
set -uo pipefail
BIN=$1; MODE=${2:-census}; shift 2
W=~/bench-work/solutions
PRIV=$(node -e 'console.log(JSON.parse(require("fs").readFileSync(process.argv[1])).cwd)' ~/scorer-state/private-project.json)
declare -A CWD=( [t3code-server]=$W/t3code-server [vscode]=$W/vscode [mikro-orm]=$W/mikro-orm [lobehub]=$W/lobehub [private]=$PRIV )
declare -A CFG=( [t3code-server]=apps/server [vscode]=src [mikro-orm]=tests [lobehub]=tsconfig.type-check.json [private]=${PRIV_CONFIG:?set PRIV_CONFIG to the private project config} )
mkdir -p ~/pc
for proj in "${@:-t3code-server}"; do
  cd "${CWD[$proj]}"
  /usr/bin/time -f "%e %U %M" -o ~/pc/$proj-$MODE.time env TSRS_PUBLISH=$MODE TSRS_PUBLISH_STATS=1 "$BIN" -p "${CFG[$proj]}" --noEmit --incremental false --pretty false --fast --checkers 16 > ~/pc/$proj-$MODE.out 2> ~/pc/$proj-$MODE.err
  echo "== $proj $MODE exit=$? wall/user/rss=$(cat ~/pc/$proj-$MODE.time | tail -1) lines=$(wc -l < ~/pc/$proj-$MODE.out)"
  grep '^publish' ~/pc/$proj-$MODE.err
  grep -v '^publish' ~/pc/$proj-$MODE.err | head -5
done
