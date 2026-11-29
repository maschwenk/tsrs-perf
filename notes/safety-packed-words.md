# Packed words and the typed node header (hill-climb run 2026-11-29)

## Summary

The type checker stores many small records as packed machine words: a node's kind, data tag and parent share one
64-bit word, and several fields hold "a pointer to an A or a B" with the choice in a spare bit. Until now each place
that read such a word used `unsafe` to promise that the bits were written by the matching constructor. This change
moves those promises into a few types in `tsrs_core::packed`, which can only be built from typed values. It also
stores the node's kind and data tag as plain enum fields, so reading them needs no decoding at all.

What it gives the campaign:

- **Fewer `unsafe` sites.** The scorer's count of `unsafe` outside the operating-system boundary falls from 356 to 338
  (30 sites removed where words were read or cast, 12 added in the new core types). An independent review from
  another model family matched all 30 removals.
- **Faster, not slower.** Single-threaded instruction counts fall by 1.22% on average over webpack, typeorm and
  t3code-server, against the integration branch on the same machine, with identical output and peak memory within
  0.3%. The design had expected 0.1% to 0.5%; reading the kind with one narrow load instead of load, shift and mask
  pays off because the binder and checker read it for almost every node they visit.
- **Miri can now check the handle format that ships.** A test base in `reserve.rs` lets Miri (Rust's checker for
  undefined behaviour) run the 32-bit compressed handles the Linux and macOS builds use; before, it only ran the
  plain-pointer format.

What these types prove, and what they do not. They prove **type and tag correctness**: a word reads back as the type
it was built from, and a header's link as its link type. They do not prove that the memory a handle points to is
still alive after the region holding it is freed, and they do not prove thread safety. Both of those come unchanged
from the existing handle type `P<T>` and the arena, and they are what the memory-core work built on top of this
change has to settle.

## What changed

| piece | before | after |
| --- | --- | --- |
| node header | one 64-bit word: parent (45 bits), kind (9), data tag (8), and two flag bits; kind and tag read back by `transmute` | `LinkHeader<Node, Kind, NodeDataTag>`. With compressed handles it is `FieldHeader`: four fields (the kind, the data tag, a flag byte, a 4-byte parent), `repr(C)` at offset 0 of `Node` with the kind first. With plain pointers it is `WordHeader`, the same word as before |
| node, type and symbol allocations | eight casts from the whole allocation to its header (six node factories, one symbol factory, one type factory) | `Headed::alloc(scratch, head, data) -> P<H>`: one cast in core |
| a type's symbol-or-alias word | 64-bit word with bit 63 marking an alias record; two unchecked unpacks | `PEither<Symbol, TypeSymbolAlias>` |
| symbol-table entries | 64-bit word: the symbol in 45 bits, a proxy flag and a key fingerprint above | `PWord<Symbol>`: the handle plus 19 bits for the caller |
| union and intersection "rare" tails | address word with the kind in bit 0, cast from the shared prefix to the union or intersection tail in four places | `RefEither<UnionRare, IntersectionRare>`: the variant is stored with the reference and kept while empty; the shared prefix is read as a field |
| value-symbol links | an untyped pointer plus a word whose low bits name one of three modes; ten sites erase and restore pointer types | `Cell<LinksWords>`, an ordinary enum of the three modes, with no `unsafe` |
| checker payload trait | public and open: any crate could implement it and claim another payload's tag | sealed: only `tsrs_checker` can implement it, through one macro that also checks at compile time that no two payloads share a tag |
| Miri | only the plain-pointer arena tests | also the compressed handles, on a test base in `reserve.rs` |

Public API changes: the node allocation type is now `Headed<Node, T>`, so its header field is named `head` instead
of `node` (an integration test used the old name); `TypePayload` can no longer be implemented outside the checker.

Sizes by build. On compressed builds (Linux and macOS) nothing grows: `Node` stays 24 bytes and its header 8, and the
value-symbol link record stays 16 bytes. Two other builds pay for the typed enum in the value-symbol links:

| build | value-symbol link record before | after |
| --- | --- | --- |
| 64-bit, compressed handles (Linux, macOS) | 16 bytes | 16 bytes |
| 64-bit, plain pointers (Windows) | 24 bytes | 32 bytes |
| 32-bit (wasm32) | 12 bytes | 16 bytes |

**Decision for Max: keep the typed link record on Windows and wasm32, or keep the old packed form there.** Keeping it
removes ten `unsafe` sites on every build and costs 8 bytes per record on Windows and 4 on wasm32 (one record per
value symbol the checker resolves). Keeping the old form there would need both forms in the source, with the ten
sites still present for those builds. I recommend keeping the typed record: neither build is measured by the
campaign, and the cost is bounded by the number of symbols. Windows and wasm32 were compiled, not run or measured.

## The bug the review found, and its fix

The one-word header (`WordHeader`, used by the plain-pointer build) was covariant in its link type, as the handle
`P<T>` is. Its `set_link` writes through a shared reference, so safe Rust could take a `&WordHeader<A>`, view it as a
`&WordHeader<B>` for a supertype `B` (for example a function-pointer type with a less general lifetime), store a
`P<B>`, and the original view would read it back as a `P<A>`: a wrong pointer type from safe code. The four-field
header was already invariant through its cell. The fix gives `WordHeader` an invariant marker (`fn(..) -> ..`, which
keeps its thread traits as they were). A compile-fail check now shows that both header forms reject the substitution
and that the same code with matching types builds (`tools/compile-fail.mjs`, fixtures in `crates/*/tests/compile_fail`).
The fixture for the one-word header compiled at the reviewed revision, which confirms the bug was real.

## The core sites and what each proves

Each `unsafe` block covers one obligation and sits in the method that owns the private field it reads. All are in
`crates/tsrs_core/src/packed.rs`, except the two enum impls.

| site | what must hold | how the type makes it hold |
| --- | --- | --- |
| `Headed::head_of` | the header is at offset 0 of the allocation | `Headed` is `repr(C)` with the header first; true for every header and payload type |
| `PEither::get`, one block per variant | the low bits are 0 or a handle of the type bit 63 names | only `a(Option<P<A>>)` and `b(P<B>)` write the private word |
| `PWord::ptr` | the low bits are a handle of type `T` | only `new(P<T>, hi)` writes the word |
| `RefEither::get`, one block per variant | a nonzero address came from a `&'static` reference of the variant's type | only `a` and `b`, which take such references, write the word; both types are at least 2-aligned (checked at compile time) |
| `WordHeader::link` (plain pointers) | the low bits are 0 or a handle of the link type | only `set_link(Option<P<T>>)` writes them, and the type is invariant in `T` |
| `WordHeader::k`, `WordHeader::d` (plain pointers) | the bits hold a valid kind (data tag) | only `new(k, d, _)` writes them, and `PackEnum` promises they are the enum's discriminant |
| `unsafe trait PackEnum`, impls for `Kind` and `NodeDataTag` | the enum is fieldless, 1 or 2 bytes, and `to_bits` is its discriminant | `repr(i16)` and `repr(u8)`, ranges asserted at compile time |

"A handle of type `T`" means a handle that was a `P<T>`. Whether the memory behind it is still alive is the existing
contract of `P<T>`, not something these types add or check. `Headed::alloc` returns the same kind of handle `P::new`
does, with the same destructor handling: a region runs the registered destructor when it is freed, a thread's own
arena never does.

## Ledger: each removed site, the obligation it carried, and what discharges it now

| removed site | obligation | discharged by |
| --- | --- | --- |
| `NodeHeaderWord::kind` (ast.rs) | the 9 bits hold a valid kind | compressed builds: nothing to prove, the kind is an enum field. Plain pointers: `WordHeader::k` |
| `NodeHeaderWord::data_tag` | the 8 bits hold a valid data tag | as above, `WordHeader::d` |
| `NodeHeaderWord::parent` | the low bits are 0 or a node handle | compressed builds: a typed `Option<P<Node>>` field. Plain pointers: `WordHeader::link` |
| six node factories (ordinary and rare, each plain, hooked or scratch) | the header is first in the allocation | `Headed::head_of` |
| `Symbol::alloc` (symbol.rs) | same, for the symbol allocation | `Headed::head_of` |
| `Type::alloc` (types.rs) | same, for the type allocation | `Headed::head_of` |
| `SymbolMapEntry::stored` | the low 45 bits are a symbol handle | `PWord::ptr` |
| `TypeSymbolWord::record` | with bit 63 set, the low bits are an alias-record handle | `PEither::get`, B variant |
| `TypeSymbolWord::symbol` | with bit 63 clear, 0 or a symbol handle | `PEither::get`, A variant |
| `UnionOrIntersectionType::rare` | a nonzero address is the tail that was allocated | `RefEither::get` |
| `UnionOrIntersectionType::rare_for_write` | the new tail starts with the shared part | nothing to prove: the shared part is read as a field |
| `UnionType::union_rare`, `union_rare_for_write` | a union's tail is a union tail | `RefEither::get`, A variant |
| `IntersectionType::intersection_rare`, `intersection_rare_for_write` | an intersection's tail is an intersection tail | `RefEither::get`, B variant |
| `erase` (types.rs) | a type-erased view of a handle | nothing to prove: the link record stores typed handles |
| `restore` (function and block), `restore_bits` (function and block) | the erased word was a handle of the type the mode names | nothing to prove: the enum variant is the mode |
| value-symbol link `tail`, `target`, `mapper`, `containing_type`, `name_type` | in each mode the words hold handles of that mode's types | nothing to prove: a `match` on the enum |

Added: `Headed::head_of`, `PEither::get` (two blocks), `PWord::ptr`, `RefEither::get` (two blocks),
`WordHeader::link`, `WordHeader::k`, `WordHeader::d`, the `PackEnum` declaration and its two impls. The last six
serve only the plain-pointer header; the compressed header the Linux and macOS builds ship uses none of them.

## Measurements

Same machine (an AWS m8g.4xlarge), the integration branch and this change alternating, release build as committed,
cold runs with `--noEmit --incremental false`. Output bytes and exit codes were identical to the integration branch
in every run.

| version | pairs | single-threaded instructions, change against the integration branch (webpack / typeorm / t3code-server) | average | default mode | peak memory |
| --- | --- | --- | --- | --- | --- |
| typed header only | 3 | −1.30% / −1.51% / −0.76% | −1.19% | −1.10% | within 1% |
| typed header and core types, header at offset 0 | 5 | −1.35% / −1.56% / −0.79% | −1.23% | −1.11% | −0.4% to +0.7% |
| final, before the review fixes | 3 | −1.34% / −1.55% / −0.78% | −1.22% | −1.10% | −0.3% to +0.3% |
| after the review fixes | 3 | −1.34% / −1.57% / −0.79% | −1.23% | −1.11% | −0.1% to +1.9% (default mode, noisy at 3 pairs) |

Accessor code, before and after (aarch64 instructions, each accessor compiled as a standalone function):

| accessor | before | after |
| --- | --- | --- |
| handle to node, a type's symbol, a type's alias | 3 / 7 / 9 | identical code |
| node kind | 4 | 4 |
| set a node's parent | 7 | 5 |
| parent's kind, symbol-table lookup, identifier text, union and intersection tail reads | 9 / 28 / 58 / 7 | same lengths |
| node data tag, node parent, trailing-comma flag | 4 / 4 / 4 | 5 / 5 / 6 |

The last row: a field at a nonzero offset makes the compiler build the address constant with one more instruction
when the accessor stands alone. Inside real code, where the node's address is already computed, the offset folds into
the load (the parent's-kind probe is 9 instructions before and after), and the program as a whole runs fewer
instructions. The kind sits at offset 0 so that even the standalone accessor costs nothing extra.

Correctness checks: compiler conformance 13,700 of 13,700 in both checking histories, 86 of 86 regression fixtures,
clippy with warnings denied in both pointer formats, the wasm32 compile check, and the repository's source lint.
After the review fixes the same checks pass again, and the ones the review could not confirm were run: the
language-service tests (fourslash) pass 4,149, the minimum; the thread-sanitizer workloads (plain-pointer build, as
in CI) pass all 13 cases with no reports; the whole workspace compiles in the plain-pointer format, and the wasm32
check passes. The compile-fail fixtures pass, and run against the reviewed revision the one-word header fixture and
the sealed-payload fixture both compile there, which confirms both holes were real. Windows and wasm32 were compiled,
not run.

Miri. The runs reported before the review fixes are not evidence: the check that turns a reference into a handle
accepted a 32 GiB range around a 256 MiB test base, even before the base existed, and the base was aligned to 64 KiB
although large chunks promise 2 MiB. The fixed test base uses its real length (zero before it is created) and 2 MiB
alignment, and a new test shows that a static and a separate heap allocation are rejected. On the fixed base, Miri (Stacked Borrows and Tree Borrows) passes the core type tests including the rejection
test (5 of 5), the node-header tests (3 of 3), two symbol-table tests, and the existing arena tests (10 of 10, two
ignored as in CI). Miri keeps
released memory and skips discarding pages on this base, so it checks allocation and handle use, not release or reuse.
The round trips of packing and unpacking are checked by exhaustive tests rather than a proof tool: every pattern of
the 19 caller bits of a `PWord` on one handle, and every node kind with six data tags and both flags through both
header forms.

## What could not be removed, and why

- **Reading a node's or type's data from its header** (`Node::payload`, `Type::payload`, `Symbol::own_data`, the rare
  tail of a node, `Identifier::node`, `ObjectFlagsCell::owner`). Which data struct follows a header depends on its
  tag, and only the defining crate knows that mapping. Doing this safely needs either a sealed tag-to-type proof per
  family (no fewer sites) or a re-check of the tag on every read, which is a run-time check the brief rules out.
  Sealing `TypePayload` closes the outside-impersonation hole for types; it does not remove the read itself.
- **Words whose tag lives in another field**: a symbol's parent-or-tables word, a flow node's link, an identifier's
  flow slot, and the relater's recursion key. A 32-bit handle has no spare bit, so moving the tag next to the handle
  would widen the field.
- **The type mapper** (nine sites): two words where the type of the second depends on the tag in the first. As an
  enum it would be at least 24 bytes instead of 16, and its recycling is the recycling lane's work.
- **Link stores**: the unchecked index into the store's chunks. Bounds checks on the three lookups measured +0.6%
  instructions (notes/lint-paydown-compiler.md), above the campaign's +0.5% limit; a safe form needs an index tied
  to its store.
- **The symbol table's entry vector** (nine sites): a hand-written vector with 32-bit length and capacity, 16 bytes
  instead of 24. On a large private monorepo the per-table cost is the reason this was kept. **Decision for Max:** a
  standard `Vec` removes all nine sites for 8 bytes per symbol table; a measured side branch shows unchanged
  instructions and peak memory 0.3% to 0.7% higher on the three projects. I lean towards taking it, but the memory is
  real on large projects.
- **The symbol table's extra slot** (five sites): a boxed index or a filter in one word; a core type would move the
  same five.
- **Windows node header**: the plain-pointer build keeps the packed word. Typed fields there need a 16-byte header
  (`Node` grows from 24 to 32 bytes) or enums padded so that every bit pattern is valid. **Decision for Max**; I
  recommend keeping the packed word until Windows is measured.

References: branch `hill-climb/safety-packed-1129` on the fork, based on the integration tip `6fdd5f14`; reviewed
revision `fe90c18e`; review in forum thread `m_59tja1zpz`, reply `m_hbp0bzxja`; design in `m_hspxbzttp#m_bkknxkvv6`;
side branch `hill-climb/safety-packed-entryvec-1129`; files `crates/tsrs_core/src/packed.rs`,
`crates/tsrs_core/src/reserve.rs`, `tools/compile-fail.mjs`.
