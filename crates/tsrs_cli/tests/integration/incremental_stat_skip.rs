// End-to-end soundness tests for stat-first skipping in `tsrs --noEmit --incremental`.
// Compares incremental runs byte-for-byte (stdout + exit code) against uncached `tsrs --noEmit`.

use std::fs::{self, File, FileTimes};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

fn wait_past_racy_window() {
    std::thread::sleep(Duration::from_millis(2200));
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("tsrs-cli-stat-skip-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_file(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn run_tsrs(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_tsrs"))
        .args(args)
        .args(["--pretty", "false"])
        .current_dir(dir)
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
}

fn assert_matches_uncached(dir: &Path) -> (Option<i32>, String) {
    let inc = run_tsrs(dir, &["--noEmit", "--incremental"]);
    let fresh = run_tsrs(dir, &["--noEmit", "--incremental", "false"]);
    assert_eq!(inc, fresh, "incremental output differed from uncached run");
    inc
}

#[test]
fn cli_stat_skip_unchanged_body_export_dts_racy_and_tsconfig() {
    let dir = scratch("e2e");
    write_file(
        &dir,
        "tsconfig.json",
        r#"{"compilerOptions":{"strict":true,"noEmit":true,"incremental":true,"module":"esnext","moduleResolution":"bundler","target":"es2022","lib":["es2022"],"types":[]},"include":["src"]}"#,
    );
    write_file(&dir, "node_modules/libx/package.json", r#"{"name":"libx","types":"./index.d.ts"}"#);
    write_file(&dir, "node_modules/libx/index.d.ts", "export declare const factor: number;\n");
    write_file(&dir, "src/helper.ts", "export const base: number = 10;\n");
    write_file(
        &dir,
        "src/consumer.ts",
        "import { base } from './helper';\nimport { factor } from 'libx';\nexport const total: number = base * factor;\n",
    );
    write_file(&dir, "src/other.ts", "export const other: number = 1;\n");

    wait_past_racy_window();
    // 1. Cold incremental creates both `.tsbuildinfo` and `.tsbuildinfo.statcache`.
    let (code, out) = assert_matches_uncached(&dir);
    assert_eq!(code, Some(0));
    assert_eq!(out, "");
    assert!(dir.join("tsconfig.tsbuildinfo").exists());
    assert!(dir.join("tsconfig.tsbuildinfo.statcache").exists());

    // 2. Warm unchanged (Case 0 zero-open fast path: verify `Parse time: 0.000s`).
    let (code, out) = assert_matches_uncached(&dir);
    assert_eq!(code, Some(0));
    assert_eq!(out, "");
    let (diag_code, diag_out) =
        run_tsrs(&dir, &["--noEmit", "--incremental", "--extendedDiagnostics"]);
    assert_eq!(diag_code, Some(0));
    assert!(
        diag_out.contains("Parse time:") && diag_out.contains("0.000s"),
        "expected Case 0 zero-open fast path (Parse time 0.000s), got:\n{diag_out}"
    );

    // 3. Body edit introducing an error in `consumer.ts` (Case 1 partial program, resolving types
    //    from unchanged `helper.ts` and `node_modules/libx/index.d.ts`).
    write_file(
        &dir,
        "src/consumer.ts",
        "import { base } from './helper';\nimport { factor } from 'libx';\nexport const total: string = base * factor;\n",
    );
    let (code, out) = assert_matches_uncached(&dir);
    assert_ne!(code, Some(0));
    assert!(out.contains("TS2322"), "{out}");

    // 4. Warm unchanged WITH planted error (must still print identical diagnostics!).
    wait_past_racy_window();
    let _ = assert_matches_uncached(&dir);
    let (code_cached_err, out_cached_err) = assert_matches_uncached(&dir);
    assert_ne!(code_cached_err, Some(0));
    assert!(out_cached_err.contains("TS2322"), "{out_cached_err}");

    // 5. Fix `consumer.ts`, wait past racy window, then edit `helper.ts` export (propagates to
    //    stat-skipped `consumer.ts`).
    write_file(
        &dir,
        "src/consumer.ts",
        "import { base } from './helper';\nimport { factor } from 'libx';\nexport const total: number = base * factor;\n",
    );
    wait_past_racy_window();
    let (code, _) = assert_matches_uncached(&dir);
    assert_eq!(code, Some(0));

    write_file(&dir, "src/helper.ts", "export const base: string = \"10\";\n");
    let (code, out) = assert_matches_uncached(&dir);
    assert_ne!(code, Some(0));
    assert!(out.contains("src/consumer.ts"), "{out}");

    // Restore `helper.ts`, then edit `node_modules/libx/index.d.ts`.
    write_file(&dir, "src/helper.ts", "export const base: number = 10;\n");
    wait_past_racy_window();
    let (code, _) = assert_matches_uncached(&dir);
    assert_eq!(code, Some(0));

    write_file(&dir, "node_modules/libx/index.d.ts", "export declare const factor: string;\n");
    let (code, out) = assert_matches_uncached(&dir);
    assert_ne!(code, Some(0));
    assert!(out.contains("src/consumer.ts"), "{out}");

    // Restore `libx`, test racy same-second same-size edit with preserved mtime.
    write_file(&dir, "node_modules/libx/index.d.ts", "export declare const factor: number;\n");
    wait_past_racy_window();
    let _ = assert_matches_uncached(&dir);

    let other_path = dir.join("src/other.ts");
    let err_same = "export const other: number = \"\";\n";
    let ok_same = "export const other: number = 99;\n";
    assert_eq!(err_same.len(), ok_same.len());
    write_file(&dir, "src/other.ts", err_same);
    let mtime = fs::metadata(&other_path).unwrap().modified().unwrap();
    let (code, _) = assert_matches_uncached(&dir);
    assert_ne!(code, Some(0));

    write_file(&dir, "src/other.ts", ok_same);
    File::options()
        .write(true)
        .open(&other_path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(mtime))
        .unwrap();
    let (code, out) = assert_matches_uncached(&dir);
    assert_eq!(code, Some(0));
    assert_eq!(out, "");

    // Delete & recreate with backdated mtime.
    wait_past_racy_window();
    let _ = assert_matches_uncached(&dir);
    let old_mtime = fs::metadata(&other_path).unwrap().modified().unwrap();
    fs::remove_file(&other_path).unwrap();
    write_file(&dir, "src/other.ts", err_same);
    File::options()
        .write(true)
        .open(&other_path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(old_mtime))
        .unwrap();
    let (code, _) = assert_matches_uncached(&dir);
    assert_ne!(code, Some(0));

    // `tsconfig.json` change.
    write_file(&dir, "src/other.ts", "export const other: string = null;\n");
    wait_past_racy_window();
    let (code, _) = assert_matches_uncached(&dir);
    assert_ne!(code, Some(0));
    write_file(
        &dir,
        "tsconfig.json",
        r#"{"compilerOptions":{"strict":false,"noEmit":true,"incremental":true,"module":"esnext","moduleResolution":"bundler","target":"es2022","lib":["es2022"],"types":[]},"include":["src"]}"#,
    );
    let (code, out) = assert_matches_uncached(&dir);
    assert_eq!(code, Some(0));
    assert_eq!(out, "");

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn cli_stat_skip_symlink_retarget_and_cold_non_incremental_no_sidecar() {
    use std::os::unix::fs::symlink;

    let dir = scratch("symlink");
    write_file(
        &dir,
        "tsconfig.json",
        r#"{"compilerOptions":{"strict":true,"noEmit":true,"module":"esnext","moduleResolution":"bundler","target":"es2022","lib":["es2022"],"types":[]},"include":["src"]}"#,
    );
    let targets = dir.join("targets");
    fs::create_dir_all(&targets).unwrap();
    let fixed_mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let v1 = targets.join("v1.ts");
    let v2 = targets.join("v2.ts");
    let t1 = "export const val: number = 11;\n";
    let t2 = "export const val: string = \"\";\n";
    assert_eq!(t1.len(), t2.len());
    for (p, text) in [(&v1, t1), (&v2, t2)] {
        fs::write(p, text).unwrap();
        File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_times(FileTimes::new().set_modified(fixed_mtime))
            .unwrap();
    }
    fs::create_dir_all(dir.join("src")).unwrap();
    symlink(&v1, dir.join("src/link.ts")).unwrap();
    write_file(
        &dir,
        "src/main.ts",
        "import { val } from './link';\nexport const n: number = val;\n",
    );

    // Cold non-incremental run must NOT create any buildinfo or statcache files.
    let (code, out) = run_tsrs(&dir, &["--noEmit"]);
    assert_eq!(code, Some(0));
    assert_eq!(out, "");
    assert!(!dir.join("tsconfig.tsbuildinfo").exists());
    assert!(!dir.join("tsconfig.tsbuildinfo.statcache").exists());

    // Incremental run creates cache, then retargeting symlink to same-size/same-mtime v2 is caught.
    wait_past_racy_window();
    let (code, _) = assert_matches_uncached(&dir);
    assert_eq!(code, Some(0));

    fs::remove_file(dir.join("src/link.ts")).unwrap();
    symlink(&v2, dir.join("src/link.ts")).unwrap();
    let (code, out) = assert_matches_uncached(&dir);
    assert_ne!(code, Some(0));
    assert!(out.contains("TS2322"), "{out}");

    let _ = fs::remove_dir_all(&dir);
}
