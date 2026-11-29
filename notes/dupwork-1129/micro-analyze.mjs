// Summarize dupwork census reports. Usage: node micro-analyze.mjs <dir with <proj>-<mode>-<n>.tsv>
import fs from 'node:fs';
import path from 'node:path';
const dir = process.argv[2];
const files = fs.readdirSync(dir).filter((f) => f.endsWith('.tsv')).sort();
const out = [];
for (const f of files) {
  const m = f.match(/^(.*)-(default|fast)-(\d+)\.tsv$/);
  if (!m) continue;
  const [, proj, mode, n] = m;
  const lines = fs.readFileSync(path.join(dir, f), 'utf8').trim().split('\n');
  const checkers = lines.filter((l) => l.startsWith('# checker\t')).map((l) => {
    const o = {};
    for (const kv of l.split('\t').slice(2)) { const [k, v] = kv.split('='); o[k] = Number(v); }
    return o;
  });
  const header = lines.find((l) => l.startsWith('kind\t')).split('\t');
  const rows = lines.filter((l) => !l.startsWith('#') && !l.startsWith('kind\t')).map((l) => {
    const c = l.split('\t'); const o = {}; header.forEach((h, i) => { o[h] = i < 3 ? c[i] : Number(c[i]); }); return o;
  });
  const total = checkers.reduce((a, c) => a + c.spanned_ns, 0);
  const saved = checkers.reduce((a, c) => a + c.saved_keep_first_ns, 0);
  // Declaration files only: keys whose own declaration is lib or node_modules, involving nothing from the project.
  const savedDecl = rows.filter((r) => (r.decl_origin === 'lib' || r.decl_origin === 'node_modules') && r.involved_origin !== 'project')
    .reduce((a, r) => a + r.saved_ns_keep_first, 0);
  const savedNoInst = rows.filter((r) => !r.kind.includes('instantiated symbol')).reduce((a, r) => a + r.saved_ns_keep_first, 0);
  const byOrigin = { lib: 0, node_modules: 0, project: 0, none: 0 };
  for (const r of rows) byOrigin[r.decl_origin] += r.saved_ns_keep_first;
  const byKind = {};
  for (const r of rows) byKind[r.kind] = (byKind[r.kind] || 0) + r.saved_ns_keep_first;
  // Critical path: the slowest checker before and after removing its non-first copies.
  const maxBefore = Math.max(...checkers.map((c) => c.spanned_ns));
  const maxAfter = Math.max(...checkers.map((c) => c.spanned_ns - c.saved_keep_first_ns));
  const maxAfterDecl = null;
  const libWarm = checkers.map((c) => (c.lib_ns + c.node_modules_ns) / c.spanned_ns);
  out.push({ proj, mode, n: +n, total_s: total / 1e9, saved_s: saved / 1e9, saved_share: saved / total,
    saved_decl_share: savedDecl / total, saved_no_inst_share: savedNoInst / total,
    by_origin_share: Object.fromEntries(Object.entries(byOrigin).map(([k, v]) => [k, +(v / total).toFixed(3)])),
    by_kind_share: Object.fromEntries(Object.entries(byKind).filter(([, v]) => v / total > 0.005).map(([k, v]) => [k, +(v / total).toFixed(3)])),
    crit_before_s: maxBefore / 1e9, crit_after_s: maxAfter / 1e9, crit_cut: 1 - maxAfter / maxBefore,
    declfile_work_share_mean: libWarm.reduce((a, b) => a + b, 0) / libWarm.length, maxAfterDecl });
}
console.log(JSON.stringify(out, null, 1));
