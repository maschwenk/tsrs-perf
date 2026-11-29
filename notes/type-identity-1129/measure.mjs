// Run on the lane's box with all five benchmarks prepared. No compiler process is reused.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const home = os.homedir();
const [mode, repetitions = "3", ...requested] = process.argv.slice(2);
const staged = path.join(home, "bench-work/solutions");
const configs = new Map([
  ["t3code-server", "apps/server"], ["mikro-orm", "tests"], ["vscode", "src"],
  ["lobehub", "tsconfig.type-check.json"], ["private", "."],
]);
const projects = requested.length ? requested : [...configs.keys()];
const hash = bytes => createHash("sha256").update(bytes).digest("hex");
const options = ["--noEmit", "--incremental", "false", "--pretty", "false"];
const median = xs => {
  const sorted = [...xs].sort((a, b) => a - b);
  const middle = sorted.length >> 1;
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
};

function invoke(project, arm, flags, off = false) {
  const cwd = project === "private"
    ? JSON.parse(fs.readFileSync(path.join(home, "scorer-state/private-project.json"))).cwd
    : path.join(staged, project);
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "type-identity-"));
  try {
    const bin = path.join(home, "identity-" + arm);
    const perf = path.join(tmp, "perf");
    const time = path.join(tmp, "time");
    const env = { PATH: process.env.PATH, LANG: "C", HOME: tmp, TMPDIR: tmp };
    if (off) env.TSRS_TYPE_IDENT = "0";
    if (arm !== "base" && process.env.IDENTITY_CONSTRUCTION_ONLY === "1") env.TSRS_NESTING = "legacy";
    if (["audit-shadow", "audit-potential"].includes(mode) && arm === "audit") env.TSRS_ANSWER_SHADOW = "1";
    if (mode === "audit-potential" && arm === "audit") env.TSRS_ANSWER_POTENTIAL = "1";
    const run = spawnSync("perf", ["stat", "-x,", "-e", "instructions:u", "-o", perf, "--",
      "/usr/bin/time", "-q", "-f", "%e %U %S %M", "-o", time,
      bin, "-p", configs.get(project), ...options, ...flags],
      { cwd, env, maxBuffer: 256 * 1024 * 1024 });
    // Never print diagnostics, paths or sizes from the private workload.
    if (run.error || ![0, 1, 2].includes(run.status)) throw Error("compiler or counter failed on " + project);
    const err = run.stderr.toString();
    const line = /^IDENTITY_AUDIT (.*)$/m.exec(err);
    if (arm === "audit" && !line) throw Error("missing audit on " + project);
    const groups = Object.fromEntries([...err.matchAll(/^IDENTITY_GROUP (\w+) (\d+) (\d+)$/gm)].map(m => [m[1], [+m[2], +m[3]]]));
    const shared = Object.fromEntries([...(/^IDENTITY_SHARED (.*)$/m.exec(err)?.[1] || "").matchAll(/(\w+)=(\d+)/g)].map(m => [m[1], +m[2]]));
    const potential = Object.fromEntries([...( /^IDENTITY_POTENTIAL (.*)$/m.exec(err)?.[1] || "").matchAll(/(\w+)=(\d+)/g)].map(m => [m[1], +m[2]]));
    const stderr = line ? err.replace(/^IDENTITY_(?:AUDIT|GROUP|SHARED|POTENTIAL) .*\n/gm, "") : err;
    if (stderr || /^(?:error TS50(?:42|57|58)|Version \d)/m.test(run.stdout.toString())) {
      throw Error("compiler setup error on " + project);
    }
    const counter = fs.readFileSync(perf, "utf8").match(/^(\d+),,instructions:u,/m);
    if (!counter) throw Error("missing instruction counter");
    const [wall, user, system, rss] = fs.readFileSync(time, "utf8").trim().split(/\s+/).map(Number);
    if (!(wall > 0 && rss > 0)) throw Error("missing process statistics");
    const audit = line && Object.fromEntries(line[1].split(" ").map(kv => {
      const [k, v] = kv.split("=");
      return [k, Number(v)];
    }));
    return { output: run.status + "|" + hash(run.stdout) + "|" + hash(stderr), instructions: Number(counter[1]), wall, cpu: user + system, rss, audit, groups, shared, potential };
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

for (const project of projects) {
  if (!configs.has(project)) throw Error("unknown project");
  if (["audit", "audit-single", "audit-shadow", "audit-potential"].includes(mode)) {
    const flags = mode !== "audit-single" ? ["--fast", "--checkers", "16"] : ["--fast", "--singleThreaded"];
    const base = invoke(project, "base", flags);
    const trial = invoke(project, "audit", flags);
    const { outer, both, misses, keyed_misses, splits, collisions, hits_checked } = trial.audit;
    if (!(outer > 0 && misses > 0 && hits_checked > 0)) throw Error("empty workload " + project);
    const result = { project, mode, bothPct: 100 * both / outer, missPct: 100 * keyed_misses / misses,
      sameOutput: base.output === trial.output };
    if (mode === "audit-potential") {
      const {work, saved, hits, disagreed} = trial.potential;
      if (!(work > 0 && saved >= hits && saved <= work && hits >= 0)) throw Error("invalid potential-work sample");
      result.recursiveWorkPct = 100 * saved / work;
      result.potentialHitsPerMissPct = 100 * hits / misses;
      result.agreed = disagreed === 0;
    }
    if (project === "private") {
      result.valid = !splits && !collisions && !trial.shared.disagreed;
      if (trial.shared.hits != null) result.crossCheckerHitsPerMissPct = 100 * trial.shared.hits / (misses + (mode === "audit" ? trial.shared.hits : 0));
    } else {
      Object.assign(result, { splits, collisions, hits_checked, groups: trial.groups, shared: trial.shared });
    }
    console.log(JSON.stringify(result));
    continue;
  }

  const configsByMode = { cost: ["--fast", "--singleThreaded"], off: ["--fast", "--singleThreaded"],
    default: [], fast: ["--fast", "--checkers", "16"] };
  const flags = configsByMode[mode];
  if (!flags || !Number.isInteger(+repetitions) || +repetitions < 1) throw Error("invalid mode or repetitions");
  const results = [];
  // One complete, untimed pair warms the OS file cache. Every build still uses a fresh process and home.
  for (let pair = -1; pair < +repetitions; ++pair) {
    const run = {};
    for (const arm of (pair % 2 === 0 ? ["base", "candidate"] : ["candidate", "base"])) {
      run[arm] = invoke(project, arm, flags, mode === "off" && arm === "candidate");
    }
    if (pair >= 0) results.push(run);
    if (run.base.output !== run.candidate.output) throw Error("output mismatch on " + project);
  }
  for (const metric of ["instructions", "rss", "wall", "cpu"]) {
    const base = median(results.map(r => r.base[metric]));
    const candidate = median(results.map(r => r.candidate[metric]));
    const paired = results.map(r => r.candidate[metric] / r.base[metric]);
    const absolute = project !== "private" || metric === "wall" || metric === "cpu" ? { base, candidate } : {};
    console.log(JSON.stringify({ project, mode, metric, pairs: results.length, ...absolute,
      ratio: median(paired), min: Math.min(...paired), max: Math.max(...paired) }));
  }
}
