#!/usr/bin/env bash
# On the box: paired alternating runs, base tip vs candidate (TSRS_PUBLISH env for B), --fast, per project.
#   bash ab.sh <candidate bin> <pairs> <B env, e.g. TSRS_PUBLISH=on> proj...
set -uo pipefail
A=$HOME/builds/6fdd5f14062a4f52cc5d6aac48ddb8bc9111c9b8-release/tsrs
B=$1; PAIRS=$2; BENV=$3; shift 3
W=~/bench-work/solutions
PRIV=$(node -e 'console.log(JSON.parse(require("fs").readFileSync(process.argv[1])).cwd)' ~/scorer-state/private-project.json)
declare -A CWD=( [t3code-server]=$W/t3code-server [vscode]=$W/vscode [mikro-orm]=$W/mikro-orm [lobehub]=$W/lobehub [private]=$PRIV )
declare -A CFG=( [t3code-server]=apps/server [vscode]=src [mikro-orm]=tests [lobehub]=tsconfig.type-check.json [private]=${PRIV_CONFIG:?set PRIV_CONFIG to the private project config} )
O=~/ab; mkdir -p $O
run() { # arm bin env proj i
  local arm=$1 bin=$2 envs=$3 proj=$4 i=$5
  cd "${CWD[$proj]}"
  env $envs perf stat -x, -e instructions:u -o $O/perf.txt /usr/bin/time -f "%e %U %M" -o $O/time.txt "$bin" -p "${CFG[$proj]}" --noEmit --incremental false --pretty false --fast > $O/$proj-$arm.out 2>/dev/null
  local code=$?
  echo -e "$proj\t$arm\t$i\t$(tail -1 $O/time.txt | tr ' ' '\t')\t$(grep instructions $O/perf.txt | cut -d, -f1)\t$code\t$(md5sum < $O/$proj-$arm.out | cut -c1-12)" >> $O/results.tsv
}
for proj in "$@"; do
  for i in $(seq 1 $PAIRS); do
    if [ $((i % 2)) = 1 ]; then run A $A "X=1" $proj $i; run B $B "$BENV" $proj $i; else run B $B "$BENV" $proj $i; run A $A "X=1" $proj $i; fi
  done
  node -e '
const rows=require("fs").readFileSync(process.argv[1],"utf8").trim().split("\n").map(l=>l.split("\t")).filter(r=>r[0]===process.argv[2]);
const med=a=>{a=[...a].sort((x,y)=>x-y);return a[a.length>>1]};
const by=arm=>rows.filter(r=>r[1]===arm);
const A=by("A"),B=by("B");
const ratios=A.map((a,i)=>B[i]?(+a[3])/(+B[i][3]):null).filter(Boolean);
console.log(process.argv[2],"A wall",med(A.map(r=>+r[3])),"B wall",med(B.map(r=>+r[3])),"speedup(med pair A/B)",med(ratios).toFixed(3),"A rss",med(A.map(r=>+r[5])),"B rss",med(B.map(r=>+r[5])),"A ins",(med(A.map(r=>+r[6]))/1e9).toFixed(1),"B ins",(med(B.map(r=>+r[6]))/1e9).toFixed(1),"A md5s",[...new Set(A.map(r=>r[8]))].join(","),"B md5s",[...new Set(B.map(r=>r[8]))].join(","));
' $O/results.tsv $proj
done
echo AB DONE
