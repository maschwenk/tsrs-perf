// A type reference is interned, and Go keeps the flags of whichever request created it first. One written in an
// annotation (a.ts) gets ObjectFlagsFromTypeNode and with it its own recursion identity, so when a.ts is checked before
// b.ts on one checker the relater counts one fewer Obs on its stack and elaborates b.ts's error one level deeper. In
// canonical history references never keep that flag, so b.ts prints the elaboration a checker without a.ts prints
// (notes/determinism-type-reference-from-type-node.md).
export interface Obs<T> {
  buf(): Obs<T[]>;
  grp(o: Opts<T>): void;
}
export interface Opts<T> { e?: (v: T) => T }
export type ObsV<T> = Obs<T>;
export declare function of<T>(v: T): Obs<T>;
export declare function take(x: ObsV<string | number>): void;
