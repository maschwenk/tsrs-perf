export interface Obs<T> {
  buf(): Obs<T[]>;
  grp(o: Opts<T>): void;
}
export interface Opts<T> { e?: (v: T) => T }
export type ObsV<T> = Obs<T>;
export declare function of<T>(v: T): Obs<T>;
export declare function take(x: ObsV<string | number>): void;
