#!/usr/bin/env node
// Paired, alternating measurement of default mode: integration tip vs certified (sequential) vs certified (racing).
// Per run: wall, user+sys CPU, instructions (perf stat, whole process tree), peak RSS of the process tree (sampled
// from /proc every 10 ms; for one process this matches its VmHWM), stdout hash and exit.
// Usage: node measure.mjs <rounds> <out.jsonl> <project>... ; env TIP, CAND binaries, CATALOG.
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";

const [roundsArg, outFile, ...names] = process.argv.slice(2);
const rounds = Number(roundsArg);
const cfg = JSON.parse(fs.readFileSync(process.env.CATALOG, "utf8"));
const WORK = path.join(process.env.HOME, "src/tsrs/bench/.work");
const FLAGS = ["--noEmit", "--incremental", "false", "--pretty", "false"];
const ARMS = (process.env.ARMS ?? "tip,seqc,seqm,racec,racem").split(",");
const IGNORE_ALL = "instantiation_limit,instantiation_count_shadow,too_complex,relation_overflow,flow_depth_limit,resolution_cycle,base_constraint_cut,base_type_cycle,variance_recursion,non_monotone_type_id,deeply_nested_cut,interface_across_files";
// seqc/racec: a perfect mark (nothing fires: certified). seqm/racem: the stand-in marks (fire everywhere: fallback).
const armEnv = { tip: {}, seqc: { TSRS_PURITY_IGNORE: IGNORE_ALL }, seqm: {}, racec: { TSRS_CERTIFY: "race", TSRS_PURITY_IGNORE: IGNORE_ALL }, racem: { TSRS_CERTIFY: "race" }, fast: {} };
const armBin = { tip: process.env.TIP, seqc: process.env.CAND, seqm: process.env.CAND, racec: process.env.CAND, racem: process.env.CAND, fast: process.env.TIP };
const armExtra = { fast: ["--fast"] };

function treeRss(pid) {
    // Sum VmRSS of pid and its descendants.
    let total = 0;
    const stack = [pid];
    while (stack.length) {
        const p = stack.pop();
        try {
            const st = fs.readFileSync(`/proc/${p}/status`, "utf8");
            const m = /VmRSS:\s+(\d+)/.exec(st);
            if (m) total += +m[1];
            for (const t of fs.readdirSync(`/proc/${p}/task`)) {
                try {
                    for (const c of fs.readFileSync(`/proc/${p}/task/${t}/children`, "utf8").trim().split(/\s+/).filter(Boolean)) stack.push(+c);
                } catch {}
            }
        } catch {}
    }
    return total;
}

function runOnce(arm, p) {
    const cwd = p.suite_dir ? path.join(WORK, "suite", p.suite_dir) : path.join(WORK, "solutions", p.name);
    const config = path.resolve(cwd, p.project);
    const perfOut = `/tmp/perf-${process.pid}.txt`;
    const args = ["stat", "-x", ",", "-e", "instructions:u", "-o", perfOut, "--", armBin[arm], "-p", config, ...FLAGS, ...(armExtra[arm] ?? [])];
    return new Promise((resolve) => {
        const env = { ...process.env, TSRS_FAST: "", TSRS_CHECKER_ASSIGNMENT: "", TSRS_CERTIFY: "", ...armEnv[arm] };
        const t0 = process.hrtime.bigint();
        const child = spawn("perf", args, { cwd, env, stdio: ["ignore", "pipe", "inherit"] });
        const chunks = [];
        child.stdout.on("data", (d) => chunks.push(d));
        let peak = 0;
        const timer = setInterval(() => { peak = Math.max(peak, treeRss(child.pid)); }, 10);
        child.on("exit", (code) => {
            clearInterval(timer);
            const wall = Number(process.hrtime.bigint() - t0) / 1e9;
            const out = Buffer.concat(chunks);
            let instructions = null;
            try {
                const line = fs.readFileSync(perfOut, "utf8").split("\n").find((l) => l.includes("instructions"));
                instructions = Number(line.split(",")[0]);
            } catch {}
            resolve({ arm, project: p.name, wall, instructions, peak_rss_kb: peak, exit: code, sha: createHash("sha256").update(out).digest("hex").slice(0, 16) });
        });
    });
}

for (const name of names) {
    const p = cfg.projects.find((x) => x.name === name);
    for (let r = 0; r < rounds; r++) {
        // Rotate the arm order each round so no arm always runs first.
        const order = ARMS.map((_, i) => ARMS[(i + r) % ARMS.length]);
        for (const arm of order) {
            const rec = { round: r, ...(await runOnce(arm, p)) };
            fs.appendFileSync(outFile, JSON.stringify(rec) + "\n");
        }
    }
    console.log(`DONE ${name}`);
}
console.log("MEASURE DONE");
