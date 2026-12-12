namespace Library {
    export function sum(captured: number, unused: number): number {
        const delta = a;
        const key = Symbol();
        const label = "label";
        class Box {
            private static scale = 3;
            private value = 5;
            private writeOnly = 0;
            private [key] = 7;
            private static [label] = 11;
            private [label] = 0;
        }
        type Callback = ({value: string}) => void;
        function first() { return second(); }
        function second() { return third() + 1; }
        function third() { return fourth(); }
        function fourth() { return fifth(); }
        function fifth() { return sixth(); }
        function sixth() { return seventh(); }
        function seventh() { return eighth(); }
        function eighth() { return ninth(); }
        const saved = first() + make()["field"] + make()[key];
        const neverRead = b;
        function ninth() { return tenth(); }
        function tenth() { return eleventh(); }
        function eleventh() { return twelfth(); }
        function twelfth() { return thirteenth(); }
        function thirteenth() { return fourteenth(); }
        function fourteenth() { return fifteenth(); }
        // @ts-expect-error
        function fifteenth() { return sixteenth(b)(); }
        function sixteenth(n: number): () => number {
            const box = new Box();
            box["writeOnly"] = n;
            box[label] = n;
            return () => ++n + delta + captured + box["value"] * Box["scale"] + box[key] + Box[label];
        }
        function make() {
            class Result { private field = 42; private [key] = 2; }
            return new Result();
        }
        function bad(p: number) {
            const hidden = c;
            return (): number => p + b;
        }
        return saved;
    }
}
