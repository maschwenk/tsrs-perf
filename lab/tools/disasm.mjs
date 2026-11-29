// Instruction counts (and bodies) of the probe_* accessors in each arm's release binary: node tools/disasm.mjs arm0 armc arma
import { execFileSync } from "node:child_process";
const arms = process.argv.slice(2);
const bodies = {};
for (const arm of arms) {
    const dump = execFileSync("objdump", ["-d", "--no-show-raw-insn", `target/release/${arm}`], { encoding: "utf8", maxBuffer: 1 << 28 });
    for (const block of dump.split("\n\n")) {
        const m = block.match(/^[0-9a-f]+ <(probe_[a-z_]+)>:\n([\s\S]*)$/m);
        if (!m) continue;
        const ins = m[2].split("\n").map((l) => l.split("\t").slice(1).join(" ").trim()).filter(Boolean);
        (bodies[m[1]] ??= {})[arm] = ins;
    }
}
const names = Object.keys(bodies).sort();
console.log(["accessor", ...arms].join("\t"));
for (const n of names) console.log([n, ...arms.map((a) => bodies[n][a]?.length ?? "-")].join("\t"));
if (process.env.SHOW) for (const n of names) for (const a of arms) console.log(`\n== ${n} ${a}\n` + (bodies[n][a] ?? []).join("\n"));
