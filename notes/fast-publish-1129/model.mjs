// Step-0 model: node model.mjs <census dir> <step0 dir>
// Per project (--fast, 16 checkers, integration tip 6fdd5f14):
//   check CPU = user CPU at 16 minus front end; packing = check CPU / (16 * check wall).
//   A design that removes share s of checker CPU (census keep-first shares for the kinds it reaches) and pays
//   copy cost k per removed second gives check wall' = max(crit', CPU16*(1 - s*(1-k)) / (16*packing)),
//   crit' = slowest checker after its cut (census), scaled from census time to real time.
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';
const [cen, s0] = process.argv.slice(2);
const census = JSON.parse(execFileSync('node', ['/tmp/fp/micro-analyze.mjs', cen], { encoding: 'utf8' }));
const fe = { 't3code-server': 0.09, 'mikro-orm': 0.03, vscode: 0.19, lobehub: 0.46, private: 0.59 }; // load+parse s (m_vwvcp0h3s)
const time = (p, n) => fs.readFileSync(`${s0}/${p}-ft-${n}.time`, 'utf8').trim().split('\n').pop().split(' ').map(Number);
const designs = {
  // what each design can reach, as census kinds
  'a-decl (exported declaration types: typeOfSymbol declared)': (k) => k.startsWith('typeOfSymbol (declared'),
  'a+inst (plus instantiated symbols and members of closed instantiations)': (k) => k.startsWith('typeOfSymbol') || k.startsWith('resolveStructuredTypeMembers') || k.startsWith('declaredTypeOfSymbol') || k.startsWith('baseTypes') || k.startsWith('signatureFromDeclaration'),
  'all keyed (plus relation results)': () => true,
  'canonical ids (all keyed + mapper-bearing relations)': () => true,
};
const K = Number(process.env.COPY ?? 0.05);
var out = {};
for (const p of Object.keys(fe)) {
  const c = census.find((x) => x.proj === p && x.n === 16);
  const [wall, user] = time(p, 16);
  const [wall1, user1] = time(p, 1);
  const chkCpu = user - fe[p], chkWall = wall - fe[p];
  const packing = chkCpu / (16 * chkWall);
  const scale = chkWall / c.crit_before_s; // census time -> real time
  const row = { wall16: wall, user16: user, st_cpu: user1, packing: +packing.toFixed(2), dup_ins_share: +(1 - (user1 - fe[p]) / chkCpu).toFixed(2) };
  for (const [name, reach] of Object.entries(designs)) {
    let s = Object.entries(c.by_kind_share).filter(([k]) => reach(k)).reduce((a, [, v]) => a + v, 0);
    if (name.startsWith("canonical")) s += unkeyedRel(p);
    const critAfter = c.crit_before_s - (c.crit_before_s - c.crit_after_s) * (c.saved_share ? s / c.saved_share : 0);
    const thr = (chkCpu * (1 - s * (1 - K))) / (16 * packing);
    const w = fe[p] + Math.max(critAfter * scale, thr);
    row[name] = { share: +s.toFixed(3), wall: +w.toFixed(2), x: +(wall / w).toFixed(2) };
  }
  // perfect: CPU falls to the 1-checker total (all growth removed), bounded by the slowest file's own ST time (not modelled: 0)
  const wPerfect = fe[p] + Math.max((user1 - fe[p]) / (16 * packing), 0);
  row.perfect_all_growth = { wall: +wPerfect.toFixed(2), x: +(wall / wPerfect).toFixed(2) };
  out[p] = row;
}
const gm = (f) => Math.exp(Object.values(out).reduce((a, r) => a + Math.log(f(r)), 0) / 5);
console.log(JSON.stringify(out, null, 1));
for (const name of [...Object.keys(designs), 'perfect_all_growth']) console.log(`geomean ${name}: ${gm((r) => r[name].x).toFixed(3)}`);
function unkeyedRel(p) {
  const rd = (n) => { const l = fs.readFileSync(`${cen}/${p}-fast-${n}.tsv`, 'utf8').split('\n'); const r = l.find((x) => x.startsWith('structuredTypeRelatedTo (no fingerprint)')); const t = Number(l[0].match(/check_file_ns_total=(\d+)/)[1]); return [Number(r.split('\t')[6]), t]; };
  const [r1] = rd(1), [r16, t16] = rd(16);
  return Math.max(0, r16 - r1) / t16;
}
