#!/bin/bash
# Adversarial soundness check over testdata/regressions: for each fixture, Go history at 1 and 4 checkers (today's
# default) against the fast engine at several counts and seeded assignments, each fast run reporting its marks.
# A fast run whose output differs from Go's default with no mark is a soundness hole.
# Usage: adversarial.sh <tsrs> <repo> <outdir>
tsrs=$1; repo=$2; out=$3
mkdir -p $out
ALL=instantiation_limit,instantiation_count_shadow,too_complex,relation_overflow,flow_depth_limit,resolution_cycle,base_constraint_cut,base_type_cycle,variance_recursion,non_monotone_type_id,deeply_nested_cut,interface_across_files
for dir in $repo/testdata/regressions/*/; do
  name=$(basename $dir)
  cd $dir
  F="-p . --pretty false --noEmit"
  go=$(TSRS_CERTIFY=0 $tsrs $F 2>/dev/null; echo "exit=$?")
  go1=$(TSRS_CERTIFY=0 $tsrs $F --singleThreaded 2>/dev/null; echo "exit=$?")
  cert=$($tsrs $F 2>/dev/null; echo "exit=$?")
  certmarks=$(TSRS_CERTIFY_REPORT=1 $tsrs $F 2>&1 >/dev/null | grep certify: | head -1)
  line="$name go1=$([ "$go" == "$go1" ] && echo same || echo DIFF) cert=$([ "$cert" == "$go" ] && echo ok || echo WRONG) [$certmarks]"
  for v in "--checkers 1" "--checkers 2" "--checkers 4" "--checkers 8" "--checkerAssignment random:1" "--checkerAssignment random:2" "--checkerAssignment random:3" "--checkerAssignment random:4" "--checkers 2 --checkerAssignment random:5" "--checkers 3 --checkerAssignment random:6"; do
    f=$(TSRS_PURITY_IGNORE=$ALL $tsrs $F --fast $v 2>/dev/null; echo "exit=$?")
    m=$(TSRS_CERTIFY_REPORT=1 $tsrs $F --fast $v 2>&1 >/dev/null | grep certify: | sed 's/certify: not eligible //')
    if [ "$f" != "$go" ]; then
      if [ "$m" == "()" ]; then line="$line | HOLE[$v]"; else line="$line | diff-marked[$v]$m"; fi
    fi
  done
  echo "$line"
done
echo ADVERSARIAL DONE
