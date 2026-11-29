// Ceilings from macro (base binary, rep 2) and the dupwork census shares.
// Usage: node ceiling.mjs macro.tsv <census dir>
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';
const [macroFile, dir] = process.argv.slice(2);
const census = JSON.parse(execFileSync('node', [new URL('./micro-analyze.mjs', import.meta.url).pathname, dir], { encoding: 'utf8' }));
const rows = fs.readFileSync(macroFile, 'utf8').trim().split('\n').slice(1).map((l) => l.split('\t'))
  .filter((r) => r[3] === '2' && r.length >= 11 && r[10] !== '');
const m = (p, mode, n) => { const r = rows.find((x) => x[0] === p && x[1] === mode && x[2] === String(n)); return r && { wall: +r[4], cpu: +r[5] / 1000 }; };
console.log('| project | mode | N | wall s | CPU s | dup share of check time (all keys / decl files only) | (a) CPU removed s: all / decl | (b) slowest checker s before -> after (all) | ceiling all: wall x, CPU x | ceiling decl files: wall x, CPU x | upper (all growth 1->N removed): wall x, CPU x |');
console.log('| --- | --- | ---: | ---: | ---: | --- | --- | --- | --- | --- | --- |');
for (const c of census) {
  if (c.n === 1) continue;
  const base = m(c.proj, c.mode, c.n), fe = m(c.proj, c.mode, 'nocheck');
  if (!base || !fe) continue;
  const chkCpu = base.cpu - fe.cpu, chkWall = base.wall - fe.wall;
  const cutAll = chkCpu * c.saved_share, cutDecl = chkCpu * c.saved_decl_share;
  const critRatio = c.crit_after_s / c.crit_before_s;
  // Declaration-file-only critical path: scale the slowest checker's cut by the decl share of all savings.
  const critRatioDecl = 1 - (1 - critRatio) * (c.saved_share ? c.saved_decl_share / c.saved_share : 0);
  const wallAll = fe.wall + chkWall * critRatio, wallDecl = fe.wall + chkWall * critRatioDecl;
  const one = m(c.proj, c.mode, 1); const c1 = one.cpu - fe.cpu;
  const wallUp = fe.wall + chkWall * Math.min(c1 / chkCpu, critRatio); const cpuUp = fe.cpu + c1;
  const f = (x) => x.toFixed(2);
  console.log(`| ${c.proj} | ${c.mode} | ${c.n} | ${f(base.wall)} | ${f(base.cpu)} | ${(100 * c.saved_share).toFixed(0)}% / ${(100 * c.saved_decl_share).toFixed(0)}% | ${f(cutAll)} / ${f(cutDecl)} | ${f(c.crit_before_s)} -> ${f(c.crit_after_s)} | ${f(base.wall / wallAll)}x, ${f(base.cpu / (base.cpu - cutAll))}x | ${f(base.wall / wallDecl)}x, ${f(base.cpu / (base.cpu - cutDecl))}x | ${f(base.wall / wallUp)}x, ${f(base.cpu / cpuUp)}x |`);
}
