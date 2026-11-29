#!/usr/bin/env node
// Open, edit and close a document and toggle one compiler option on disk each cycle.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { args, main, required, requireValue, run, writeJSON } from "../lib/cli.mjs";
import { Server, fileURI } from "../lib/lsp.mjs";

main(async () => {
    const a = required(args("Measure language-server RSS across configuration reloads.", {
        binary: null, cycles: 240, every: 10, json: null, log: null,
    }), "binary", "json");
    requireValue(Number.isInteger(a.cycles) && a.cycles > 0 && Number.isInteger(a.every) && a.every > 0, "invalid cycle or sample count");
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "tsrs-reload-"));
    const file = path.join(root, "index.ts"), config = path.join(root, "tsconfig.json");
    const text = "export const message: string = null;\nexport function twice(x: number) {\n  return x + x;\n}\n";
    const uri = fileURI(file), rootUri = fileURI(root);
    const save = (strict) => fs.writeFileSync(config, JSON.stringify({ compilerOptions: { strictNullChecks: strict, noLib: true }, files: ["index.ts"] }));
    fs.writeFileSync(file, text);
    save(false);
    const server = new Server("tsrs", [path.resolve(a.binary), "--lsp", "-stdio"], root, a.log, process.env);
    const samples = [];
    async function request(method, params) {
        const reply = await server.request(method, params, 30);
        requireValue(!reply.error, `${method} failed: ${JSON.stringify(reply.error)}`);
        return reply.result;
    }
    async function diagnostics(strict) {
        const result = await request("textDocument/diagnostic", { textDocument: { uri } });
        const codes = result.items.map((d) => Number(d.code));
        requireValue(codes.includes(2322) === strict, `expected strictNullChecks=${strict}, received ${codes.join(", ")}`);
    }
    try {
        await request("initialize", { processId: null, rootUri, workspaceFolders: [{ uri: rootUri, name: "cycle" }], capabilities: {
            textDocument: { diagnostic: {} }, workspace: { configuration: true, didChangeWatchedFiles: { dynamicRegistration: true } },
        } });
        server.notify("initialized", {});
        let strict = false, version = 0;
        for (let cycle = 1; cycle <= a.cycles; cycle++) {
            server.notify("textDocument/didOpen", { textDocument: { uri, version: ++version, languageId: "typescript", text } });
            await diagnostics(strict);
            server.notify("textDocument/didChange", { textDocument: { uri, version: ++version }, contentChanges: [{ text: `${text}// edit ${cycle}\n` }] });
            await diagnostics(strict);
            strict = !strict;
            save(strict);
            server.notify("workspace/didChangeWatchedFiles", { changes: [{ uri: fileURI(config), type: 2 }] });
            await diagnostics(strict);
            server.notify("textDocument/didClose", { textDocument: { uri } });
            await request("workspace/symbol", { query: "twice" });
            if (cycle % a.every === 0 || cycle === a.cycles) {
                const rss = Number(run(["ps", "-o", "rss=", "-p", server.proc.pid]).stdout.trim());
                requireValue(rss > 0, "no resident set reported for server");
                samples.push({ cycle, rss_kib: rss });
            }
        }
        writeJSON(a.json, { cycles: a.cycles, samples });
    } finally {
        try { await server.close(10); } finally { fs.rmSync(root, { recursive: true, force: true }); }
    }
});
