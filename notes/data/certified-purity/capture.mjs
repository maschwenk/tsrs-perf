#!/usr/bin/env node
// Stage-0 kill test: capture stdout+exit of default mode (no flag, --checkers 1/4/16/32) and --fast (reps),
// then paired alternating wall default vs --fast. Usage: node capture.mjs <tsrs-binary> <outdir> [project...]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";

const [bin, outDir, ...only] = process.argv.slice(2);
const ROOT = path.join(process.env.HOME, "src/tsrs");
const cfg = JSON.parse(fs.readFileSync(process.env.CATALOG ?? path.join(ROOT, "bench/projects.json"), "utf8"));
const ONLY_CELLS = process.env.CELLS ? process.env.CELLS.split(",") : null;
const WORK = path.join(ROOT, "bench/.work");
const FLAGS = ["--noEmit", "--incremental", "false", "--pretty", "false"];
const FAST_REPS = Number(process.env.FAST_REPS ?? 3);
const PAIRS = Number(process.env.PAIRS ?? 5);
const sha = (s) => createHash("sha256").update(s).digest("hex").slice(0, 16);

function loc(p) {
    const cwd = p.suite_dir ? path.join(WORK, "suite", p.suite_dir) : path.join(WORK, "solutions", p.name);
    return { cwd, config: path.resolve(cwd, p.project) };
}
function run(args, cwd) {
    // GNU time gives wall, user and max RSS of the process.
    const r = spawnSync("/usr/bin/time", ["-f", "TIME %e %U %M", bin, ...args], {
        cwd,
        encoding: "utf8",
        maxBuffer: 1 << 30,
        env: { ...process.env, TSRS_FAST: "", TSRS_CHECKER_ASSIGNMENT: "" },
    });
    const m = /TIME ([\d.]+) ([\d.]+) (\d+)\s*$/.exec(r.stderr);
    return { stdout: r.stdout, exit: r.status, wall: m ? +m[1] : null, user: m ? +m[2] : null, rss_kb: m ? +m[3] : null };
}

fs.mkdirSync(outDir, { recursive: true });
const projects = cfg.projects.filter((p) => !only.length || only.includes(p.name));
for (const p of projects) {
    const { cwd, config } = loc(p);
    if (!fs.existsSync(config)) {
        console.log(`SKIP ${p.name} (no ${config})`);
        continue;
    }
    const base = ["-p", config, ...FLAGS];
    const cells = [["default", []]];
    for (const n of [1, 4, 16, 32]) cells.push([`c${n}`, ["--checkers", String(n)]]);
    for (let i = 0; i < FAST_REPS; i++) cells.push([`fast#${i}`, ["--fast"]]);
    for (const n of [1, 4, 16, 32]) cells.push([`fastc${n}`, ["--fast", "--checkers", String(n)]]);
    const rec = { project: p.name, cells: {} };
    for (const [label, extra] of cells.filter(([l]) => !ONLY_CELLS || ONLY_CELLS.includes(l))) {
        const r = run([...base, ...extra], cwd);
        fs.writeFileSync(path.join(outDir, `${p.name}.${label}.out`), r.stdout);
        rec.cells[label] = { exit: r.exit, sha: sha(r.stdout), lines: r.stdout.split("\n").length - 1, wall: r.wall, rss_kb: r.rss_kb };
    }
    const pairs = [];
    for (let i = 0; i < PAIRS; i++) {
        const a = run(base, cwd);
        const b = run([...base, "--fast"], cwd);
        pairs.push({ default: [a.wall, a.user, a.rss_kb], fast: [b.wall, b.user, b.rss_kb], fast_sha: sha(b.stdout) });
    }
    rec.pairs = pairs;
    fs.appendFileSync(path.join(outDir, "cells.jsonl"), JSON.stringify(rec) + "\n");
    const d = rec.cells.default;
    const eq = Object.entries(rec.cells).map(([k, v]) => `${k}=${v.sha === d.sha && v.exit === d.exit ? "=" : "X"}`).join(" ");
    console.log(`DONE ${p.name} exit=${d.exit} lines=${d.lines} ${eq}`);
}
console.log("CAPTURE DONE");
