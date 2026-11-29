# Safety lab (run-20261129, lane safety-lab)

A bake-off of root memory-model designs on a vertical slice of tsrs types. **Not part of the tsrs workspace and never
merged into the integration branch**: `lab/Cargo.toml` is its own workspace, so its copies of unsafe do not count in
anyone's score.

- `common`: the slice's enums, workload shapes and sizes, the binary driver (no unsafe).
- `arm0`: today's core, the control: `tsrs_core` itself as a path dependency (verbatim by construction), with the
  slice's definitions copied from tsrs_ast and the checker (header word, `arena_neighbor` payloads, `FrozenCell`
  symbol table, free-list recycling).
- `armc`: design C (honest leak): `P::get -> &'static T`, typed header (L1), relaxed atomics on shared fields (L5),
  cell-reset recycling (L3), regions freed only by `unsafe fn`.
- `arma`: design A (session lifetime), the hybrid the parent asked for: `Ptr<'a, T>`, `Cx<'static>` for the immortal
  thread arena, branded regions and scratch for reclaimable storage.
- `armd`: D-lite (total stores).

Kernels (all arms, same shapes and checksums): K0 build only (base for K2), K1 build, K2 read, K3 instantiate,
K4 lifecycle. `LAB_THREADS`, `LAB_SMALL` (Miri size).

On a box: `cargo build --release && node tools/measure.mjs 5 armc,arma K0,K1,K2,K3,K4 1`.
