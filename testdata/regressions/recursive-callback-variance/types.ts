interface Packet<T> { value: T; handle: Handler<T> }
type Handler<T> = (packet: Packet<T[]>) => void;
declare let texts: Packet<string>, values: Packet<unknown>;
declare let textHandler: Handler<string>, valueHandler: Handler<unknown>;
