// Summarize capture cells.jsonl: equality per cell vs default, and paired default vs --fast wall/RSS.
// Usage: node summarize.mjs cells.jsonl [tsgo-cells.jsonl]
import fs from "node:fs";
const rows = (f) => fs.readFileSync(f, "utf8").trim().split("\n").filter(Boolean).map((l) => JSON.parse(l));
const cells = rows(process.argv[2]);
const tsgo = process.argv[3] && fs.existsSync(process.argv[3]) ? Object.fromEntries(rows(process.argv[3]).map((r) => [r.project, r])) : {};
const med = (a) => { const s = [...a].sort((x, y) => x - y); return s.length ? (s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2) : NaN; };
console.log("| project | exit | lines | default c1/c4/c16/c32 | --fast x3 | --fast c1/c4/c16/c32 | tsgo default | default wall s | --fast wall s | ratio | default RSS MB | fast RSS MB |");
console.log("|---|---|---|---|---|---|---|---|---|---|---|---|");
for (const r of cells) {
    const d = r.cells.default;
    const eq = (k) => (r.cells[k] ? (r.cells[k].sha === d.sha && r.cells[k].exit === d.exit ? "=" : "**X**") : "-");
    const t = tsgo[r.project]?.cells?.default;
    const tg = t ? (t.sha === d.sha && t.exit === d.exit ? "=" : "**X**") : "n/a";
    const dw = med(r.pairs.map((p) => p.default[0])), fw = med(r.pairs.map((p) => p.fast[0]));
    const ratio = med(r.pairs.map((p) => p.default[0] / p.fast[0]));
    const dr = med(r.pairs.map((p) => p.default[2])) / 1024, fr = med(r.pairs.map((p) => p.fast[2])) / 1024;
    const fastVar = new Set(r.pairs.map((p) => p.fast_sha)).size > 1 ? " (pairs vary)" : "";
    console.log(`| ${r.project} | ${d.exit} | ${d.lines} | ${["c1", "c4", "c16", "c32"].map(eq).join(" ")} | ${["fast#0", "fast#1", "fast#2"].map(eq).join(" ")}${fastVar} | ${["fastc1", "fastc4", "fastc16", "fastc32"].map(eq).join(" ")} | ${tg} | ${dw.toFixed(2)} | ${fw.toFixed(2)} | ${ratio.toFixed(2)}x | ${dr.toFixed(0)} | ${fr.toFixed(0)} |`);
}
