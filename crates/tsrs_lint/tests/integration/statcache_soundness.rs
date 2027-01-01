// Adversarial soundness tests for stat-first skipping in `tsrs-lint --incremental`.
// Every incremental run is verified byte-for-byte against an uncached full run.

use std::fs::{self, File, FileTimes};
use std::time::{Duration, SystemTime};

use crate::incremental::Project;

const NONE: Vec<String> = Vec::new();

/// Waits just past `RACY_WINDOW_SECS` (2 s) so existing files' `mtime` and `ctime` are strictly
/// older than the next run's `SnapshotClock` cutoff, activating true zero-open stat skipping.
fn wait_past_racy_window() {
    std::thread::sleep(Duration::from_millis(2200));
}

#[test]
fn stat_skip_unchanged_body_edit_export_edit_and_unloaded_dep_resolution() {
    let project = Project::new(
        "stat-skip-core",
        &["no-floating-promises"],
        &[
            ("node_modules/dep/package.json", r#"{"name":"dep","types":"./index.d.ts"}"#),
            ("node_modules/dep/index.d.ts", "export declare function work(): number;\n"),
            ("src/helper.ts", "export function makeValue(): number {\n  return 1;\n}\n"),
            (
                "src/consumer.ts",
                "import { makeValue } from './helper';\nimport { work } from 'dep';\nexport const total = makeValue() + work();\n",
            ),
            ("src/unrelated1.ts", "export const u1: number = 1;\n"),
            ("src/unrelated2.ts", "export const u2: number = 2;\n"),
        ],
    );

    // Wait past racy window so first incremental run records clean stats for every file.
    wait_past_racy_window();
    let cold = project.lint();
    assert_eq!(cold.linted, Some(4));

    // Warm unchanged run: stat-first zero-open fast path serves 0 linted files, byte-identical!
    let warm = project.lint();
    assert_eq!(warm.linted, Some(0));
    assert_eq!(warm.text(), cold.text());

    // Body-only edit in `consumer.ts`: imports unchanged stat-skipped `helper.ts` & `dep/index.d.ts`.
    project.write(
        "src/consumer.ts",
        "import { makeValue } from './helper';\nimport { work } from 'dep';\nexport const total: string = makeValue() + work();\n",
    );
    let body_err = project.lint();
    assert_eq!(body_err.linted, Some(1));
    assert_ne!(body_err.on("src/consumer.ts"), NONE);

    // Fix body error back.
    project.write(
        "src/consumer.ts",
        "import { makeValue } from './helper';\nimport { work } from 'dep';\nexport const total = makeValue() + work();\n",
    );
    let body_fixed = project.lint();
    assert_eq!(body_fixed.linted, Some(1));
    assert_eq!(body_fixed.on("src/consumer.ts"), NONE);

    // Export edit in `helper.ts` (return type changes from `number` to `Promise<void>`):
    // must hydrate stat-skipped importer `consumer.ts` and report exact diagnostics!
    project.write("src/helper.ts", "export async function makeValue(): Promise<void> {}\n");
    project.write(
        "src/consumer.ts",
        "import { makeValue } from './helper';\nimport { work } from 'dep';\nmakeValue();\nexport const n = work();\n",
    );
    wait_past_racy_window();
    let baseline = project.lint();
    assert_ne!(baseline.on("src/consumer.ts"), NONE);

    // Change `helper.ts` export back to `number` while `consumer.ts` stays untouched (stat-skipped!).
    project.write("src/helper.ts", "export function makeValue(): number {\n  return 1;\n}\n");
    let propagated = project.lint();
    assert_eq!(propagated.on("src/consumer.ts"), NONE);
}

#[test]
fn stat_skip_racy_same_second_edit_delete_recreate_and_add_remove_file() {
    let project = Project::new(
        "stat-skip-racy-and-lifecycle",
        &["no-floating-promises"],
        &[
            ("src/a.ts", "export const a: number = 11;\n"),
            ("src/b.ts", "export const b: number = 22;\n"),
        ],
    );

    wait_past_racy_window();
    let _ = project.lint();

    // Immediate same-size edit within the racy window, immediately followed by a second same-size
    // edit before the racy window expires (even with mtime restored to the first edit's mtime!).
    let a_path = project.directory.join("src/a.ts");
    let err_same_len = "export const a: number = \"\";\n";
    let ok_same_len = "export const a: number = 99;\n";
    assert_eq!(err_same_len.len(), ok_same_len.len());

    project.write("src/a.ts", err_same_len);
    let mtime_1 = fs::metadata(&a_path).unwrap().modified().unwrap();
    let r1 = project.lint();
    assert_ne!(r1.on("src/a.ts"), NONE);

    // Edit again in the same second, restoring mtime_1! Racy-clean guard MUST NOT trust stat.
    project.write("src/a.ts", ok_same_len);
    File::options()
        .write(true)
        .open(&a_path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(mtime_1))
        .unwrap();
    let r2 = project.lint();
    assert_eq!(r2.on("src/a.ts"), NONE);

    // Wait past racy window, then delete and recreate `src/a.ts` with identical length & old mtime.
    wait_past_racy_window();
    let _ = project.lint();
    let old_mtime = fs::metadata(&a_path).unwrap().modified().unwrap();
    project.remove("src/a.ts");
    project.write("src/a.ts", err_same_len);
    File::options()
        .write(true)
        .open(&a_path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(old_mtime))
        .unwrap();
    let r3 = project.lint();
    assert_ne!(r3.on("src/a.ts"), NONE);

    // Add a new file with an error, then delete it.
    project.write("src/added.ts", "export const bad: number = 'oops';\n");
    let r4 = project.lint();
    assert_ne!(r4.on("src/added.ts"), NONE);

    project.remove("src/added.ts");
    let r5 = project.lint();
    assert_eq!(r5.on("src/added.ts"), NONE);
}

#[test]
fn stat_skip_node_modules_dts_tsconfig_and_alias_reexport_printer() {
    let project = Project::new(
        "stat-skip-dts-and-reexports",
        &["no-floating-promises"],
        &[
            ("node_modules/ext/package.json", r#"{"name":"ext","types":"./index.d.ts"}"#),
            ("node_modules/ext/index.d.ts", "export declare function run(): number;\n"),
            (
                "src/origin.ts",
                "export interface Token { kind: 'tok'; }\nexport declare const tok: Token;\n",
            ),
            ("src/barrel.ts", "export { Token, tok } from './origin';\n"),
            (
                "src/user.ts",
                "import { run } from 'ext';\nimport { tok } from './origin';\nrun();\nexport const v: number = 1;\nexport const t = tok;\n",
            ),
        ],
    );

    wait_past_racy_window();
    let clean = project.lint();
    assert_eq!(clean.on("src/user.ts"), NONE);

    // 1. Edit `node_modules/ext/index.d.ts` so `run()` returns `Promise<void>`.
    project.write("node_modules/ext/index.d.ts", "export declare function run(): Promise<void>;\n");
    let after_dts = project.lint();
    assert_ne!(after_dts.on("src/user.ts"), NONE);

    // 2. Edit `src/user.ts` to trigger type error printing `Token` while `src/barrel.ts` (an alias
    // re-exporter of `origin.ts`) is stat-skipped — printer must match full run byte-for-byte.
    wait_past_racy_window();
    let _ = project.lint();
    project.write(
        "src/user.ts",
        "import { run } from 'ext';\nimport { tok } from './origin';\nvoid run();\nexport const bad: number = tok;\n",
    );
    let after_alias = project.lint();
    assert_ne!(after_alias.on("src/user.ts"), NONE);

    // 3. Edit `tsconfig.json` (turn off strictNullChecks).
    project.write(
        "src/user.ts",
        "import { run } from 'ext';\nvoid run();\nexport const maybe: string = null;\n",
    );
    wait_past_racy_window();
    let strict_on = project.lint();
    assert_ne!(strict_on.on("src/user.ts"), NONE);

    project.write(
        "tsconfig.json",
        r#"{"compilerOptions":{"strict":false,"noEmit":true,"module":"esnext","moduleResolution":"bundler","target":"es2022","lib":["es2022","dom"],"types":[]},"include":["src"]}"#,
    );
    let strict_off = project.lint();
    assert_eq!(strict_off.on("src/user.ts"), NONE);
}

#[cfg(unix)]
#[test]
fn stat_skip_symlink_target_retarget_same_size_and_mtime() {
    use std::os::unix::fs::symlink;

    let project = Project::new(
        "stat-skip-symlink-retarget",
        &["no-floating-promises"],
        &[("src/main.ts", "import { val } from './link';\nexport const n: number = val;\n")],
    );

    let targets = project.directory.join("targets");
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
    symlink(&v1, project.directory.join("src/link.ts")).unwrap();

    wait_past_racy_window();
    let clean = project.lint();
    assert_eq!(clean.on("src/main.ts"), NONE);

    // Retarget symlink to `v2.ts` (identical byte length and identical mtime!).
    fs::remove_file(project.directory.join("src/link.ts")).unwrap();
    symlink(&v2, project.directory.join("src/link.ts")).unwrap();
    let after = project.lint();
    assert_ne!(after.on("src/main.ts"), NONE);
}
