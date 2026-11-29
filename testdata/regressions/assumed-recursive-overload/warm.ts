declare function visit(node: Branch): true;
declare function visit(node: unknown): false;
const match: true = visit(leaf);
