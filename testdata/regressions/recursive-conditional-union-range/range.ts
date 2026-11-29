type Lengths<A extends 0[]> =
    A["length"] extends 60 ? never : A["length"] | Lengths<[...A, 0]>;
type FromZero = Lengths<[]>;
const low: FromZero = 0;
const high: FromZero = 59;
// @ts-expect-error 60 ends the recursion and is not in the result.
const outside: FromZero = 60;
