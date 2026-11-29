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
| `PEither::get` | the low `PACK_BITS` bits are 0 or `P::pack` of a live handle of the type bit 63 names | only `a(Option<P<A>>)` and `b(P<B>)` write the word; fields private |
| `PWord::ptr` | the low bits are `P::pack` of a live `P<T>` | only `new(P<T>, hi)` writes the word |
| `RefEither::get` | a nonzero address was exposed from a `&'static T` of the variant's type | only `a(Option<&'static A>)` and `b(Option<&'static B>)`; both types at least 2-aligned (compile-time check) |
| `WordHeader::link` (plain pointers) | as `PWord`, for an optional link | only `set_link(Option<P<T>>)` writes those bits |
| `WordHeader::k`, `WordHeader::d` (plain pointers) | the bits hold `PackEnum::to_bits` of a `K` (a `D`) | only `WordHeader::new(k, d, _)` writes them; `PackEnum`'s contract makes it a discriminant |
| `unsafe trait PackEnum` (two impls in `ast.rs`: `Kind`, `NodeDataTag`) | fieldless enum of 1 or 2 bytes, `to_bits` is the discriminant, below `2^BITS` | `repr(i16)` / `repr(u8)`, asserted ranges |

"Live" is the arena's global contract (design C): arena values are never moved, and a freed region's handles are not
used afterwards. These types add no new liveness claim; they remove the per-use "this word was written by our
constructor" arguments. `PEither` and `PWord` also check at compile time that a plain-pointer `P::pack` target is
8-aligned (it panicked at run time before).

## Results

Fill in from the final run (forum `m_59tja1zpz`).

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
  nine for 8 bytes per table (about +28 MB there); a core `ThinVec` would only move them. Open decision.
- **`ExtraSlot`** (five sites): a boxed index or a Bloom filter in one word; a core form moves the same five.
- **Windows header**: plain pointers keep the packed word (`WordHeader`). Typed fields there need a 16-byte header
  (`Node` 24 to 32 bytes) or enums padded to every bit pattern. Open decision.
