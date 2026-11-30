// Pass 0 of the branding codemod: the checker's own link stores (links.rs) become lifetime-generic, like the core's
// containers in step 1. `XStore<K, V>` -> `XStoreIn<'c, K, V>` (with `type XStore<K, V> = XStoreIn<'static, K, V>`),
// `'static` bounds and references -> `'c`, and the allocating paths take the checker's context: `get(key)` ->
// `get_in(cx, key)`, `create(key)` -> `create(cx, key)`, value chunks and value arrays through `cx`. Allocations that
// hold no value (`IdGroup`, its dense table) stay on `P::new` (the process-lifetime arena, as before).
// Exported for brand-checker.mjs; also runnable alone: node links-pass.mjs <links.rs>
import fs from "node:fs";

export const STORES = ["SymbolArenaLinkStore", "NodeValueLinkStore", "KeyedLinkStore", "NodeLinkStore", "InlineIdStore",
    "IdLinkStore", "LinkStore"];

export function linksPass(t, stats = {}) {
    const alt = STORES.join("|");
    const n = (k) => { stats[k] = (stats[k] || 0) + 1; };
    // Definitions, with the old name as an alias after the item.
    t = t.replace(new RegExp(`^pub struct (${alt})<((?:K: 'static, )?V: 'static)> \\{`, "gm"), (m, name, gen) => {
        n("linkDefs");
        return `pub struct ${name}In<'c, ${gen.replace(/'static/g, "'c")}> {\u0005${name}<${gen.replace(/: 'static/g, "")}>\u0005`;
    });
    t = t.replace(/\{\u0005(\w+)<([^>]*)>\u0005([\s\S]*?\n)\}\n/g, (m, name, params, body) =>
        `{${body}}\npub type ${name}<${params}> = ${name}In<'static, ${params}>;\n`);
    // impl headers: `impl<.. 'static> (Trait for )?Store<..>` -> `impl<'c, .. 'c> (Trait for )?StoreIn<'c, ..>`.
    t = t.replace(new RegExp(`^impl<([^>]*)> ((?:\\w+ for )?)(${alt})<([^>]*)> \\{`, "gm"), (m, gen, tr, name, args) => {
        n("linkImpls");
        return `impl<'c, ${gen.replace(/'static/g, "'c")}> ${tr}${name}In<'c, ${args}> {`;
    });
    // Types inside the file.
    t = t.replace(/\bP<K>/g, "Ptr<'c, K>").replace(/\bP<V>/g, "Ptr<'c, V>");
    // Local type aliases over `V` (a group or block of values or of handles): a handle to one is a handle into the
    // checker's arena, and an alias that names `'c` declares it.
    t = t.replace(/\bP<(\w+)<V>>/g, (m, name) => (/^type /m.test(t) && new RegExp(`^type ${name}<V>`, "m").test(t) ? `Ptr<'c, ${name}<V>>` : m));
    for (let changed = true; changed;) {
        changed = false;
        for (const m of [...t.matchAll(/^type (\w+)<V> = ([^;]*);/gm)]) {
            if (!/'c\b/.test(m[2])) continue;
            t = t.replace(m[0], `type ${m[1]}<'c, V> = ${m[2]};`).replace(new RegExp(`\\b${m[1]}<V>`, "g"), `${m[1]}<'c, V>`);
            changed = true;
        }
    }
    t = t.replace(/\bPChunk<V, /g, "PChunkIn<'c, V, ");
    t = t.replace(new RegExp(`&'static (${alt})<`, "g"), "&'c $1In<'c, ");
    t = t.replace(/&'static V\b/g, "&'c V").replace(/&'static \[V\]/g, "&'c [V]");
    t = t.replace(/fn fork\(&'static self\)/g, "fn fork(&'c self)");
    t = t.replace(/^fn keyed_at<V>\(chunks: &\[PChunkIn<'c, V, /m, "fn keyed_at<'c, V>(chunks: &[PChunkIn<'c, V, ");
    // Stores inside stores.
    t = t.replace(new RegExp(`(:\\s*)(${alt})<V>`, "g"), "$1$2In<'c, V>");
    // Struct literals of the stores infer their lifetime.
    t = t.replace(new RegExp(`\\b(${alt}) \\{`, "g"), "$1In {");
    t = t.replace(new RegExp(`\\b(${alt})::default\\(\\)`, "g"), "$1In::default()");
    // Private helper structs inside links.rs (e.g. `NodeValues<V: 'static>`).
    t = t.replace(/^struct (NodeValues)<(V: 'static)> \{/gm, "struct $1In<'c, V: 'c> {");
    t = t.replace(/^impl<V: 'static> (NodeValues)<V> \{/gm, "impl<'c, V: 'c> $1In<'c, V> {");
    t = t.replace(/\bNodeValues<V>/g, "NodeValuesIn<'c, V>");
    t = t.replace(/\bNodeValues \{/g, "NodeValuesIn {");
    t = t.replace(/&'static NodeValuesIn<'c, V>/g, "&'c NodeValuesIn<'c, V>");
    // Allocating paths take the context.
    t = t.replace(/pub fn get\(&mut self, /g, () => { n("linkGets"); return "pub fn get_in(&mut self, cx: impl AllocCx<'c>, "; });
    t = t.replace(/fn create\(&mut self, /g, "fn create(&mut self, cx: impl AllocCx<'c>, ");
    t = t.replace(/self\.create\(/g, "self.create(cx, ");
    t = t.replace(/self\.(block_store|ordinary_store)\.get\(/g, "self.$1.get_in(cx, ");
    t = t.replace(/PChunk::new_default\(\)/g, () => { n("linkAllocs"); return "PChunkIn::new_default_in(cx)"; });
    t = t.replace(/P::new\(V::default\(\)\)/g, () => { n("linkAllocs"); return "cx.alloc(V::default())"; });
    t = t.replace(/P::new\(std::array::from_fn\(/g, () => { n("linkAllocs"); return "cx.alloc(std::array::from_fn("; });
    if (!/\bAllocCx\b/.test(t.split("\n").slice(0, 5).join("\n"))) t = t.replace(/^use tsrs_core::\{PChunk, PKey\};/m, "use tsrs_core::{AllocCx, PChunkIn, PKey};");
    return t;
}

if (process.argv[1]?.endsWith("links-pass.mjs") && process.argv[2]) {
    const f = process.argv[2];
    const stats = {};
    fs.writeFileSync(f, linksPass(fs.readFileSync(f, "utf8"), stats));
    console.log(stats);
}

// The checker's other containers with `'static` bounds (a lazily allocated table): the same treatment without the
// link-specific allocation rules. Their allocations are already `Ptr::new_current`/`Ptr::new_in` (the main pass),
// which keep today's arena.
export const CONTAINER_TYPES = ["GoPackedMap", "LazyVec", "GoMap", "Based"];

export function containerPass(t, stats = {}) {
    const alt = CONTAINER_TYPES.join("|");
    const n = (k) => { stats[k] = (stats[k] || 0) + 1; };
    // Definitions (tuple or braced), with the old name as an alias after the item.
    t = t.replace(new RegExp(`^pub struct (${alt})<((?:[^>{(]|\\(\\))*'static(?:[^>{(]|\\(\\))*)>\\s*([({])`, "gm"), (m, name, gen, open) => {
        n("containerDefs");
        const params = gen.split(",").map((p) => p.trim()).filter(Boolean);
        const names = params.map((p) => p.split(/[:=\s]/)[0] + (/=/.test(p) ? ` =${p.split("=")[1]}` : ""));
        return `pub struct ${name}In<'c, ${gen.replace(/'static/g, "'c")}>${open}\u0005${name}<${names.join(", ")}>|${params.map((p) => p.split(/[:=\s]/)[0]).join(", ")}\u0005`;
    });
    // A one-line tuple struct ends on its line; a braced or multi-line one at the first line that closes it.
    t = t.replace(/\(\u0005(\w+)<([^>]*)>\|([^\u0005]*)\u0005([^\n]*)\);\n/g, (m, name, lhs, rhs, body) =>
        `(${body.replace(/\bP</g, "Ptr<'c, ")});\npub type ${name}<${lhs}> = ${name}In<'static, ${rhs}>;\n`);
    t = t.replace(/([({])\u0005(\w+)<([^>]*)>\|([^\u0005]*)\u0005([\s\S]*?\n)([)}];?)\n/g, (m, open, name, lhs, rhs, body, close) =>
        `${open}${body.replace(/\bP</g, "Ptr<'c, ").replace(/&'static /g, "&'c ")}${close}\npub type ${name}<${lhs}> = ${name}In<'static, ${rhs}>;\n`);
    // impl blocks of these types: header bounds and handles inside the block.
    const re = new RegExp(`^impl<([^>{]*)> ((?:[\\w:]+(?:<[^>{]*>)? for )?)(${alt})<([^{]*)> \\{\\n`, "gm");
    let out = "", last = 0;
    for (const m of t.matchAll(re)) {
        let depth = 1, j = m.index + m[0].length;
        for (; j < t.length && depth > 0; j++) { if (t[j] === "{") depth++; else if (t[j] === "}") depth--; }
        const body = t.slice(m.index + m[0].length, j).replace(/\bP</g, "Ptr<'c, ").replace(/&'static /g, "&'c ")
            .replace(new RegExp(`\\b(${alt}) \\{`, "g"), "$1In {").replace(new RegExp(`\\b(${alt})\\(`, "g"), "$1In(");
        out += t.slice(last, m.index) + `impl<'c, ${m[1].replace(/'static/g, "'c")}> ${m[2]}${m[3]}In<'c, ${m[4]}> {\n` + body;
        last = j;
        n("containerImpls");
    }
    t = out + t.slice(last);
    // impls without generics of their own (`impl Based<PackedMap<K, V>>` has them; `impl Foo for GoMap<A, B>` may not).
    t = t.replace(new RegExp(`^impl ((?:[\\w:]+ for )?)(${alt})<`, "gm"), (m, tr, name) => { n("containerImpls"); return `impl<'c> ${tr}${name}In<'c, `; });
    return t;
}
