# Packed words and the typed node header in `tsrs_core::packed` (hill-climb run 2026-11-29, lane safety-packed)

Layers L1 and L2 of the memory-model design (forum `m_hspxbzttp#m_bkknxkvv6`, section 2): store the node header's
kind and data tag as enums, and move the tagged-word decodes and header/payload casts at their points of use into a
few generic core types whose fields are private and which are built only from real values. Zero-cost safe decoding
comes from storing the enum as an enum, never from a check (the checked decode measured +4.7% instructions on webpack,
notes/unsafe-audit.md).

Revision: branch `hill-climb/safety-packed-1129` on the fork, from the integration tip `6fdd5f14` (baseline
`a43e95ed` plus upstream #1131). Box: one m8g.4xlarge (Graviton4), both arms on the same box, alternating.

## What changed

| piece | before | after |
| --- | --- | --- |
| node header | one `u64`: parent (45 bits), kind (9), tag (8), rare and trailing-comma bits; kind and tag read by `transmute` | `LinkHeader<Node, Kind, NodeDataTag>`: with compressed handles `FieldHeader`, four fields (`Kind`, `NodeDataTag`, a flag byte, a 4-byte parent), `repr(C)` at offset 0 of `Node` with the kind first; with plain pointers `WordHeader`, today's word |
| node, type and symbol allocations | `P::new(NodeAlloc { .. }).cast::<Node>()` at nine sites | `Headed::alloc(scratch, head, data) -> P<H>`: one cast in core |
| `Type.symbol`/`alias` word | `u64` with bit 63 for the record; two `P::unpack` | `PEither<Symbol, TypeSymbolAlias>` |
| symbol-table entries | `u64`: symbol in 45 bits, proxy flag and key print above; `P::unpack` | `PWord<Symbol>`: the handle plus 19 caller bits |
| union/intersection rare tails | address word with the kind in bit 0, cast from the shared prefix to `UnionRare`/`IntersectionRare` at four sites | `RefEither<UnionRare, IntersectionRare>`: the variant kept while empty; the shared prefix is a field |
| `ValueSymbolLinks` | `Option<P<()>>` plus a `usize` whose low bits name the mode; ten sites erase and restore types | `Cell<LinksWords>`, an enum of the three modes: no unsafe, still 16 bytes with compressed handles |
| Miri | only the plain-pointer arena tests | a Miri test base in `reserve.rs` (`if cfg!(miri)` branches, no new unsafe), so Miri runs the compressed handles the shipped build uses |

## The core sites and their invariants

Every site states its invariant at the site. All are in `crates/tsrs_core/src/packed.rs`. No private helper carries a
precondition: each `unsafe` sits in the method that owns the private field it reads.

| site | invariant | how the constructors establish it |
| --- | --- | --- |
| `Headed::head_of` (`P<Headed<H, T>>` to `P<H>`) | `Headed` is `repr(C)` with `head` first | layout; holds for every `H`, `T` |
| `PEither::get` (one block per variant) | the low `PACK_BITS` bits are 0 or `P::pack` of a live handle of the type bit 63 names | only `a(Option<P<A>>)` and `b(P<B>)` write the word; fields private |
| `PWord::ptr` | the low bits are `P::pack` of a live `P<T>` | only `new(P<T>, hi)` writes the word |
| `RefEither::get` (one block per variant) | a nonzero address was exposed from a `&'static T` of the variant's type | only `a(Option<&'static A>)` and `b(Option<&'static B>)`; both types at least 2-aligned (compile-time check) |
| `WordHeader::link` (plain pointers) | as `PWord`, for an optional link | only `set_link(Option<P<T>>)` writes those bits |
| `WordHeader::k`, `WordHeader::d` (plain pointers) | the bits hold `PackEnum::to_bits` of a `K` (a `D`) | only `WordHeader::new(k, d, _)` writes them; `PackEnum`'s contract makes it a discriminant |
| `unsafe trait PackEnum` (two impls in `ast.rs`: `Kind`, `NodeDataTag`) | fieldless enum of 1 or 2 bytes, `to_bits` is the discriminant, below `2^BITS` | `repr(i16)` / `repr(u8)`, asserted ranges |

"Live" is the arena's global contract (design C): arena values are never moved, and a freed region's handles are not
used afterwards. These types add no new liveness claim; they remove the per-use "this word was written by our
constructor" arguments. `PEither` and `PWord` also check at compile time that a plain-pointer `P::pack` target is
8-aligned (it panicked at run time before).

## Ledger: each removed site, its obligation, and what discharges it now

Scorer count (lexical, `unsafe.mjs`), integration tip `6fdd5f14` 356 → 338 non-boundary: 30 sites removed at points of
use, 12 added (10 in `packed.rs`, 2 `PackEnum` impls). Each new block covers one obligation; none is wider than the
blocks it replaces.

| removed site | obligation it carried | discharged by |
| --- | --- | --- |
| `NodeHeaderWord::kind` (ast.rs) | the 9 bits hold a valid `Kind` discriminant | compressed: none left, `kind` is a `Kind` field (`FieldHeader`). Plain pointers: `WordHeader::k`, one block, same obligation, established by `new` (only writer) and `PackEnum` |
| `NodeHeaderWord::data_tag` | the 8 bits hold a valid `NodeDataTag` | as above (`FieldHeader::d` / `WordHeader::d`) |
| `NodeHeaderWord::parent` | the low bits are `pack` of a live `P<Node>` or 0 | compressed: none, an `OwnedCell<Option<P<Node>>>` field. Plain pointers: `WordHeader::link`, written only by `set_link(Option<P<T>>)` |
| `new_node_plain`, `new_node_hooked`, `new_node_scratch`, `new_node_with_rare_{plain,hooked,scratch}` (6) | `NodeAlloc` is `repr(C)` with the header first, so `P<NodeAlloc>` is a `P<Node>` | `Headed::head_of`, once, for every `Headed<H, T>` (layout fact, no caller input) |
| `Symbol::alloc` (symbol.rs) | same, for `SymbolWithData` | `Headed::head_of` |
| `Type::alloc` (types.rs) | same, for `TypeAlloc` | `Headed::head_of` |
| `SymbolMapEntry::stored` | the low 45 bits are `pack` of a live `P<Symbol>` | `PWord::ptr`; the word is built only by `PWord::new(P<T>, hi)` |
| `TypeSymbolWord::record` | with bit 63 set, the low bits are a live `P<TypeSymbolAlias>` | `PEither::get`, B branch; bit 63 set only by `PEither::b(P<B>)` |
| `TypeSymbolWord::symbol` | with bit 63 clear, 0 or a live `P<Symbol>` | `PEither::get`, A branch; written only by `PEither::a(Option<P<A>>)` |
| `UnionOrIntersectionType::rare` | a nonzero address (kind bit masked) is the tail `rare_for_write` allocated | `RefEither::get` (one block per variant); the word is built only from `&'static UnionRare` / `&'static IntersectionRare` |
| `UnionOrIntersectionType::rare_for_write` | the just-allocated tail starts with the shared part (`repr(C)`) | none left: the shared part is now reached as a field (`&r.shared`), no cast |
| `UnionType::union_rare`, `union_rare_for_write` | a union's tail is a `UnionRare` (kind bit clear) | `RefEither::get`, A branch; the variant is stored with the reference, not inferred |
| `IntersectionType::intersection_rare`, `intersection_rare_for_write` | an intersection's tail is an `IntersectionRare` | `RefEither::get`, B branch |
| `erase` (types.rs) | a `P<()>` view of any `P<T>` | none left: `ValueSymbolLinks` stores typed handles in an enum (`LinksWords`) |
| `restore` (fn + block), `restore_bits` (fn + block) | the erased word was a `P<T>` of the type the mode names | none left: the enum variant is the mode, each field is typed |
| `ValueSymbolLinks::tail`, `target`, `mapper`, `containing_type`, `name_type` | in mode M, `first`/`second` hold a handle of the type M names | none left: `match` on `LinksWords` (safe Rust) |

Added sites and the obligation each one states: `Headed::head_of` (layout), `PEither::get` ×2 (one per variant),
`PWord::ptr`, `RefEither::get` ×2 (one per variant), `WordHeader::link`, `WordHeader::k`, `WordHeader::d`, the
`unsafe trait PackEnum` declaration, and its two impls for `Kind` and `NodeDataTag` (ast.rs). The last six serve
only the plain-pointer (Windows) header; the shipped compressed header uses none of them.

On the parent's ruling about `&'static` for reclaimable storage: these types add no `&'static` view of anything.
`RefEither` hands back exactly the `&'static` reference it was built from, `PEither`/`PWord` the `P` they were built
from, and `Headed::alloc` returns the same `P` that `P::new` would. Whatever liveness argument those inputs need
(arena values in freed regions included) is unchanged and belongs to the owner and lifetime lanes.

## Results

Paired on one m8g.4xlarge against the integration tip `6fdd5f14`, alternating, release profile as committed,
`--noEmit --incremental false`, cold. Output bytes and exit codes identical to the tip in every run.

| commit | pairs | single-threaded `instructions:u` (webpack / typeorm / t3code-server) | geomean | default mode | peak RSS |
| --- | --- | --- | --- | --- | --- |
| `79baad14` L1 only (typed header, Rust's field order) | 3 | −1.30% / −1.51% / −0.76% | 0.9881 | −1.10% | ±1% |
| `74eb2592` L1+L2, header pinned at offset 0 | 5 | −1.35% / −1.56% / −0.79% | 0.9877 | −1.11% | −0.4..+0.7% |
| `a9a8d33a` final (one block per obligation) | 3 | −1.34% / −1.55% / −0.78% | 0.9878 | −1.10% | −0.3..+0.3% |

The design expected −0.1..−0.5% from the typed header; the measured gain is larger (the parent climbs and kind
dispatch of the binder and checker run on every node). `set_parent` loses its read-modify-write of the whole word.

Accessor disassembly (aarch64, probes compiled into `tsrs_checker` with the release settings, `#[inline(never)]`,
box only):

| accessor | tip | final |
| --- | --- | --- |
| `P::get` (node), `Type::symbol`, `Type::alias` | 3 / 7 / 9 | identical |
| `Node::kind` | 4 (`mov, ldr, ubfx, ret`) | 4 (`ubfiz, mov, ldrh, ret`) |
| `Node::set_parent` | 7 | 5 |
| `parent().kind()`, `SymbolTable::get`, identifier text, union/intersection rare accessors | 9 / 28 / 58 / 7 | same lengths |
| `Node::data_tag`, `Node::parent`, trailing-comma flag, as leaf functions | 4 / 4 / 4 | 5 / 5 / 6 |

The last row: a field at a nonzero offset makes LLVM materialize `base + offset` with a second `movk` when the
accessor stands alone. Where the node's address is shared, the offset folds into the load (`parent().kind()` is 9 =
9), and the whole-program count falls. `kind` sits at offset 0, so it pays nothing even standalone.

Correctness: conformance 13,700/13,700 in both histories; 86/86 regression fixtures; workspace clippy with warnings
denied, both pointer modes; the wasm check; `tools/lint/source.mjs`. Miri (Stacked Borrows and Tree Borrows) with
compressed handles on the new test base: `packed_test` 4/4, `node_header_test` 3/3, two symbol-table tests, and the
existing `arena_test` 10/10 (2 ignored as in CI). None of these had run on compressed handles before. Pack/unpack
proofs are exhaustive tests, not Kani: every high-bit pattern of `PWord` on one handle, every `Kind` with six tags
and both flags through both header forms.

`EntryVec` → `Vec` (side branch `hill-climb/safety-packed-entryvec-1129`, `c3c4c154`): −9 sites, instructions
unchanged (geomean 0.9875 vs the tip), peak RSS +0.3..+0.7% vs the tip (+0.4..+0.8% vs this lane on t3code-server,
noisy at 3 pairs). Not on the lane branch; Max's call.

## What could not be removed, and why

- **Payload access from a header** (`Node::payload`, `Type::payload`, `Symbol::own_data`, `rare_tail`,
  `Identifier::node`, `ObjectFlagsCell::owner`): the tag-to-type link is a property of the defining crate. A safe
  form needs either a sealed tag-to-type proof (one `unsafe impl` per family, so no fewer sites) or a re-check of the
  tag in `payload` (921 generated callers already check it; the re-check should fold, but that is a check, which the
  brief rules out without a measurement).
- **Words whose tag lives in another field**: `Symbol.parent_or_tables` (tags in the name word and check flags),
  `FlowNode.link` (the `Label` flag), the identifier's flow slot (mode bits), the relater's recursion key. A 32-bit
  handle has no spare bit, so colocating the tag widens the field.
- **`TypeMapper`** (nine sites): two words whose second's type depends on the first's tag. An enum is 24 bytes or
  more (two slices); kept, and the recycling half belongs to lane safety-recycle (L3).
- **Link stores** (`LinkStore::at`, `keyed_at`, `IdLinkStore::at`): the unchecked chunk index. Bounds checks on the
  three lookups measured +0.6% (notes/lint-paydown-compiler.md); a safe form needs an index branded by its store
  (design A's lifetime).
- **`EntryVec`** (nine sites): a 16-byte `Vec` for 3.5M symbol tables on the private monorepo. `Vec` would remove all
  nine for 8 bytes per table (about +28 MB there); a core `ThinVec` would only move them. Open decision; measured, see Results.
- **`ExtraSlot`** (five sites): a boxed index or a Bloom filter in one word; a core form moves the same five.
- **Windows header**: plain pointers keep the packed word (`WordHeader`). Typed fields there need a 16-byte header
  (`Node` 24 to 32 bytes) or enums padded to every bit pattern. Open decision.
