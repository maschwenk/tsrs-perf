// Measuring codemod for the safety-scratch lane (notes/safety-scratch-region.md): brands tsrs_checker's arena types
// with the checker's allocation lifetime 'c. It is a measuring tool, not a finished conversion: run it on a scratch
// checkout, then `cargo check -p tsrs_checker` and count the errors left.
// Measuring codemod: brands tsrs_checker's own arena types with the checker's allocation lifetime 'c.
// Usage: node brand.mjs <crates/tsrs_checker/src> <report.json>
// Text-level rules (no parser), so the compile errors left afterwards measure what a script cannot do.
import fs from "node:fs";
import path from "node:path";

const [srcDir, reportPath] = process.argv.slice(2);
const files = [];
const walk = (d) => {
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
        const p = path.join(d, e.name);
        if (e.isDirectory()) walk(p);
        else if (e.name.endsWith(".rs")) files.push(p);
    }
};
walk(srcDir);
const text = Object.fromEntries(files.map((f) => [f, fs.readFileSync(f, "utf8")]));

// 1. Type definitions in the crate: name -> body text.
const defs = new Map();
const defRe = /^\s*(?:pub(?:\([^)]*\))?\s+)?(struct|enum|union)\s+([A-Z][A-Za-z0-9_]*)\s*(<[^>{(;]*>)?\s*([({;])/gm;
for (const [f, t] of Object.entries(text)) {
    for (const m of t.matchAll(defRe)) {
        const start = m.index + m[0].length - 1;
        let body = "";
        if (m[4] === ";") body = "";
        else {
            const open = m[4], close = open === "{" ? "}" : ")";
            let depth = 0, i = start;
            for (; i < t.length; i++) {
                if (t[i] === open) depth++;
                else if (t[i] === close && --depth === 0) break;
            }
            body = t.slice(start, i + 1);
        }
        if (!defs.has(m[2])) defs.set(m[2], { file: f, body, generics: m[3] || "" });
    }
}
// 2. Seeds: checker types handed out as handles (`P<X>` for X defined here), then the fixpoint over field types.
const branded = new Set();
for (const t of Object.values(text)) for (const m of t.matchAll(/\bP<([A-Z][A-Za-z0-9_]*)\b/g)) if (defs.has(m[1])) branded.add(m[1]);
const seeds = [...branded].sort();
for (let changed = true; changed;) {
    changed = false;
    for (const [name, d] of defs) {
        if (branded.has(name)) continue;
        if ([...branded].some((b) => new RegExp(`\\b${b}\\b`).test(d.body))) { branded.add(name); changed = true; }
    }
}
const B = [...branded].sort((a, b) => b.length - a.length);
const alt = B.join("|");

let stats = { files: 0, linesChanged: 0, defs: 0, handleTypes: 0, bareTypes: 0, impls: 0, fns: 0, allocs: 0, allocsLeft: 0 };
for (const f of files) {
    const before = text[f];
    let t = before;
    // Definitions: `struct X {` / `struct X<T> {` -> with 'c first.
    t = t.replace(new RegExp(`^(\\s*(?:pub(?:\\([^)]*\\))?\\s+)?(?:struct|enum|union)\\s+)(${alt})\\b(<)?`, "gm"), (m, pre, name, lt) => {
        stats.defs++;
        return lt ? `${pre}${name}<'c, ` : `${pre}${name}<'c>`;
    });
    // Handles: P<X> / P<X<..>> -> Ptr<'c, X<'c ..>>.
    t = t.replace(new RegExp(`\\bP<(${alt})\\b(<)?`, "g"), (m, name, lt) => {
        stats.handleTypes++;
        return lt ? `Ptr<'c, ${name}<'c, ` : `Ptr<'c, ${name}<'c>`;
    });
    // Leave imports and module lines alone: hide them, rewrite, then restore.
    const hidden = [];
    t = t.replace(/^\s*(?:pub(?:\([^)]*\))?\s+)?(?:use|mod)\b[^;]*;/gm, (m) => { hidden.push(m); return `\u0000USE${hidden.length - 1}\u0000`; });
    // Bare type uses in type positions (after `:`, `->`, `&`, `&mut`, `<`, `,` in generics, `dyn`/`impl` bounds excluded).
    t = t.replace(new RegExp(`((?:(?<!:):(?!:)[ \\t]*|->[ \\t]*|&(?:'[a-z_]+[ \\t]+)?(?:mut[ \\t]+)?|<[ \\t]*|,[ \\t]*)(?:Option<|Vec<|Cell<|RefCell<|Box<|\\[)*)(${alt})\\b(?![<:({!\\w'])(?![ \\t]*\\{)`, "g"), (m, pre, name) => {
        stats.bareTypes++;
        return `${pre}${name}<'c>`;
    });
    t = t.replace(/\u0000USE(\d+)\u0000/g, (m, i) => hidden[Number(i)]);
    // A 'static reference to branded data lives as long as the brand.
    t = t.replace(/&'static(\s+)(\[?(?:Ptr<'c|[A-Z][A-Za-z0-9_]*<'c))/g, (m, sp, rest) => { stats.staticRefs = (stats.staticRefs || 0) + 1; return `&'c${sp}${rest}`; });
    // impl headers naming a branded type bare: give it 'c (the next rule declares 'c).
    t = t.replace(new RegExp(`^(\\s*(?:unsafe\\s+)?impl(?:<[^>{]*>)?\\s+(?:[^{\\n]*?\\bfor\\s+)?)(${alt})\\b(<)?(?=[^{\\n]*\\{)`, "gm"), (m, pre, name, lt) => {
        stats.impls++;
        return lt ? `${pre}${name}<'c, ` : `${pre}${name}<'c>`;
    });
    // impl headers that name 'c but do not declare it.
    t = t.replace(/^(\s*(?:unsafe\s+)?impl)(<[^>]*>)?(\s+[^{\n]*'c[^{\n]*\{)/gm, (m, kw, gen, rest) => {
        if (gen && gen.includes("'c")) return m;
        stats.impls++;
        return gen ? `${kw}<'c, ${gen.slice(1)}${rest}` : `${kw}<'c>${rest}`;
    });
    // Allocation through the checker's context where `self` is a checker; P::new elsewhere is left for hand edits.
    t = t.replace(/\bP::new\(/g, () => { stats.allocs++; return "self.cx.alloc("; });
    // fn signatures that name 'c outside an impl<'c ..> block: declare it on the fn.
    const lines = t.split("\n");
    let implDepth = -1, depth = 0;
    for (let i = 0; i < lines.length; i++) {
        const l = lines[i];
        if (implDepth < 0 && /^\s*(?:unsafe\s+)?impl<'c/.test(l)) implDepth = depth;
        const fm = l.match(/^(\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:unsafe\s+)?fn\s+[a-z_][A-Za-z0-9_]*)(<[^>(]*>)?(\s*\()/);
        if (fm && implDepth < 0) {
            // signature may span lines: look ahead to the line with `{` or `;`
            let sig = l, j = i;
            while (!/[{;]\s*$/.test(lines[j]) && j < lines.length - 1) sig += lines[++j];
            if (sig.includes("'c") && !(fm[2] || "").includes("'c")) {
                lines[i] = l.replace(fm[0], fm[2] ? `${fm[1]}<'c, ${fm[2].slice(1)}${fm[3]}` : `${fm[1]}<'c>${fm[3]}`);
                stats.fns++;
            }
        }
        const clean = l.replace(/"(?:\\.|[^"\\])*"/g, '""').replace(/'(?:\\.|[^'\\])'/g, "' '").replace(/\/\/.*$/, "");
        for (const ch of clean) { if (ch === "{") depth++; else if (ch === "}") { depth--; if (depth === implDepth) implDepth = -1; } }
    }
    t = lines.join("\n");
    if (t !== before) {
        stats.files++;
        const a = before.split("\n"), b = t.split("\n");
        for (let i = 0; i < Math.max(a.length, b.length); i++) if (a[i] !== b[i]) stats.linesChanged++;
        fs.writeFileSync(f, t);
    }
}
const report = { seeds, branded: [...branded].sort(), brandedCount: branded.size, typesDefinedInCrate: defs.size, ...stats };
fs.writeFileSync(reportPath, JSON.stringify(report, null, 1));
console.log(JSON.stringify({ ...report, branded: undefined, seeds: undefined }));
