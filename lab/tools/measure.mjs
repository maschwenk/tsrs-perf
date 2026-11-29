// Paired, alternating instruction counts of arm 0 against other arms on this box.
// node tools/measure.mjs <pairs> <arm,arm,...> <kernel,kernel,...> [threads]
// Prints one JSON line per (arm, kernel): median instructions of each side, the median of per-pair ratios, peak RSS.
import { execFileSync } from "node:child_process";

const [pairs, arms, kernels, threads = "1"] = process.argv.slice(2);
const bin = (a) => new URL(`../target/release/${a}`, import.meta.url).pathname;
function once(arm, kernel) {
    const out = execFileSync("perf", ["stat", "-x,", "-e", "instructions:u", bin(arm), kernel], {
        env: { ...process.env, LAB_THREADS: threads },
        encoding: "utf8",
        stdio: ["ignore", "pipe", "pipe"],
    });
    return out;
}
function run(arm, kernel) {
    const r = require_spawn(arm, kernel);
    return r;
}
import { spawnSync } from "node:child_process";
function require_spawn(arm, kernel) {
    const p = spawnSync("perf", ["stat", "-x,", "-e", "instructions:u", bin(arm), kernel], {
        env: { ...process.env, LAB_THREADS: threads },
        encoding: "utf8",
    });
    if (p.status !== 0) throw new Error(`${arm} ${kernel}: ${p.stderr}`);
    const ins = Number(p.stderr.trim().split("\n").find((l) => l.includes("instructions")).split(",")[0]);
    const m = p.stdout.match(/checksum=(\S+) peak_rss_kb=(\d+)/);
    return { ins, sum: m[1], rss: Number(m[2]) };
}
const med = (xs) => { const s = [...xs].sort((a, b) => a - b); return s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2; };
for (const kernel of kernels.split(",")) {
    for (const arm of arms.split(",")) {
        const a = [], b = [], ratios = [];
        for (let i = 0; i < Number(pairs); i++) {
            const [x, y] = i % 2 ? [run(arm, kernel), run("arm0", kernel)].reverse() : [run("arm0", kernel), run(arm, kernel)];
            if (x.sum !== y.sum) throw new Error(`checksum differs ${kernel} ${arm}: ${x.sum} vs ${y.sum}`);
            a.push(x); b.push(y); ratios.push(y.ins / x.ins);
        }
        console.log(JSON.stringify({
            kernel, arm, threads: Number(threads), pairs: Number(pairs),
            arm0_ins: med(a.map((r) => r.ins)), arm_ins: med(b.map((r) => r.ins)),
            ratio: Number(med(ratios).toFixed(5)), ratio_min: Number(Math.min(...ratios).toFixed(5)), ratio_max: Number(Math.max(...ratios).toFixed(5)),
            arm0_rss_kb: med(a.map((r) => r.rss)), arm_rss_kb: med(b.map((r) => r.rss)),
        }));
    }
}
