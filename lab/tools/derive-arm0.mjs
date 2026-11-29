// Derives arm 0's kernels from arm C's: the K1/K2 text is shared (only the core's spelling differs), the checker
// (K3) and the lifecycle (K4) are arm 0's own (arm0/*.rs.part). Run: node lab/tools/derive-arm0.mjs
import fs from "node:fs";
import path from "node:path";

const lab = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const src = fs.readFileSync(path.join(lab, "armc/src/kernels.rs"), "utf8");
const cut = (a, b) => {
    const i = src.indexOf(a);
    const j = src.indexOf(b);
    if (i < 0 || j < 0) throw new Error("section");
    return [src.slice(0, i), src.slice(j)];
};
let [head] = cut("pub struct Checker {", "pub fn k3_instantiate");
const k3fn = src.slice(src.indexOf("pub fn k3_instantiate"), src.indexOf("// ---- K4"));
const run = src.slice(src.indexOf("pub fn run"));
const reps = [
    ["//! K1-K4 for arm C.", "//! K1-K4 for arm 0 (derived from arm C's by lab/tools/derive-arm0.mjs)."],
    ["use crate::mem::{P, Region, with_scratch};", "use tsrs_core::arena::Region;\nuse tsrs_core::{OwnedCell, P, ThinSlice};"],
    ["flags: 0.into(),\n                    check_flags_and_kind: 0.into(),\n                    id: 0.into(),", "flags: OwnedCell::new(0),\n                    check_flags_and_kind: OwnedCell::new(0),\n                    id: 0.into(),"],
    ["declaration: crate::mem::AtomicP::none(),", "declaration: OwnedCell::new(None),"],
    ["s.flags.store(symbol_flags::VARIABLE, std::sync::atomic::Ordering::Relaxed);", "s.flags.set(symbol_flags::VARIABLE);"],
    ["s.flags.fetch_or(symbol_flags::REFERENCED, std::sync::atomic::Ordering::Relaxed);", "s.flags.set(s.flags.get() | symbol_flags::REFERENCED);"],
    ["s.flags.load(std::sync::atomic::Ordering::Relaxed)", "s.flags.get()"],
];
for (const [a, b] of reps) {
    if (!head.includes(a)) throw new Error("missing: " + a);
    head = head.split(a).join(b);
}
const out = head + fs.readFileSync(path.join(lab, "arm0/checker.rs.part"), "utf8") + "\n" + k3fn +
    fs.readFileSync(path.join(lab, "arm0/k4.rs.part"), "utf8") + run;
fs.writeFileSync(path.join(lab, "arm0/src/kernels.rs"), out);
console.log("wrote arm0/src/kernels.rs");
