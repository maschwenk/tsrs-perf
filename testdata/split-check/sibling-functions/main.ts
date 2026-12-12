namespace Library {
    export function sum(captured: number, unused: number): number {
        const delta = a;
        class Box {
            private static scale = 3;
            private value = 5;
            private writeOnly = 0;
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
        const saved = first() + make()["field"];
        const neverRead = b;
        function ninth() { return tenth(); }
        function tenth() { return eleventh(); }
        function eleventh() { return twelfth(); }
        function twelfth() { return thirteenth(); }
        function thirteenth() { return fourteenth(); }
        function fourteenth() { return fifteenth(); }
        // @ts-expect-error
        function fifteenth() { return sixteenth(b)(); }
        function sixteenth(n: number) {
            const box = new Box();
            box["writeOnly"] = n;
            return () => ++n + delta + captured + box["value"] * Box["scale"];
        }
        function make() {
            class Result { private field = 42; }
            return new Result();
        }
        function bad(p: number) {
            const hidden = c;
            return (): number => p + b;
        }
        return saved;
    }
}
