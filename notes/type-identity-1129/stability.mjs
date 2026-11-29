// Run on the lane machine. Both inputs are public pinned checkouts.
import { spawnSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const home = os.homedir();
const [arm, project, test = "matrix", policy = "", sort = ""] = process.argv.slice(2);
const bin = path.join(home, "identity-" + arm);
const base = path.join(home, "identity-base");
const trialEnv = {
  ...(policy ? { TSRS_NESTING: policy } : {}),
  ...(sort === "sort" ? { TSRS_TYPE_SORT: "1" } : {}),
};
const rx = project === "rxjs";
if (!rx && project !== "t3code-server") throw Error("unknown project");
const cwd = rx
  ? path.join(home, "identity-corpus/rxjs")
  : path.join(home, "bench-work/solutions/t3code-server");
const config = rx ? "packages/rxjs/tsconfig.json" : "apps/server/tsconfig.json";
const alternate = path.join(path.dirname(config), ".tsrs-identity-order1.json");
const flags = ["--fast", "--noEmit", "--incremental", "false", "--pretty", "false"];
const digest = (x) => createHash("sha256").update(x).digest("hex");

function invoke(binary, args, cap = 0) {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "identity-det-"));
  try {
    const cmd = cap
      ? ["taskset", "-c", cap === 1 ? "0" : "0-" + (cap - 1), binary, ...args]
      : [binary, ...args];
    const p = spawnSync(cmd[0], cmd.slice(1), {
      cwd,
      env: {
        PATH: process.env.PATH,
        HOME: tmp,
        TMPDIR: tmp,
        LANG: "C",
        ...(binary !== base ? trialEnv : {}),
      },
      maxBuffer: 256 * 1024 * 1024,
      timeout: 400000,
    });
    if (p.error || ![0, 1, 2].includes(p.status) || p.stderr.length)
      throw Error("compiler failed on " + project + ": " + (p.error || p.stderr.toString().slice(-1000)));
    const output = p.stdout.toString();
    return {
      raw: output,
      hash: digest(p.status + "\0" + output + "\0" + p.stderr),
      headers: digest(
        output
          .split("\n")
          .filter((s) => /^.+?\(\d+,\d+\): error TS\d+: /.test(s))
          .join("\n")
      ),
    };
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}
function run(binary, n, seed = 0, cap = 0, perm = 0) {
  return invoke(
    binary,
    [
      "-p",
      perm ? alternate : config,
      ...flags,
      "--checkers",
      String(n),
      ...(seed ? ["--checkerAssignment", "random:" + seed] : []),
    ],
    cap
  );
}
function order() {
  const shown = JSON.parse(invoke(base, ["-p", config, "--showConfig"]).raw);
  const files = [...shown.files];
  const mask = (1n << 64n) - 1n;
  let s = 0x9e3779b97f4a7c15n;
  for (let i = files.length - 1; i > 0; i--) {
    s = (s + 0x9e3779b97f4a7c15n) & mask;
    let z = ((s ^ (s >> 30n)) * 0xbf58476d1ce4e5b9n) & mask;
    z = ((z ^ (z >> 27n)) * 0x94d049bb133111ebn) & mask;
    const j = Number((z ^ (z >> 31n)) % BigInt(i + 1));
    [files[i], files[j]] = [files[j], files[i]];
  }
  fs.writeFileSync(
    path.join(cwd, alternate),
    JSON.stringify({
      extends: "./" + path.basename(config),
      ...(shown.references ? { references: shown.references } : {}),
      files,
      include: [],
    }),
    { flag: "wx" }
  );
  const list = (config) =>
    digest(
      invoke(base, ["-p", config, "--listFilesOnly"])
        .raw.trim()
        .split("\n")
        .filter((s) => !s.includes("node_modules/"))
        .sort()
        .join("\n")
    );
  if (list(config) !== list(alternate)) throw Error("different root set");
}
const ref = run(bin, 1),
  expected = arm === "base" ? ref : run(base, 1);
function blocks(text) {
  const map = new Map();
  let key;
  for (const line of text.split("\n")) {
    if (/^.+?\(\d+,\d+\): error TS\d+: /.test(line)) {
      key = line;
      map.set(key, (map.get(key) || "") + line);
    } else if (key && /^\s/.test(line)) map.set(key, map.get(key) + "\n" + line);
  }
  return map;
}
const original = blocks(expected.raw),
  trial = blocks(ref.raw);
const onlyOrig = [...original.keys()].filter((k) => !trial.has(k));
const onlyTrial = [...trial.keys()].filter((k) => !original.has(k));
const altered = [...original.keys()].filter((k) => trial.has(k) && trial.get(k) !== original.get(k));
if (!original.size) throw Error("expected diagnostics on a public variance workload");

console.log(
  JSON.stringify({
    arm,
    project,
    reference: ref.hash,
    sameReference: ref.hash === expected.hash,
    sameHeaders: ref.headers === expected.headers,
    originalHeaders: original.size,
    trialHeaders: trial.size,
    removed: onlyOrig.length,
    added: onlyTrial.length,
    textChanged: altered.length,
    firstChanged: altered[0]?.slice(0, 130),
  })
);
if (test === "order") {
  try {
    order();
    const other = run(bin, 1, 0, 0, 1);
    const a = blocks(ref.raw),
      b = blocks(other.raw);
    const gone = [...a.keys()].filter((k) => !b.has(k));
    const added = [...b.keys()].filter((k) => !a.has(k));
    const textChanged = [...a].filter(([k, v]) => b.has(k) && b.get(k) !== v);
    console.log(
      JSON.stringify({
        arm,
        project,
        gone: gone.length,
        added: added.length,
        textChanged: textChanged.length,
        firstGone: gone[0]?.slice(0, 250),
        firstAdded: added[0]?.slice(0, 250),
        firstChanged: textChanged[0]?.[0].slice(0, 200),
        sameHeaders: ref.headers === other.headers,
      })
    );
  } finally {
    fs.rmSync(path.join(cwd, alternate), { force: true });
  }
} else if (test === "regression") {
  const hist = {};
  let same = 0,
    wrong2375 = 0;
  const target = /registration\.test\.ts\(67,3\): error TS2375/;
  for (let i = 0; i < 20; i++) {
    const r = run(bin, 32);
    hist[r.hash] = (hist[r.hash] ?? 0) + 1;
    same += r.hash === expected.hash;
    wrong2375 += target.test(r.raw);
  }
  console.log(
    JSON.stringify({
      arm,
      project,
      runs: 20,
      matchOriginal: same,
      wrong2375,
      distinct: Object.keys(hist).length,
    })
  );
} else if (test === "probe") {
  for (const [n, seed, cap] of [
    [4, 0, 0],
    [8, 0, 0],
    [16, 1, 0],
    [8, 0, 4],
  ]) {
    const r = run(bin, n, seed, cap);
    console.log(
      JSON.stringify({
        arm,
        project,
        policy,
        sort,
        n,
        seed,
        cap,
        same: r.hash === ref.hash,
        sameBaseline: r.hash === expected.hash,
        headers: r.headers === expected.headers,
      })
    );
  }
} else {
  const cells = [
    [1, 0, 0, 0, 2],
    ...[2, 4, 8, 16, 32].map((n) => [n, 0, 0, 0, 2]),
    ...[4, 16].flatMap((n) => [1, 2, 3].map((seed) => [n, seed, 0, 0, 1])),
    [8, 0, 4, 0, 6],
    [32, 0, 4, 0, 4],
    [16, 0, 2, 0, 4],
    [4, 0, 1, 0, 2],
    [8, 0, 4, 0, 3, true],
    [1, 0, 0, 1, 1],
    [8, 0, 0, 1, 2],
    [8, 0, 4, 1, 3],
  ];
  let different = 0,
    changedHeaders = 0;
  try {
    order();
    for (const [n, seed, cap, perm, reps, load] of cells) {
      const spinners = load
        ? [0, 1].map(() =>
            spawn("taskset", ["-c", "0-3", "sh", "-c", "while :; do :; done"], { stdio: "ignore" })
          )
        : [];
      let matched = true,
        headers = true;
      try {
        for (let i = 0; i < reps && matched; i++) {
          const r = run(bin, n, seed, cap, perm);
          matched = r.hash === ref.hash;
          headers = r.headers === ref.headers;
        }
      } finally {
        for (const p of spinners) p.kill("SIGKILL");
      }
      different += !matched;
      changedHeaders += !headers;
      console.log(JSON.stringify({ arm, project, n, seed, cap, perm, load: !!load, matched, headers }));
    }
  } finally {
    fs.rmSync(path.join(cwd, alternate), { force: true });
  }
  console.log(JSON.stringify({ arm, project, cells: cells.length, different, changedHeaders }));
}
