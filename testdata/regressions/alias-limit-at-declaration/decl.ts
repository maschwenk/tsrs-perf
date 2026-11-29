type Loop<K extends "next", T> = { next: Loop<K, Loop<K, T>> }[K];
type Broken = Loop<"next", {}>;
