// Branding codemod: brands tsrs_checker's arena types with the checker's allocation lifetime 'c.
// Usage: tools/codemod/brand-checker.sh (or node tools/codemod/brand-checker.mjs <crates/tsrs_checker/src> <report.json>)
// Design and judgment calls: notes/safety-brand-checker.md.
//
// Every checker type that holds a checker-allocated handle (a fixpoint over field types from the `P<X>` seeds) is
// renamed `XIn<'c, ..>`, and `pub type X = XIn<'static>` keeps the old name for the crates that use the checker
// (the compiler, the language server, the printer), which therefore compile unchanged with `'c = 'static`. Inside
// the crate, type positions get `'c`, expression positions (`XIn { .. }`, `XIn::f(..)`) are left to inference, and
// allocations go through the checker's context (`c.cx`, `self.cx`, or a local `cx`). Text-level rules (no parser):
// the compile errors left afterwards measure what a script cannot do.
import fs from "node:fs";
import path from "node:path";
import { CONTAINER_TYPES, containerPass, linksPass, STORES } from "./links-pass.mjs";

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
const original = { ...text };
const linkStats = {};
for (const f of files) if (path.basename(f) === "links.rs") text[f] = linksPass(text[f], linkStats);
for (const f of files) text[f] = containerPass(text[f], linkStats);
// Fields that hold a link store, by name (their `get` calls take the context).
const storeFields = new Set();
for (const t of Object.values(text))
    for (const m of t.matchAll(new RegExp(`^\\s*(?:pub(?:\\([^)]*\\))?\\s+)?([a-z_][a-z0-9_]*):\\s*(?:tsrs_core::)?(?:${STORES.join("|")})(?:In)?<`, "gm"))) storeFields.add(m[1]);

// Hide string literals and comments (their text is output or documentation, never renamed), then restore.
const hide = (t, store) =>
    t.replace(/r#"[\s\S]*?"#|"(?:\\[\s\S]|[^"\\])*"|\/\/[^\n]*|'(?:\\.|[^'\\\n])'/g, (m) => {
        store.push(m);
        return `\u0001${store.length - 1}\u0001`;
    });
const unhide = (t, store) => t.replace(/\u0001(\d+)\u0001/g, (m, i) => store[Number(i)]);

// 1. Type definitions in the crate: name -> body text and generic parameters.
const defs = new Map();
const defRe = /^\s*(?:pub(?:\([^)]*\))?\s+)?(struct|enum|union)\s+([A-Z][A-Za-z0-9_]*)\s*(<[^>{(;]*>)?\s*([({;]|where)/gm;
for (const [f, raw] of Object.entries(text)) {
    const t = hide(raw, []);
    for (const m of t.matchAll(defRe)) {
        const start = m.index + m[0].length - 1;
        let body = "";
        if (m[4] !== ";") {
            const open = t.indexOf(m[4] === "where" ? "{" : m[4], start), o = t[open], close = o === "{" ? "}" : ")";
            let depth = 0, i = open;
            for (; i < t.length; i++) {
                if (t[i] === o) depth++;
                else if (t[i] === close && --depth === 0) break;
            }
            body = t.slice(open, i + 1);
        }
        if (!defs.has(m[2])) defs.set(m[2], { file: f, body, generics: m[3] || "" });
    }
    // Type aliases (`type ErrorReporter<'a> = &'a mut dyn FnMut(&mut Checker, ..)`): the right side is the body.
    for (const m of t.matchAll(/^(?:pub(?:\([^)]*\))?\s+)?type\s+([A-Z][A-Za-z0-9_]*)\s*(<[^>=]*>)?\s*=([^;]*);/gm))
        if (!defs.has(m[1])) defs.set(m[1], { file: f, body: m[3], generics: m[2] || "", alias: true });
}
// 2. Seeds: checker types handed out as handles (`P<X>` for X defined here), then the fixpoint over field types.
const branded = new Set();
// Seeds: types that hold a handle, slice or reference to a checker type (`P<X>`, `&'static [X]`, `ThinSlice<X>`, ..
// for X defined in the crate); a record of plain numbers or of AST handles is left alone. The link stores are pass 0's.
const skip = new Set([...STORES, ...CONTAINER_TYPES].flatMap((s) => [s, `${s}In`]));
const refersToCrateType = (body) => {
    if (/&'static \[P<|\b(?:ThinSlice|ThinSliceCell|OptionThinSliceCell|SliceCell|OptionSliceCell|PSliceCell|OvOptionThinSliceCell)<P</.test(body)) return true;
    for (const re of [/\bP<([A-Z][A-Za-z0-9_]*)\b/g, /&'static\s+\[?([A-Z][A-Za-z0-9_]*)\b/g,
        /\b(?:ThinSlice|ThinSliceCell|OptionThinSliceCell|SliceCell|OptionSliceCell|PSliceCell|PChunk|PEither|RefEither)<([A-Z][A-Za-z0-9_]*)\b/g,
        /\btsrs_core::LinkStore<[^,>]+,\s*([A-Z][A-Za-z0-9_]*)\b/g])
        for (const m of body.matchAll(re)) if (defs.has(m[1]) && !skip.has(m[1])) return true;
    return false;
};
for (const [name, d] of defs) if (!skip.has(name) && refersToCrateType(d.body)) branded.add(name);
const seeds = [...branded].sort();
for (let changed = true; changed;) {
    changed = false;
    for (const [name, d] of defs) {
        if (branded.has(name) || skip.has(name)) continue;
        if ([...branded].some((b) => new RegExp(`(?<!^[ \\t]*)\\b${b}\\b`, "m").test(d.body))) { branded.add(name); changed = true; }
    }
}
// `Program` is implemented by the compiler crate for the process-lifetime program: it keeps the `'static` checker.
const EXTERNAL_TRAITS = ["Program"];
const localMods = new Set(files.map((p) => path.basename(p, ".rs")).concat(["crate", "self", "super"]));
// The checker's own traits that mention a branded type or a checker handle take 'c (scanned before any file is
// rewritten, since a trait is used in files before the one that defines it).
const preTraits = new Set();
for (const raw of Object.values(text))
    for (const m of hide(raw, []).matchAll(/^(?:pub(?:\([^)]*\))?\s+)?trait\s+(\w+)[^{]*\{([\s\S]*?)^\}/gm))
        if (!EXTERNAL_TRAITS.includes(m[1]) && ([...branded].some((b) => new RegExp(`\\b${b}\\b`).test(m[2])) || refersToCrateType(m[2]))) preTraits.add(m[1]);
const B = [...branded].sort((a, b) => b.length - a.length);
const alt = B.join("|");
const altIn = B.map((b) => `${b}In`).join("|");
// The core's lifetime-generic containers (step 1): `X<..'c..>` -> `XIn<'c, ..>`.
// The checker's own link stores (links.rs, pass 0) shadow the core's `LinkStore`.
const CONTAINERS = ["OptionThinSliceCell", "OptionSliceCell", "ThinSliceCell", "PSliceCell", "SliceCell", "ThinSlice",
    "RefEither", "PEither", "PChunk", "OvOptionThinSliceCell", ...STORES, ...CONTAINER_TYPES];

const stats = { files: 0, defs: 0, aliases: 0, renamed: 0, handleTypes: 0, bareTypes: 0, impls: 0, fns: 0,
    staticRefs: 0, containers: 0, allocs: {}, allocsLeft: {}, current: {}, constructors: 0 };
const bump = (o, k) => { o[k] = (o[k] || 0) + 1; };

// Balanced generic arguments starting at t[i] === "<": returns the index of the matching ">".
const closeAngle = (t, i) => {
    let d = 0;
    for (let j = i; j < t.length; j++) {
        if (t[j] === "<") d++;
        else if (t[j] === ">" && t[j - 1] !== "-" && --d === 0) return j;
        else if (t[j] === ";" || t[j] === "{") return -1;
    }
    return -1;
};
// The generic parameter names of `<T: Bound, const N: usize>` (for the alias `type X<T> = XIn<'static, T>`).
const paramNames = (g) => {
    if (!g) return [];
    const inner = g.slice(1, -1);
    const out = [];
    let d = 0, cur = "";
    for (const ch of inner) {
        if (ch === "<" || ch === "(") d++;
        if (ch === ">" || ch === ")") d--;
        if (ch === "," && d === 0) { out.push(cur); cur = ""; } else cur += ch;
    }
    if (cur.trim()) out.push(cur);
    return out.map((p) => p.trim().replace(/^const\s+/, "").split(/[:=\s]/)[0]).filter(Boolean);
};

// Functions that build a checker (`Box::new(Checker {`): they keep the old names (`'c = 'static`) and get a
// context from the current allocation target (the same arena `P::new` uses there).
const isConstructorBody = (body) => /\bBox::new\(Checker \{/.test(body);

for (const f of files) {
    const before = text[f];
    const store = [];
    let t = hide(before, store);

    // Constructor functions: cut them out of the renaming (restored afterwards with their own edits).
    const ctors = [];
    {
        const lines = t.split("\n");
        const out = [];
        for (let i = 0; i < lines.length; i++) {
            const l = lines[i];
            if (/^\s*(?:pub(?:\([^)]*\))?\s+)?fn\s+\w+/.test(l)) {
                let depth = 0, j = i, started = false;
                for (; j < lines.length; j++) {
                    for (const ch of lines[j]) { if (ch === "{") { depth++; started = true; } else if (ch === "}") depth--; }
                    if (started && depth === 0) break;
                    if (!started && /;\s*$/.test(lines[j])) break;
                }
                const body = lines.slice(i, j + 1).join("\n");
                if (started && isConstructorBody(body)) {
                    let fn = body.replace(/\{/, "{\n    let cx = ExclusiveCx::current();");
                    const idx = fn.search(/is_fork: (?:false|true),/);
                    if (idx >= 0) {
                        const head = fn.slice(0, idx).replace(/\bP::new\(/g, () => { bump(stats.allocs, "P::new"); return "cx.alloc("; });
                        const tail = fn.slice(idx).replace(/(is_fork: (?:false|true),)/, "$1\n        cx,").replace(/\bP::new\(/g, () => { bump(stats.allocs, "P::new"); return "c.cx.alloc("; });
                        fn = head + tail;
                    } else {
                        fn = fn.replace(/\bP::new\(/g, () => { bump(stats.allocs, "P::new"); return "cx.alloc("; });
                    }
                    ctors.push(fn);
                    out.push(`\u0002${ctors.length - 1}\u0002`);
                    stats.constructors++;
                    i = j;
                    continue;
                }
            }
            out.push(l);
        }
        t = out.join("\n");
    }

    // Slice fields of a branded record hold slices the checker allocates (through its context): `&'static [..]` becomes
    // `&'c [..]` (slices of the AST still coerce to it).
    t = t.replace(new RegExp(`^([ \\t]*(?:pub(?:\\([^)]*\\))?\\s+)?(?:struct|enum)\\s+(?:${alt})\\b[^{;]*\\{)([\\s\\S]*?)^\\}`, "gm"), (m, head, body) => {
        const b2 = body.replace(/&'static \[/g, () => { stats.sliceFields = (stats.sliceFields || 0) + 1; return "&'c ["; })
            .replace(/\b(Box|Rc)<dyn\s+(Fn|FnMut|FnOnce)(\([^()]*(?:\([^()]*\)[^()]*)*\))(\s*->\s*(?:\([^()]*\)|[\w:&' ]+(?:<(?:[^<>]|<(?:[^<>]|<[^<>]*>)*>)*>)?))?((?:\s*\+\s*(?:Send|Sync))*)>/g, (m0, k, tr, args, ret, bounds) => `${k}<dyn ${tr}${args}${ret || ""}${bounds || ""} + 'c>`)
            .replace(/(?<![\w:])(ThinSlice|ThinSliceCell|OptionThinSliceCell|SliceCell|OptionSliceCell|PSliceCell|OvOptionThinSliceCell)<(?!'c)/g, (m0, n) => { stats.containers++; return `${n}In<'c, `; })
            .replace(new RegExp(`&'static ((?:${[...defs.keys()].filter((d) => !d.endsWith("In")).sort((a, b) => b.length - a.length).join("|")})\\b)`, "g"), (m, n) => { stats.sliceFields++; return `&'c ${n}`; });
        return head + b2 + "}";
    });
    // Definitions: `struct X {` -> `struct XIn<'c> {`, with `pub type X = XIn<'static>;` after the item.
    {
        const re = new RegExp(`^([ \\t]*)((?:pub(?:\\([^)]*\\))?\\s+)?)(struct|enum|union|type)\\s+(${alt})\\b(<[^>{(;=]*>)?`, "gm");
        const inserts = [];
        t = t.replace(re, (m, ind, vis, kw, name, gen, off) => {
            if (kw === "type" && ind) return m;
            stats.defs++;
            inserts.push({ off, name, vis, ind, gen: gen || "" });
            return gen ? `${ind}${vis}${kw} ${name}In<'c, ${gen.slice(1)}` : `${ind}${vis}${kw} ${name}In<'c>`;
        });
        // Insert the aliases after each item's end (second scan on the rewritten text, by name).
        for (const ins of inserts) {
            const start = t.search(new RegExp(`(?:struct|enum|union|type) ${ins.name}In<'c`));
            if (start < 0) continue;
            let i = start, depth = 0, end = -1;
            for (; i < t.length; i++) {
                const ch = t[i];
                if (ch === "{" || ch === "(") depth++;
                else if (ch === "}" || ch === ")") { depth--; if (depth === 0) { end = t[i] === "}" ? i : t.indexOf(";", i); break; } }
                else if (ch === ";" && depth === 0) { end = i; break; }
                else if (ch === "=" && depth === 0 && t[i + 1] !== ">" && /^type /.test(t.slice(start, start + 5))) { end = t.indexOf(";", i); break; }
            }
            if (end < 0) continue;
            // Only emit `'static` aliases for `pub` types (or types named inside constructor functions).
            if (ins.vis.trim() !== "pub" && !new RegExp(`\\b${ins.name}\\b`).test(ctors.join("\n"))) continue;
            const names = paramNames(ins.gen);
            const lhs = names.length ? `${ins.name}<${names.join(", ")}>` : ins.name;
            const rhs = names.length ? `${ins.name}In<'static, ${names.join(", ")}>` : `${ins.name}In<'static>`;
            t = `${t.slice(0, end + 1)}\n${ins.ind}${ins.vis}type \u0006${lhs} = ${rhs};${t.slice(end + 1)}`;
            stats.aliases++;
        }
    }

    // Leave `pub use` lines alone (they export the old names); private `use` lines import the new ones.
    const hiddenUse = [];
    t = t.replace(/^[ \t]*pub(?:\([^)]*\))?\s+use\b[^;]*;|^[ \t]*use\s+(?!crate::|self::|super::)[^;]*;|^[ \t]*(?:pub(?:\([^)]*\))?\s+)?mod\b[^;{]*;/gm, (m) => {
        // A \`pub use\` list naming a branded type exports the new name next to the old one.
        if (/^[ \t]*pub/.test(m) && /\{/.test(m)) m = m.replace(new RegExp(`\\b(${[alt, ...CONTAINER_TYPES].join("|")})\\b(?=\\s*[,}])`, "g"), "$1, $1In");
        hiddenUse.push(m);
        return `\u0003${hiddenUse.length - 1}\u0003`;
    });
    // Enum variants that share a branded type's name stay as they are: names at the start of a line in an enum body.
    t = t.replace(/(^|\n)([ \t]*(?:pub(?:\([^)]*\))?\s+)?enum\s+\w+[^{;]*\{)/g, (m) => m + "\u0007");
    {
        let out = "", i = 0;
        for (;;) {
            const k = t.indexOf("\u0007", i);
            if (k < 0) { out += t.slice(i); break; }
            out += t.slice(i, k);
            let depth = 1, j = k + 1;
            for (; j < t.length && depth > 0; j++) { if (t[j] === "{") depth++; else if (t[j] === "}") depth--; }
            const body = t.slice(k + 1, j);
            let d = 0, b2 = "";
            for (const line of body.split("\n")) {
                b2 += (d === 0 ? line.replace(/^([ \t]*)([A-Z]\w*)\b/, "$1\u0006$2") : line) + "\n";
                for (const ch of line) { if ("{([".includes(ch)) d++; else if ("})]".includes(ch)) d--; }
            }
            out += b2.slice(0, -1);
            i = j;
        }
        t = out;
    }
    // A name the file imports from another crate or std (\`use std::collections::hash_map::Entry\`) keeps its meaning there.
    const foreign = new Set();
    for (const m of hiddenUse.join("\n").matchAll(/^[ \t]*use\s+(?!crate::|self::|super::)([\w:]+)(?:::\{([^}]*)\})?;/gm)) {
        if (m[2]) for (const n of m[2].split(",")) foreign.add(n.trim().split(/\s/)[0]);
        else foreign.add(m[1].split("::").pop());
    }
    // Rename every other mention of a branded type (not after another crate's path, not a field or method).
    t = t.replace(new RegExp(`(?<![\\w\\u0006]|(?<!\\.)\\.|[A-Z]\\w*::|(?<!\\*)\\bconst\\s+|=>\\s*(?=\\w+\\s*,))((?:[a-z_][a-z0-9_]*::)*)(${alt})\\b(?!In\\b)`, "g"), (m, prefix, name) => {
        const first = prefix.split("::")[0];
        if (prefix && !localMods.has(first)) return m;
        if (!prefix && foreign.has(name)) return m;
        stats.renamed++;
        return `${prefix}${name}In`;
    });
    t = t.replace(/\u0003(\d+)\u0003/g, (m, i) => hiddenUse[Number(i)]).replace(/\u0006/g, "");

    // Types defined with generic parameters: an explicit argument list gets 'c first.
    for (const name of B.filter((b) => defs.get(b).generics)) {
        t = t.replace(new RegExp(`\\b(${name}In)<(?!'c\\b|'static\\b)`, "g"), "$1<'c, ");
    }
    // Handles: P<XIn> / P<XIn<..>> -> Ptr<'c, XIn<'c ..>>.
    t = t.replace(new RegExp(`\\bP<(${altIn})\\b(<)?`, "g"), (m, name, lt) => {
        stats.handleTypes++;
        return lt ? `Ptr<'c, ${name}<'c, ` : `Ptr<'c, ${name}<'c>`;
    });
    // Handles to the other checker types (records of numbers and flags such as `Type`'s header): the handle carries
    // the brand, the record does not.
    {
        const plain = [...defs.keys()].filter((d) => !branded.has(d) && !skip.has(d)).sort((a, b) => b.length - a.length);
        t = t.replace(new RegExp(`\\bP<((?:crate::\\w+::)?)(${plain.join("|")})\\b`, "g"), (m, path, name) => {
            stats.plainHandles = (stats.plainHandles || 0) + 1;
            return `Ptr<'c, ${path}${name}`;
        });
    }
    // Bare type uses in type positions (after `:`, `->`, `&`, `&mut`, `<`, `,`, `dyn`, `impl`, `as`, `for`).
    const hiddenUse2 = [];
    t = t.replace(/^[ \t]*(?:pub(?:\([^)]*\))?\s+)?(?:use|mod)\b[^;]*;/gm, (m) => { hiddenUse2.push(m); return `\u0004${hiddenUse2.length - 1}\u0004`; });
    t = t.replace(new RegExp(`((?:(?<!:):(?!:)[ \\t]*|->[ \\t]*|&(?:'[a-z_]+[ \\t]+)?(?:mut[ \\t]+)?|(?<!::)<[ \\t]*|,[ \\t]*|\\bas[ \\t]+|\\(|\\[|=[ \\t]*(?=[A-Z]\\w*In\\b[^{(:]*;))(?:Option<|Vec<|Cell<|RefCell<|Box<|Rc<|\\[)*(?:(?:crate|self|super|[a-z_][a-z0-9_]*)::)*)(${altIn})\\b(?![<:({!\\w'])(?![ \\t]*\\{)`, "g"), (m, pre, name) => {
        // `(XIn` / `[XIn` only in type positions: tuple types and arrays/slices of the type.
        // After a lone `(` or `[` a bare branded name is a type too (variant payloads, tuple fields, arrays, macro
        // arguments): a branded type is never a unit value, and paths, literals and calls are excluded above.
        stats.bareTypes++;
        return `${pre}${name}<'c>`;
    });
    t = t.replace(new RegExp(`((?:->[ \\t]*(?:&(?:'[a-z_]+[ \\t]+)?(?:mut[ \\t]+)?)?|&'[a-z_]+[ \\t]+(?:mut[ \\t]+)?)(?:Option<|Vec<|Cell<|RefCell<|Box<|Rc<|\\[)*)(${altIn})\\b(?=[ \\t]*\\{)`, "g"), (m, pre, name) => {
        stats.bareTypes++;
        return `${pre}${name}<'c>`;
    });
    t = t.replace(/\u0004(\d+)\u0004/g, (m, i) => hiddenUse2[Number(i)]);
    // A 'static reference to branded data lives as long as the brand.
    t = t.replace(/&'static(\s+)(\[?(?:Ptr<'c|[A-Z][A-Za-z0-9_]*In<'c))/g, (m, sp, rest) => { stats.staticRefs++; return `&'c${sp}${rest}`; });
    // Core containers holding branded data: `X<..'c..>` -> `XIn<'c, ..>`.
    for (const name of CONTAINERS) {
        const re = new RegExp(`(?<![\\w]|(?<!crate::\\w+)(?<!tsrs_core)::|\\btype\\s+|\\bstruct\\s+)${name}<`, "g");
        let out = "", last = 0;
        for (const m of t.matchAll(re)) {
            const open = m.index + name.length;
            const close = closeAngle(t, open);
            if (close < 0) continue;
            const args = t.slice(open + 1, close);
            // A link store hands out values allocated through the checker's context even when they hold no handle.
            if (!/'c\b/.test(args) && !STORES.includes(name)) continue;
            out += t.slice(last, m.index) + `${name}In<'c, ${args}>`;
            last = close + 1;
            stats.containers++;
        }
        t = out + t.slice(last);
    }
    t = t.replace(/^((?:crate::)?(?!macro_rules\b)\w+!\s*[({])[ \t]*$([\s\S]*?)^([)}];?)/gm, (m, open, body, close) =>
        open + body.replace(new RegExp(`(?<![\\w:])((?:crate::\\w+::)?(?:${altIn}))\\b(?![<\\w:({])`, "g"), "$1<'_>") + close);
    t = t.replace(/\btsrs_core::LinkStore::(?=[a-z_])/g, "tsrs_core::LinkStoreIn::");
    t = t.replace(new RegExp(`(?<![\\w:])(${CONTAINERS.join("|")})::(?=[a-z_])`, "g"), (m, name) => { stats.containerPaths = (stats.containerPaths || 0) + 1; return `${name}In::`; });
    // impl headers naming a branded type bare: give it 'c (the next rule declares 'c).
    t = t.replace(new RegExp(`^(\\s*(?:unsafe\\s+)?impl(?:<[^>{]*>)?\\s+(?:[^{\\n]*?\\bfor\\s+)?)(${altIn})\\b(?!<'c\\b)(<)?(?=[^{\\n]*\\{)`, "gm"), (m, pre, name, lt) => {
        stats.impls++;
        return lt ? `${pre}${name}<'c, ` : `${pre}${name}<'c>`;
    });
    t = t.replace(new RegExp(`(\\bfor\\s+)(${altIn})\\b(?![<\\w])`, "g"), (m, pre, name) => `${pre}${name}<'c>`);
    // impl headers that name 'c but do not declare it.
    t = t.replace(/^(\s*(?:unsafe\s+)?impl)(<[^>]*>)?(\s+[^{\n]*'c[^{\n]*\{)/gm, (m, kw, gen, rest) => {
        if (gen && gen.includes("'c")) return m;
        stats.impls++;
        return gen ? `${kw}<'c, ${gen.slice(1)}${rest}` : `${kw}<'c>${rest}`;
    });

    // Traits: the checker's own traits over branded types take 'c as a parameter (`trait TypeExt<'c>`); a trait that
    // other crates implement (`SymbolTracker`, implemented by declaration emit and the transformers) keeps the
    // `'static` checker, so its signature is unchanged (notes, call 7).
    for (const m of [...t.matchAll(/^((?:pub(?:\([^)]*\))?\s+)?trait\s+)(\w+)(\s*(?::[^{]*)?\{)/gm)].reverse()) {
        const name = m[2];
        let depth = 0, j = m.index + m[0].length - 1;
        for (; j < t.length; j++) { if (t[j] === "{") depth++; else if (t[j] === "}" && --depth === 0) break; }
        const body = t.slice(m.index + m[0].length, j);
        if (EXTERNAL_TRAITS.includes(name)) {
            const fixed = body.replace(/CheckerIn<'c>/g, "Checker").replace(/(fn\s+\w+)<'c>/g, "$1").replace(/(fn\s+\w+)<'c, /g, "$1<");
            t = t.slice(0, m.index + m[0].length) + fixed + t.slice(j);
            continue;
        }
        if (!preTraits.has(name)) continue;
        const fixed = body.replace(/(fn\s+\w+)<'c>/g, "$1").replace(/(fn\s+\w+)<'c, /g, "$1<");
        t = t.slice(0, m.index) + `${m[1]}${name}<'c>${m[3]}` + fixed + t.slice(j);
    }
    // impls of an external trait keep its signature
    for (const name of EXTERNAL_TRAITS) {
        t = t.replace(new RegExp(`^(impl(?:<[^>]*>)?\\s+${name}\\s+for\\s+[^{]*\\{)([\\s\\S]*?)^\\}`, "gm"), (m, head, body) =>
            head + body.replace(/(fn\s+\w+)(\s*\(\s*&self,\s*c:\s*&mut\s+)CheckerIn<'c>/g, "$1$2Checker").replace(/(fn\s+\w+\([^)]*?)CheckerIn<'c>/g, "$1Checker") + "}");
    }
    if (preTraits.size) {
        const alt = [...preTraits].join("|");
        t = t.replace(new RegExp(`(\\bimpl(?:<[^>]*>)?\\s+|\\bdyn\\s+|(?<!:):\\s*|\\+\\s*)(${alt})\\b(?!<)`, "g"), "$1$2<'c>");
        t = t.replace(/^(\s*(?:unsafe\s+)?impl)(<[^>]*>)?(\s+[^{\n]*'c[^{\n]*\{)/gm, (m, kw, gen, rest) => (gen && gen.includes("'c") ? m : gen ? `${kw}<'c, ${gen.slice(1)}${rest}` : `${kw}<'c>${rest}`));
    }
    const crateNames = [...defs.keys()].filter((d) => !d.endsWith("In")).sort((a, b) => b.length - a.length).join("|");
    const crateRef = new RegExp(`&'static ((?:${crateNames})\\b)`);
    const crateRefG = new RegExp(`&'static ((?:${crateNames})\\b)`, "g");
    // Line pass: declare 'c on fns outside impl<'c ..> blocks; route allocations through the checker's context.
    const lines = t.split("\n");
    let implDepth = -1, implSelf = "", implHasC = false, depth = 0;
    const fnStack = [];
    const curFn = () => (fnStack.length ? fnStack[fnStack.length - 1] : null);
    // `alloc_str` stays on the thread's arena: strings flow into diagnostics and the AST (notes, call 6).
    // Slices (`alloc_vec`, `alloc_slice`) stay on the current target too, through the core's lifetime-generic forms
    // (notes, call 8); objects go through the context.
    const ALLOC = /(?<![.\w])(?:tsrs_core::)?(P::new)\(/g;
    const METHOD = { "P::new": "alloc", alloc_vec: "alloc_vec", alloc_slice: "alloc_slice", alloc_str: "alloc_str" };
    for (let i = 0; i < lines.length; i++) {
        let l = lines[i];
        const im = l.match(/^\s*(?:unsafe\s+)?impl(?:<[^>]*>)?\s+(?:[^{]*\bfor\s+)?([A-Z]\w*)/);
        if (implDepth < 0 && im && /\{\s*$/.test(l)) { implDepth = depth; implSelf = im[1]; implHasC = /^\s*(?:unsafe\s+)?impl<'c/.test(l); }
        if (implDepth < 0 && /^\s*(?:pub(?:\([^)]*\))?\s+)?trait\s+\w+<'c/.test(l) && /\{\s*$/.test(l)) { implDepth = depth; implSelf = ""; }
        const fm = l.match(/^(\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:unsafe\s+)?fn\s+[a-z_][A-Za-z0-9_]*)(<(?:[^<>(]|<(?:[^<>]|<[^<>]*>)*>)*>)?(\s*\()/);
        if (fm) {
            let sig = l, j = i;
            while (!/[{;]\s*$/.test(lines[j]) && j < lines.length - 1) sig += lines[++j];
            // A helper generic over the pointee (\`fn tagged<T>(p: P<T>, ..)\`) takes handles of any checker type.
            const tparams = (fm[2] || "").match(/\b[A-Z]\w*\b/g) || [];
            if (tparams.length && new RegExp(`\\bP<(?:${tparams.join("|")})>`).test(sig)) {
                for (let k = i; k <= j; k++) lines[k] = lines[k].replace(new RegExp(`\\bP<(${tparams.join("|")})>`, "g"), "Ptr<'c, $1>");
                l = lines[i];
                sig = lines.slice(i, j + 1).join("");
                stats.genericHelpers = (stats.genericHelpers || 0) + 1;
            }
            const inImplC = implDepth >= 0 && depth <= implDepth + 1 && /^\s*(?:(?:unsafe\s+)?impl<'c|(?:pub(?:\([^)]*\))?\s+)?trait\s+\w+<'c)/.test(lines.slice(0, i).reverse().find((x) => /^\s*(?:(?:unsafe\s+)?impl|(?:pub(?:\([^)]*\))?\s+)?trait)\b/.test(x)) || "");
            if (((inImplC && /In$/.test(implSelf)) || /CheckerIn<'c>/.test(sig)) && (/&'static \[/.test(sig) || /&'static self\b/.test(sig) || crateRef.test(sig))) {
                for (let k = i; k <= j; k++) lines[k] = lines[k].replace(/&'static \[/g, "&'c [").replace(/&'static self\b/g, "&'c self").replace(crateRefG, "&'c $1");
                l = lines[i];
                sig = lines.slice(i, j + 1).join("");
                stats.sliceAccessors = (stats.sliceAccessors || 0) + 1;
            }
            if (sig.includes("'c") && !inImplC && !/^<'c[,>]/.test(fm[2] || "")) {
                l = l.replace(fm[0], fm[2] ? `${fm[1]}<'c, ${fm[2].slice(1)}${fm[3]}` : `${fm[1]}<'c>${fm[3]}`);
                stats.fns++;
            }
            if (/\{\s*$/.test(sig)) {
                const cp = sig.match(/\b(\w+):\s*&(?:'\w+\s+)?(?:mut\s+)?CheckerIn\b/);
                const ctx = cp ? `${cp[1]}.cx` : /&(?:mut\s+)?self\b/.test(sig) && implSelf === "CheckerIn" ? "self.cx" : null;
                fnStack.push({ depth, ctx, hasC: sig.includes("'c") });
            }
        }
        const top = curFn();
        if (top && top.ctx === null && /^\s*let\s+cx\s*=/.test(l)) top.ctx = "cx";
        // A boxed closure made where 'c is in scope may capture branded values: bounded by 'c.
        if (implHasC || (top && top.hasC) || (fm && l.includes("'c")))
            l = l.replace(/\bBox<dyn\s+(Fn|FnMut|FnOnce)(\([^()]*(?:\([^()]*\)[^()]*)*\))(\s*->\s*(?:\([^()]*\)|[\w:&' ]+(?:<(?:[^<>]|<(?:[^<>]|<[^<>]*>)*>)*>)?))?((?:\s*\+\s*(?:Send|Sync))*)>/g, (m, tr, args, ret, bounds) => `Box<dyn ${tr}${args}${ret || ""}${bounds || ""} + 'c>`);
        const chain = i > 0 && (lines[i - 1].match(/\b(self|c)\.([a-z_][a-z0-9_]*)\s*$/) ||
            (i > 1 && /\b(?:self|c)\s*$/.test(lines[i - 2]) && lines[i - 1].match(/^\s*\.([a-z_][a-z0-9_]*)\s*$/) &&
                [null, lines[i - 2].match(/\b(self|c)\s*$/)[1], lines[i - 1].match(/^\s*\.([a-z_][a-z0-9_]*)\s*$/)[1]]));
        if (chain && storeFields.has(chain[2]) && /^\s*\.get\(/.test(l)) {
            l = l.replace(/\.get\(/, `.get_in(&${chain[1]}.cx, `);
            bump(stats.allocs, "link get");
        }
        l = l.replace(/\b(self|c|[a-z_]\w*)\.([a-z_][a-z0-9_]*)\.get\(/g, (m, recv, field) => {
            if (!storeFields.has(field)) return m;
            const ctx = (top && top.ctx) || (recv === "c" ? "c.cx" : null);
            if (!ctx) return m;
            bump(stats.allocs, "link get");
            return `${recv}.${field}.get_in(&${ctx}, `;
        });
        l = l.replace(ALLOC, (m, what, off, line) => {
            const ty = what === "P::new" && line.slice(off + m.length).match(/^\s*(?:[a-z_]\w*::)*([A-Z]\w*)/);
            if (ty && !defs.has(ty[1]) && !/^(Cell|RefCell|Vec|Box|Some|Option)$/.test(ty[1])) { bump(stats.current, "P::new (AST value)"); return "Ptr::new_current("; }
            if (!(top && top.ctx)) { bump(stats.allocsLeft, what); return m; }
            bump(stats.allocs, what);
            return `${top.ctx}.${METHOD[what]}(`;
        });
        lines[i] = l;
        for (const ch of l) {
            if (ch === "{") depth++;
            else if (ch === "}") {
                depth--;
                if (fnStack.length && depth === fnStack[fnStack.length - 1].depth) fnStack.pop();
                if (depth === implDepth) { implDepth = -1; implSelf = ""; implHasC = false; }
            }
        }
    }
    t = lines.join("\n");
    // Impls a macro generates for a type it is given (`impl Deref for $t`) declare 'c.
    t = t.replace(/^(\s*impl)( (?:std::ops::Deref|TypePayload|payload_seal::Sealed|\$crate::links::LinkCopy) for \$\w+)/gm, "$1<'c>$2");
    // Constant items cannot name 'c: sizes and asserts are the same for every lifetime.
    t = t.replace(/^(?:pub(?:\([^)]*\))?\s+)?const\s[^;]*;/gm, (m) => m.replace(/'c\b/g, "'static"));
    // The type header's payload lives as long as the header (types.rs).
    t = t.replace(/pub trait TypePayload: Sized \+ 'static \+ /, "pub trait TypePayload: Sized + ");
    t = t.replace(/fn payload<T: TypePayload>\(&self\) -> &'static T/, "fn payload<T: TypePayload + 'c>(&self) -> &'c T");
    t = t.replace(/(pub fn alloc<T: TypePayload)>\(/, "$1 + 'c>(");
    // Allocations that follow the thread's current target (scratch, recycled, and `P::new` where no context is in
    // scope) keep today's arena through the core's lifetime-generic forms (notes/safety-brand-checker.md, call 3).
    t = t.replace(/(?<![.\w])P::(new_recycled|new_scratch|new_in|from_arena|from_bits|from_bits_opt|from_key|from_key_opt|unpack|unpack_opt)\(/g, (m, what) => { bump(stats.current, what); return `Ptr::${what}(`; });
    t = t.replace(/(?<![.\w])(?:tsrs_core::)?P::new\(/g, () => { bump(stats.current, "P::new"); return "Ptr::new_current("; });
    // A trait object or opaque type over 'c is bounded by 'c (a closure in a fn generic over 'c has 'c in its type).
    t = t.replace(/^((?:pub(?:\([^)]*\))?\s+)?type\s+\w+In<'c[^;]*;)/gm, (m) =>
        m.replace(/(?<!&'\w+\s+(?:mut\s+)?)\bdyn\s+(Fn|FnMut|FnOnce)(\([^()]*(?:\([^()]*\)[^()]*)*\))(\s*->\s*(?:\([^()]*\)|[\w:&' ]+(?:<(?:[^<>]|<(?:[^<>]|<[^<>]*>)*>)*>)?))?(?=\s*[>,;])/g, (d) => `${d} + 'c`));
    t = t.replace(/^(.*'c.*?)\+ 'static\b/gm, "$1+ 'c");
    t = t.replace(/\bCow<'static, /g, (m, off) => (/'c/.test(t.slice(Math.max(0, off - 2000), off)) ? "Cow<'c, " : m));
    // An opaque return type that names 'c captures it.
    t = t.replace(/^(.*'c.*)\buse<>/gm, "$1use<'c>");
    // A function-type alias over the checker borrows it for 'c, not for ever.
    t = t.replace(/^((?:pub(?:\([^)]*\))?\s+)?type\s+\w+In<'c[^;]*?)&'static dyn/gm, "$1&'c dyn");
    // A handle to a value that holds 'c (`P<ThinSliceCellIn<'c, ..>>`, `P<RefCell<..'c..>>`) is a handle of lifetime 'c;
    // so is a slice iterator over such values.
    for (const [head, repl] of [["P<", "Ptr<'c, "], ["Iter<'static, ", "Iter<'c, "]]) {
        let out = "", last = 0;
        for (const m of t.matchAll(new RegExp(`(?<![\\w])${head.replace(/[<']/g, (c) => "\\" + c)}`, "g"))) {
            const open = m.index + head.indexOf("<");
            const close = closeAngle(t, open);
            if (close < 0 || !/'c\b/.test(t.slice(open, close))) continue;
            out += t.slice(last, m.index) + repl;
            last = m.index + head.length;
            stats.lifetimeHandles = (stats.lifetimeHandles || 0) + 1;
        }
        t = out + t.slice(last);
    }
    // A 'static reference to a trait object over 'c (`&'static dyn SymbolTracker<'c>`) lives as long as the brand.
    t = t.replace(/&'static(\s+)dyn(\s+)(\w+)<'c>/g, (m, a1, a2, n) => { stats.staticRefs++; return `&'c${a1}dyn${a2}${n}<'c>`; });
    // After the containers became `XIn<'c, ..>`: a 'static reference to one lives as long as the brand.
    t = t.replace(/&'static(\s+)([A-Z][A-Za-z0-9_]*In<'c)/g, (m, sp, rest) => { stats.staticRefs++; return `&'c${sp}${rest}`; });
    // A type payload in a branded impl lives as long as its header.
    t = t.replace(/<T: TypePayload>/g, (m, off) => (/impl<'c/.test(t.slice(Math.max(0, t.lastIndexOf("\nimpl", off)), off)) ? "<T: TypePayload + 'c>" : m));
    // A boxed closure over the checker is bounded by 'c (its type is generic over 'c).
    t = t.replace(/\b(Box|Rc)<\s*dyn\s+(Fn|FnMut|FnOnce)(\([^()]*(?:\([^()]*\)[^()]*)*\))(\s*->\s*(?:\([^()]*\)|[\w:&' ]+(?:<(?:[^<>]|<(?:[^<>]|<[^<>]*>)*>)*>)?))?((?:\s*\+\s*(?:Send|Sync))*)\s*>/g,
        (m, k, tr, args, ret, bounds) => (/'c\b/.test(args + (ret || "")) ? `${k}<dyn ${tr}${args}${ret || ""}${bounds || ""} + 'c>` : m));
    // Elide `'c` on `impl<'c ..> ... { body }` and `fn name<'c ..>(..) { body }` when clippy::needless_lifetimes /
    // elidable_lifetime_names flags it (no `'c` inside the body, and a single input lifetime).
    {
        const matchBlock = (str, openIdx) => {
            let d = 0;
            for (let k = openIdx; k < str.length; k++) {
                if (str[k] === "{") d++;
                else if (str[k] === "}" && --d === 0) return k;
            }
            return -1;
        };
        // 1. Elidable `fn name<'c[, ...]>(params)[ -> ret] { body }` (run before impls so eliding nested fns frees enclosing impls)
        for (const m of [...t.matchAll(/^([ \t]*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:unsafe\s+)?fn\s+[a-z_][A-Za-z0-9_]*)<'c(,\s*[^>(]*)?>(\([^)]*\))([^{;]*)\{/gm)].reverse()) {
            const openIdx = m.index + m[0].length - 1;
            const closeIdx = matchBlock(t, openIdx);
            if (closeIdx < 0) continue;
            const params = m[3];
            const ret = m[4];
            const body = t.slice(openIdx + 1, closeIdx);
            if (/'c\b/.test(body) || /'c\b/.test(m[2] || "") || /\bwhere\b/.test(ret)) continue;
            const paramC = (params.match(/'c\b/g) || []).length;
            const retC = (ret.match(/'c\b/g) || []).length;
            const elideNoRet = retC === 0 && paramC === 1;
            const elideWithRet = retC === 1 && paramC === 1 && !/&/.test(params) && !/'_\b/.test(params);
            if (elideNoRet || elideWithRet) {
                const newGen = m[2] ? `<${m[2].replace(/^,\s*/, "")}>` : "";
                const newParams = params.replace(/'c\b/, "'_");
                const newRet = ret.replace(/'c\b/, "'_");
                t = t.slice(0, m.index) + `${m[1]}${newGen}${newParams}${newRet}{` + t.slice(openIdx + 1);
            }
        }
        // 2. Elidable `impl<'c[, ...]> head { body }`
        for (const m of [...t.matchAll(/^([ \t]*(?:unsafe\s+)?impl)<'c(,\s*[^>{]*)?>([^{]*)\{/gm)].reverse()) {
            const openIdx = m.index + m[0].length - 1;
            const closeIdx = matchBlock(t, openIdx);
            if (closeIdx < 0) continue;
            const head = m[3];
            const body = t.slice(openIdx + 1, closeIdx);
            const headMatches = head.match(/'c\b/g) || [];
            if (!/'c\b/.test(body) && !/'c\b/.test(m[2] || "") && headMatches.length === 1 && !/\bwhere\b/.test(head)) {
                const newGen = m[2] ? `<${m[2].replace(/^,\s*/, "")}>` : "";
                const newHead = head.replace(/'c\b/, "'_");
                t = t.slice(0, m.index) + `${m[1]}${newGen}${newHead}{` + t.slice(openIdx + 1);
            }
        }
    }
    // The checker's context: a field of the checker.
    t = t.replace(/^(pub struct CheckerIn<'c> \{\n)/m, "$1    pub(crate) cx: ExclusiveCx<'c>,\n");
    t = t.replace(/\u0002(\d+)\u0002/g, (m, i) => ctors[Number(i)]);
    if (path.basename(f) === "lib.rs" && path.dirname(f) === path.resolve(srcDir) || f === path.join(srcDir, "lib.rs"))
        t += "\n// The branded names the checker uses (tools/codemod/brand-checker.mjs).\npub(crate) use tsrs_core::{\n    ExclusiveCx, OptionThinSliceCellIn, PSliceCellIn, Ptr, ThinSliceCellIn,\n    packed::{PEitherIn, RefEitherIn},\n    sharedgraph::OvOptionThinSliceCellIn,\n};\n";
    if (!/^use (?:crate|tsrs_core)::\*;/m.test(t) && path.basename(f) !== "lib.rs") {
        const need = ["AllocCx", "ExclusiveCx", "Ptr"].filter((n) => new RegExp(`\\b${n}\\b`).test(t));
        if (need.length) t = t.replace(/^use /m, `use tsrs_core::{${need.join(", ")}};\nuse `);
    }
    t = unhide(t, store);
    // What the script leaves for hand edits: allocations with no checker context in scope, scratch and recycled ones.
    for (const m of t.matchAll(/(?<![.\w])(?:tsrs_core::)?(P::new_scratch|P::new_recycled|P::new_in|alloc_slice_scratch|alloc_vec_scratch|alloc_str_scratch|alloc_slice_recycled)\(/g)) bump(stats.allocsLeft, m[1]);
    if (t !== original[f]) {
        stats.files++;
        fs.writeFileSync(f, t);
    }
}
const report = { linkStats, storeFields: storeFields.size, seeds, branded: [...branded].sort(), brandedCount: branded.size, typesDefinedInCrate: defs.size, ...stats };
fs.writeFileSync(reportPath, JSON.stringify(report, null, 1));
console.log(JSON.stringify({ ...report, branded: undefined, seeds: undefined }));
