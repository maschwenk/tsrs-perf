// Builds every fixture (arm*/examples/*.rs) and compares with its `// expect:` line.
// `error <code|lifetime>`: must fail to compile with that error code (lifetime: any borrow/lifetime error E0521,
// E0597, E0716, E0700, E0482, E0495, E0759, E0310 or "lifetime may not live long enough").
// `compiles (...)`: must compile; the reason is the stated contract.
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
const lab = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const rows = [];
for (const arm of fs.readdirSync(lab).filter((d) => d.startsWith("arm"))) {
    const dir = path.join(lab, arm, "examples");
    if (!fs.existsSync(dir)) continue;
    for (const f of fs.readdirSync(dir).filter((f) => f.endsWith(".rs")).sort()) {
        const expect = fs.readFileSync(path.join(dir, f), "utf8").match(/^\/\/ expect: (.*)$/m)[1];
        const p = spawnSync("cargo", ["build", "--release", "-q", "-p", arm, "--example", f.slice(0, -3)], { cwd: lab, encoding: "utf8" });
        const out = p.stderr;
        const codes = [...new Set([...out.matchAll(/error\[(E\d+)\]/g)].map((m) => m[1]))];
        if (/lifetime may not live long enough|borrowed data escapes/.test(out)) codes.push("lifetime");
        let ok;
        if (expect.startsWith("error")) {
            const want = expect.split(" ")[1];
            const lifetimeCodes = ["E0521", "E0597", "E0716", "E0700", "E0482", "E0495", "E0759", "E0310", "lifetime"];
            ok = p.status !== 0 && (want === "lifetime" ? codes.some((c) => lifetimeCodes.includes(c)) : codes.includes(want));
        } else ok = p.status === 0;
        rows.push({ arm, fixture: f, expect, compiled: p.status === 0, errors: codes.join(","), ok });
        if (!ok) console.error(out.split("\n").slice(0, 30).join("\n"));
    }
}
for (const r of rows) console.log(`${r.ok ? "PASS" : "FAIL"}  ${r.arm}/${r.fixture}  expect: ${r.expect}  got: ${r.compiled ? "compiled" : "error " + r.errors}`);
console.log(`${rows.filter((r) => r.ok).length}/${rows.length} as expected`);
