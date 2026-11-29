// Summarize macro.sh output: per (project, mode, checkers) medians and checker-only CPU / instructions.
// Usage: node macro-analyze.mjs macro.tsv [--rep N]
import fs from 'node:fs';
const [file, ...rest] = process.argv.slice(2);
const repOnly = rest[0] === '--rep' ? rest[1] : null;
const rows = fs.readFileSync(file, 'utf8').trim().split('\n').slice(1).map((l) => l.split('\t'))
  .filter((r) => r.length >= 11 && r[10] !== '' && !Number.isNaN(Number(r[4])))
  .filter((r) => !repOnly || r[3] === repOnly);
const med = (xs) => { const s = [...xs].sort((a, b) => a - b); return s.length ? s[Math.floor((s.length - 1) / 2)] : NaN; };
const g = new Map();
for (const r of rows) {
  const k = `${r[0]}|${r[1]}|${r[2]}`;
  if (!g.has(k)) g.set(k, []);
  g.get(k).push({ wall: +r[4], cpu: +r[5] / 1000, ins: +r[6] / 1e9, rss: +r[9] / 1024 });
}
const get = (p, m, n, f) => med((g.get(`${p}|${m}|${n}`) || []).map((x) => x[f]));
const projects = [...new Set(rows.map((r) => r[0]))];
console.log('| project | mode | checkers | wall s | CPU s | instr G | checker CPU s | checker instr G | dup share of checker instr (1 - I1/In) | CPU/instr inflation vs 1 | peak RSS MiB | n |');
console.log('| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |');
for (const p of projects) for (const m of ['default', 'fast']) {
  const c0 = get(p, m, 'nocheck', 'cpu'), i0 = get(p, m, 'nocheck', 'ins');
  const c1 = get(p, m, '1', 'cpu') - c0, i1 = get(p, m, '1', 'ins') - i0;
  for (const n of ['1', '2', '4', '8', '16']) {
    const k = `${p}|${m}|${n}`;
    if (!g.has(k)) continue;
    const cc = get(p, m, n, 'cpu') - c0, ic = get(p, m, n, 'ins') - i0;
    const infl = (cc / ic) / (c1 / i1);
    console.log(`| ${p} | ${m} | ${n} | ${get(p, m, n, 'wall').toFixed(2)} | ${get(p, m, n, 'cpu').toFixed(2)} | ${get(p, m, n, 'ins').toFixed(1)} | ${cc.toFixed(2)} | ${ic.toFixed(1)} | ${(100 * (1 - i1 / ic)).toFixed(0)}% | ${infl.toFixed(2)} | ${get(p, m, n, 'rss').toFixed(0)} | ${g.get(k).length} |`);
  }
}
