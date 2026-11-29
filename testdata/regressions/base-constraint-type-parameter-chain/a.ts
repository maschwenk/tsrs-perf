// Checked first: relating the arrow function to `typeof victim` resolves the base constraint of b.ts's ten-level chain
// `T["a"]...` from the top. Every level carries T's identity, so ten levels down Go's identity rule cuts T itself and
// caches no constraint for it, and b.ts then reports TS2339 on `x.b` (tsgo at 1, 2 and 4 checkers; not at 3, 8 or 16).
// Under --fast a type parameter is not cut by that rule, so neither order reports anything
// (notes/determinism-limit-events.md, notes/determinism-base-constraint-depth.md).
const f: typeof victim = <U extends Box>(x: U, y: { b: string }) => x.b;
