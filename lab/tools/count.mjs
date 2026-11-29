// Per-file `unsafe` sites by the scorer's lexer (scorer/components/rustlex.mjs), with the line of each site.
// node tools/count.mjs <file.rs ...>
import fs from "node:fs";
import { lex, lineOf } from "/Users/maxschwenk/.agents/hill-climbs/tsrs/scorer/components/rustlex.mjs";
let total = 0;
for (const f of process.argv.slice(2)) {
    const text = fs.readFileSync(f, "utf8");
    const sites = lex(text).filter((t) => t.k === "ident" && t.v === "unsafe");
    total += sites.length;
    console.log(`${String(sites.length).padStart(4)}  ${f}  lines ${sites.map((t) => lineOf(text, t.s)).join(",")}`);
}
console.log(`${String(total).padStart(4)}  total`);
