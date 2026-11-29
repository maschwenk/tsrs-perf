interface Branch { child: Branch; value: string }
interface Leaf { child: Leaf; value: 'leaf' }
declare const leaf: Leaf;
type Invalid<T> = { [K in keyof T as Branch]: K };
