function check<T>() {
    function choose(key: keyof Invalid<T>): true;
    function choose(key: unknown): false;
    function choose(key: unknown) { return true as any; }
    const accepted: true = choose(leaf);
}
