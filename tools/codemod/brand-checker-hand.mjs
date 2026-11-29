// Hand fixes after the branding codemod (tools/codemod/brand-checker.mjs): the few places where a rule would be
// longer than the fix. Each fix names what it replaces; a fix that no longer applies (newer upstream code) fails
// loudly so it can be redone by hand. Usage: node brand-checker-hand.mjs <crates/tsrs_checker/src>
import fs from "node:fs";
import path from "node:path";

const src = process.argv[2];
const fixes = [
    // A type comparer is allocated like any closure the checker keeps: in the current target (P::new's arena),
    // for the checker's lifetime (core `alloc` is for 'static values only).
    ["types.rs", /(fn type_comparer<'c>\([\s\S]*?\)\s*->\s*TypeComparerIn<'c>\s*\{\s*)alloc\(f\)/, "$1Ptr::new_current(f).get()"],
    // A scope guard that captures the node builder lives as long as the builder.
    ["nodebuilderimpl_2.rs", /struct Defer\(Box<dyn FnMut\(\)>\);/, "struct Defer<'c>(Box<dyn FnMut() + 'c>);"],
    ["nodebuilderimpl_2.rs", /impl Drop for Defer \{/, "impl Drop for Defer<'_> {"],
    // A parameter list read from branded signatures.
    ["nodecopy.rs", /let mut params: &'static \[P<Symbol>\] = &\[\];/, "let mut params: &'c [P<Symbol>] = &[];"],
];
let failed = 0;
for (const [file, from, to] of fixes) {
    const f = path.join(src, file);
    const t = fs.readFileSync(f, "utf8");
    if (!from.test(t)) { console.error(`hand fix no longer applies: ${file}: ${from}`); failed++; continue; }
    fs.writeFileSync(f, t.replace(from, to));
}
console.log(`${fixes.length - failed} of ${fixes.length} hand fixes applied`);
process.exit(failed ? 1 : 0);
