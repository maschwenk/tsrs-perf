import { next } from './second';
declare function pair<T, U>(left: (x: T) => U, right: (y: U) => T): [T, U];
export const first = pair(x => next, y => 1);
