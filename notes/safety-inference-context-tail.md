# safety-inference-context-tail: two unsafe blocks in the inference context removed

Result: two unsafe blocks in the checker's inference context are gone at no cost, measured against the commit this
started from. The scorer's count of unsafe sites outside the operating-system layer goes from 356 to 354.
Single-threaded instructions changed by +0.001% on t3code-server, +0.009% on mikro-orm and -0.016% on webpack
(median of three alternating pairs on one m8g.4xlarge server). Output was byte-identical on all three. This is the
part of the 2026-11-29 safe-recycling work that does not depend on the recycling pool, which an independent review
found unsound (notes on that branch).

## What changed

- The inference context kept its rare-fields tail handle and its "a mapper escaped" bit packed into one machine
  word, decoded with an unsafe bit-to-handle conversion. They are now an ordinary optional handle and a separate
  boolean. With compressed pointers the struct stays 48 bytes. Plain 64-bit builds go from 64 to 72 bytes, and
  32-bit builds go from 36 to 40.
- Turning `&self` back into the context's handle used the unchecked `P::from_arena`. The method now takes a
  `&'static self` and uses `P::from_static`, which checks the arena range in compressed mode. Callers write
  `n.get().mapper()` instead of `n.mapper()`, because dereferencing a handle yields a reference tied to the local.
- A regression case for the type that crashed builds that abort on panic (notes/fix-arena-recycle-uaf.md):
  `testdata/regressions/recycled-mapper-tail-recursion`. Its expected output comes from the starting commit; it was
  not regenerated with tsgo.

## Checks

The conformance suite (debug test runner) gives 13,699 of 13,700 error baselines passing in both the Go and the
canonical histories, with no failures. The remaining case, `compiler/intersectionConstructorReductionCrash`, hit
the 120-second timeout in the debug build. It passes with a longer timeout on both this change (322 s) and the
starting commit (326 s), so it is a slow test, not a regression. Clippy with warnings denied, formatting, the source
lint, the core and checker integration tests and all regression cases pass. Fourslash was left to the scorer.

## Not included, and why

The reviewer also credited 14 sites in the old free-list allocator as direct. They can only go away together with
a replacement for recycling: without one, every recycling site would just stop recycling, a free turned into a leak
that the campaign's rules do not count as safety. They stay with the pool work.

References: branch hill-climb/safety-recycle-direct-1129; base 6fdd5f14; review m_j536835b4#m_72gjqgbnp.
