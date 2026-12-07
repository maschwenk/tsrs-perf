# perf-cond-discriminant: decide discriminant-mismatched conditional types without inference (2026-12-07)

Fast preset only, byte-identical output. Implementation: `crates/tsrs_checker/src/conddisc.rs`, hooked into
`get_conditional_type_worker` (checker_12.rs). Switch: `TSRS_COND_DISCRIMINANT` (docs/DEBUGGING.md).

## The pattern

Effect's RPC layer (effect 4.0.1, `dist/rpc/RpcGroup.d.ts` and `Rpc.d.ts`) computes, for every RPC group, the
services its handlers need:

```ts
type HandlersServices<Rpcs extends Rpc.Any, Handlers> = keyof Handlers extends infer K
  ? K extends keyof Handlers & string ? HandlerServices<Rpcs, K, Handlers[K]> : never : never;
// HandlerServices<Rpcs, K, Handler> uses Rpc.IsStream<Rpcs, K>, Rpc.ExcludeProvides<_R, Rpcs, K> and
// Rpc.ExtractRequires<Rpcs, K>, which are distributive conditionals of this shape:
type ExtractRequires<R extends Any, Tag extends string> =
  R extends Rpc<Tag, infer _Payload, infer _Success, infer _Error, infer _Middleware, infer _Requires> ? _Requires : never;
```

`R` distributes over the group's union of `Rpc<"tag", ...>` references and `Tag` is one handler's key, so each
conditional is evaluated once per (RPC, handler key) pair. t3code's server has 178 RPCs: 31,684 pairs per conditional, and all but 27 are
false because the tags differ. Counted with `TSRS_COND_DISCRIMINANT_STATS=1` on t3code-server: 95,750 conditionals
decided single-threaded, 190,378 over the 16 checkers of a `--fast` run (each checker evaluates the RPC groups its
files reach).

Each false evaluation still runs the full `getConditionalType` path: an inference context for the six `infer`
parameters, `inferTypes` from `R` to the extends type, instantiation of the extends type with the inferences (a new
`Rpc<"b", P_R, ...>` reference per pair), the permissive instantiations of both sides, and
`isTypeAssignableTo`, which ends in `relateVariances` and fails at the tag position.

## The change

Before inference, `conditional_discriminant_false` recognizes the case where the result is decided whatever the
inferences are:

1. the check type and the extends type are references to the same generic interface or class (not a tuple, no alias
   on the extends type, neither a variance marker type);
2. the target's variances are measured (not empty), and none allows a structural fallback (no `Unmeasurable` or
   `Unreliable`);
3. at some position whose variance is not `Independent`, both arguments are plain string literal types (not enum
   literals) with different regular types;
4. no `void` can reach a covariant position of the instantiated extends type (`hasCovariantVoidArgument` would
   otherwise allow a structural comparison): no source argument is `void`; no `infer` parameter's constraint may be
   `void`; every extends argument is either free of type variables (and not `void` at a covariant position), an
   `infer` parameter of this conditional, or a non-tuple reference whose arguments are such parameters or free of
   type variables.

Under those conditions the full path's permissive instantiations keep both references with the same target and the
two literals unchanged, `structuredTypeRelatedTo` takes the variance path, the literal pair is unrelated in either
direction, and `relateVariances` returns false without a structural fallback. So the full path reaches the
"definitely false" branch; the shortcut takes it directly. It is not used for deferred check types, constraint
evaluations or tuple checks.

What the shortcut skips never reaches output: the inference context, the instantiated extends type and its
permissive instantiation, and relation-cache entries for pairs only this evaluation creates. Later types get smaller
ids, in the same relative order. The skipped instantiations no longer count towards the 5M TS2589 budget, which the
fast preset already accepts for three other shortcuts (docs/USAGE.md), so it is off under Go-compatible history.

`TSRS_COND_DISCRIMINANT=shadow` takes the full path every time and panics if a conditional the shortcut would decide
is not definitely false. On t3code-server it confirmed all 190,378.

## Measurements

Release builds (`build.sh release`) of base 3b58c21e5 and this change (bf6cb472c, "change" below) on one
m8g.4xlarge (16 vCPU), arms rotating, 30 paired rounds in two runs of 15; ratio = median of per-round ratios, interval
from sign-test order statistics.

| project, `--fast` | base wall | change wall | wall ratio | CPU ratio |
| --- | --- | --- | --- | --- |
| t3code-server | 1.56 s | 1.21 s | 0.774 (0.771..0.779) | 0.927 (0.921..0.933) |
| opencode-core | 1.69 s | 1.68 s | 0.991 (0.983..1.000) | 0.986 (0.983..0.994) |

The shortcut never fires on opencode-core (0 decided), so its 1% there is a code-layout difference between the two
builds, not this change.

`binCli.ts` (the file that finishes last on t3code-server at 16 checkers): 1.272 s median per-file time in base,
0.921 s with the change (9 runs each, `TSRS_FILE_TIMES`).

Single-threaded instructions (ab-count, 22 catalog projects): t3code-server `--fast` 0.911 (-8.9%). Other projects
`--fast`: +0.00..+0.17% (geomean of all 22: 0.996); default mode, where the shortcut is off: geomean 1.00014. The
count's own noise is ±0.01% per project (base against a copy of itself), so the small increases are real: the
check runs for every conditional type the fast preset evaluates, and the hook changes code generation around it.

Gates: the 22 catalog projects give byte-identical output at `--checkers 1`, default (4 checkers) and `--fast` (16
checkers), plain and with `=shadow`; the conformance suite and the tsrs_cli integration tests give the same result
as base in Go history (14077 passes; plain, where the shortcut is off, and with `=shadow`, which forces the check on)
and in canonical history at 4 checkers, where it is on (14066 passes).
