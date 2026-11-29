#!/bin/bash
# Mark census: fast engine through the certified path with every mark ignored (so it prints the fast output),
# stderr carries the per-class counts. Runs after stage0b/0c so timings are not disturbed.
while pgrep -f "[s]tage0[bc].sh" > /dev/null; do sleep 15; done
ALL=instantiation_limit,instantiation_count_shadow,too_complex,relation_overflow,flow_depth_limit,resolution_cycle,base_constraint_cut,base_type_cycle,variance_recursion,non_monotone_type_id,deeply_nested_cut,interface_across_files
CAT=~/bench-tools/bench/projects.json
mkdir -p ~/census
for name in $(node -e 'for (const p of require(process.argv[1]).projects) console.log(p.name)' $CAT); do
  cwd=$(node -e 'const p=require(process.argv[1]).projects.find(p=>p.name===process.argv[2]); const W=process.env.HOME+"/src/tsrs/bench/.work"; console.log(p.suite_dir? W+"/suite/"+p.suite_dir : W+"/solutions/"+p.name)' $CAT $name)
  proj=$(node -e 'console.log(require(process.argv[1]).projects.find(p=>p.name===process.argv[2]).project)' $CAT $name)
  [ -d "$cwd" ] || { echo "SKIP $name"; continue; }
  (cd $cwd && TSRS_PURITY_IGNORE=$ALL TSRS_CERTIFY_REPORT=1 ~/bin/tsrs-cp -p $proj --noEmit --incremental false --pretty false > ~/census/$name.out 2> ~/census/$name.err; echo "$name exit=$? $(sha256sum < ~/census/$name.out | cut -c1-16) $(grep certify: ~/census/$name.err)")
done
echo CENSUS DONE
