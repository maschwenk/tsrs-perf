#!/usr/bin/env node
// Checks the compile-fail fixtures in crates/<crate>/tests/compile_fail: each file is built as the library of a
// throwaway crate that depends on <crate> (and tsrs_core), and must fail with the error code its first line names
// (`// compile-fail: E0505`) or build (`// compiles`, the control that shows the fixture itself is well formed).
// Usage: node tools/compile-fail.mjs [target dir]   (a cargo build; run it where builds run, not on a loaded laptop)
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const repo = path.resolve(path.dirname(new URL(import.meta.url).pathname), '..');
const target = process.argv[2] ?? path.join(os.tmpdir(), 'tsrs-compile-fail-target');
const crates = path.join(repo, 'crates');
let failed = 0;
for (const crateName of fs.readdirSync(crates).sort()) {
  const dir = path.join(crates, crateName, 'tests', 'compile_fail');
  if (!fs.existsSync(dir)) continue;
  const deps = [...new Set([crateName, 'tsrs_core'])]
    .map((c) => `${c} = { path = ${JSON.stringify(path.join(crates, c))} }\n`)
    .join('');
  for (const name of fs.readdirSync(dir).filter((f) => f.endsWith('.rs')).sort()) {
    const src = fs.readFileSync(path.join(dir, name), 'utf8');
    const first = src.split('\n', 1)[0];
    const expect = first.match(/^\/\/ compile-fail: (E\d{4})$/)?.[1] ?? (first === '// compiles' ? null : undefined);
    const label = `${crateName}/${name}`;
    if (expect === undefined) {
      console.log(`BAD ${label}: first line must be "// compile-fail: E0nnn" or "// compiles"`);
      failed++;
      continue;
    }
    const crate = fs.mkdtempSync(path.join(os.tmpdir(), 'tsrs-cf-'));
    fs.mkdirSync(path.join(crate, 'src'));
    fs.writeFileSync(path.join(crate, 'src', 'lib.rs'), src);
    fs.writeFileSync(
      path.join(crate, 'Cargo.toml'),
      `[package]\nname = "compile_fail_fixture"\nversion = "0.0.0"\nedition = "2024"\n\n[dependencies]\n${deps}\n[workspace]\n`,
    );
    fs.copyFileSync(path.join(repo, 'Cargo.lock'), path.join(crate, 'Cargo.lock'));
    fs.copyFileSync(path.join(repo, 'rust-toolchain.toml'), path.join(crate, 'rust-toolchain.toml'));
    let out = '';
    let ok = true;
    try {
      execFileSync('cargo', ['check', '--quiet', '--message-format', 'short'], {
        cwd: crate,
        env: { ...process.env, CARGO_TARGET_DIR: target },
        stdio: ['ignore', 'pipe', 'pipe'],
      });
    } catch (e) {
      ok = false;
      out = `${e.stdout ?? ''}${e.stderr ?? ''}`;
    }
    const pass = expect === null ? ok : !ok && out.includes(`error[${expect}]`);
    console.log(`${pass ? 'pass' : 'FAIL'} ${label}${expect ? ` (${expect})` : ' (compiles)'}`);
    if (!pass) {
      console.log(out.split('\n').filter((l) => l.includes('error')).slice(0, 5).join('\n'));
      failed++;
    }
  }
}
process.exit(failed ? 1 : 0);
