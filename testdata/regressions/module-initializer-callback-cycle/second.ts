import { first } from './first';
export const next = Math.random() ? (n: number) => first : (n: number) => 1;
