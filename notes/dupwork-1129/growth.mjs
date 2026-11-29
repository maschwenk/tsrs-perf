// Where the extra checker time goes, 1 -> N: per kind self time, plus time outside spans.
// Usage: node growth.mjs <dir> <proj> <mode> <N>
import fs from 'node:fs';
const [dir, proj, mode, n] = process.argv.slice(2);
const load = (k) => {
  const lines = fs.readFileSync(`${dir}/${proj}-${mode}-${k}.tsv`, 'utf8').trim().split('\n');
  const head = lines[0];
  const other = Number(head.match(/other_self_ns_total=(\d+)/)[1]);
  const kinds = { 'outside any span (expression/statement checking)': other };
  for (const l of lines) {
    if (l.startsWith('#') || l.startsWith('kind\t')) continue;
    const c = l.split('\t');
    kinds[c[0]] = (kinds[c[0]] || 0) + Number(c[6]);
  }
  return kinds;
};
const a = load(1), b = load(n);
const tot = (o) => Object.values(o).reduce((x, y) => x + y, 0);
console.log(`${proj} ${mode}: total 1 = ${(tot(a) / 1e9).toFixed(2)} s, ${n} = ${(tot(b) / 1e9).toFixed(2)} s`);
for (const k of Object.keys(b).sort((x, y) => (b[y] - (a[y] || 0)) - (b[x] - (a[x] || 0)))) {
  console.log(`  ${((b[k] - (a[k] || 0)) / 1e9).toFixed(2)} s growth  (${((a[k] || 0) / 1e9).toFixed(2)} -> ${(b[k] / 1e9).toFixed(2)})  ${k}`);
}
