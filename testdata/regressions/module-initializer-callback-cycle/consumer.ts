import { next } from './second';
declare function end<T>(make: (n: T) => T, value: T): T;
end(n => next, 1);
