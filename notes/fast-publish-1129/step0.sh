#!/usr/bin/env bash
# Step 0 driver on box tsrs-fast-publish/a: build the integration tip and the census binary on it, then
# per-file times (--fast ST and 16) and the dupwork census (--fast 1 and 16) on the five projects.
set -uo pipefail
source /etc/environment 2>/dev/null || true
export PATH=$HOME/.cargo/bin:$PATH
TIP=6fdd5f14b3bd5bd0ce0e0b2ec0bb3b5a1c0a5c87
CENSUS_BRANCH=hill-climb/fast-publish-census-1129
O=~/step0; mkdir -p $O
echo "== wait base_build $(date -u +%T)"
while [ ! -e ~/scorer-state/base_build.done ] && [ ! -e ~/scorer-state/base_build.failed ]; do sleep 10; done
TIP=$(git -C ~/tsrs-src fetch -q origin hill-climb/int-1129 2>/dev/null; git -C ~/tsrs-src fetch -q origin "$CENSUS_BRANCH" && git -C ~/tsrs-src rev-parse FETCH_HEAD^1)
echo "tip $TIP"
BIN=$(bash ~/scorer/box/build.sh "$TIP" release | tail -1) || { echo "TIP BUILD FAILED"; exit 1; }
echo "== tip built $BIN $(date -u +%T)"
CS=$(git -C ~/tsrs-src rev-parse FETCH_HEAD)
[ -d ~/srcs/dw ] || git -C ~/tsrs-src worktree add -q --detach ~/srcs/dw "$CS"
git -C ~/srcs/dw checkout -q --detach "$CS"
(cd ~/srcs/dw && CARGO_TARGET_DIR=~/target-release cargo build --locked --release -p tsrs_cli -p tsrs_checker --features tsrs_checker/dupwork > ~/build-dw.log 2>&1) && cp ~/target-release/release/tsrs ~/tsrs-dw || { echo "DW BUILD FAILED"; grep -E "^error" -A8 ~/build-dw.log | head -60; exit 1; }
echo "== census built $(date -u +%T)"
W=~/bench-work/solutions
PRIV=$(node -e 'console.log(JSON.parse(require("fs").readFileSync(process.argv[1])).cwd)' ~/scorer-state/private-project.json)
declare -A CWD=( [t3code-server]=$W/t3code-server [vscode]=$W/vscode [mikro-orm]=$W/mikro-orm [lobehub]=$W/lobehub [private]=$PRIV )
declare -A CFG=( [t3code-server]=apps/server [vscode]=src [mikro-orm]=tests [lobehub]=tsconfig.type-check.json [private]=${PRIV_CONFIG:?set PRIV_CONFIG to the private project config} )
for proj in t3code-server mikro-orm vscode lobehub private; do
  cd "${CWD[$proj]}"
  base=(-p "${CFG[$proj]}" --noEmit --incremental false --pretty false --fast)
  for n in 1 16; do
    if [ $n = 1 ]; then extra=(--singleThreaded); else extra=(--checkers 16); fi
    /usr/bin/time -f "%e %U %S %M" -o $O/$proj-ft-$n.time env TSRS_FILE_TIMES=$O/$proj-ft-$n.tsv "$BIN" "${base[@]}" "${extra[@]}" > $O/$proj-ft-$n.out 2>&1
    echo "$proj ft $n $(cat $O/$proj-ft-$n.time)"
    TSRS_FREE_LEAVES=0 TSRS_DUPWORK=$O/$proj-dw-$n.tsv ~/tsrs-dw "${base[@]}" --extendedDiagnostics --checkers $n > $O/$proj-dw-$n.out 2>&1
    echo "$proj dw $n exit=$?"
  done
done
echo "STEP0 DONE $(date -u +%T)"
