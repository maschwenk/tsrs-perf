// Unit and adversarial soundness tests for `tsrs_incremental::statcache`.

use std::fs::{self, File, FileTimes};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tsrs_compiler::{ProgramOptions, new_compiler_host, new_program};
use tsrs_core::context::Context;
use tsrs_core::tspath;
use tsrs_incremental::statcache::{
    RACY_WINDOW_SECS, SnapshotClock, StatCache, StatDiff, compute_cli_options_hash,
    probe_entry_stat,
};
use tsrs_tsoptions::{ParseConfigHost, ParsedCommandLine};
use tsrs_vfs::FS;

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("tsrs-statcache-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct OsFsWrapper(&'static dyn FS);

impl FS for OsFsWrapper {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.0.use_case_sensitive_file_names()
    }
    fn file_exists(&self, path: &str) -> bool {
        self.0.file_exists(path)
    }
    fn read_file(&self, path: &str) -> Option<String> {
        self.0.read_file(path)
    }
    fn write_file(&self, path: &str, data: &str) -> Result<(), String> {
        self.0.write_file(path, data)
    }
    fn remove(&self, path: &str) -> Result<(), String> {
        self.0.remove(path)
    }
    fn directory_exists(&self, path: &str) -> bool {
        self.0.directory_exists(path)
    }
    fn get_accessible_entries(&self, path: &str) -> tsrs_vfs::Entries {
        self.0.get_accessible_entries(path)
    }
    fn stat(&self, path: &str) -> Option<tsrs_vfs::FileInfo> {
        self.0.stat(path)
    }
    fn append_file(&self, path: &str, data: &str) -> Result<(), String> {
        self.0.append_file(path, data)
    }
    fn chtimes(&self, path: &str, atime: SystemTime, mtime: SystemTime) -> Result<(), String> {
        self.0.chtimes(path, atime, mtime)
    }
    fn realpath(&self, path: &str) -> String {
        self.0.realpath(path)
    }
}

struct ConfigHost {
    fs: Arc<dyn FS>,
    cwd: String,
}

impl ParseConfigHost for ConfigHost {
    fn fs(&self) -> &dyn FS {
        &*self.fs
    }
    fn get_current_directory(&self) -> &str {
        &self.cwd
    }
}

const DEFAULT_LIB: &str = "/lib";

fn load_config_and_program(
    dir: &std::path::Path,
) -> (tsrs_core::P<ParsedCommandLine>, &'static tsrs_compiler::Program, Arc<dyn FS>) {
    let fs: Arc<dyn FS> = Arc::new(OsFsWrapper(tsrs_vfs::osvfs::fs()));
    let cwd = dir.to_str().unwrap().replace('\\', "/");
    let config_path = tspath::combine_paths(&cwd, &["tsconfig.json"]);
    let config_host = ConfigHost { fs: Arc::clone(&fs), cwd: cwd.clone() };
    let (config, errors) = tsrs_tsoptions::get_parsed_command_line_of_config_file(
        &config_path,
        None,
        None,
        &config_host,
        None,
    );
    assert!(errors.is_empty(), "config errors: {errors:?}");
    let config = tsrs_core::P::new(config.expect("valid tsconfig"));
    let host = new_compiler_host(&cwd, Arc::clone(&fs), DEFAULT_LIB, None, None, None);
    let mut opts = ProgramOptions::new(config, host);
    opts.single_threaded = tsrs_core::Tristate::True;
    let program = new_program(&Context::background(), opts).expect("program");
    (config, program, fs)
}

fn write_project(dir: &std::path::Path) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
    fs::write(
        dir.join("tsconfig.json"),
        r#"{"compilerOptions":{"strict":true,"noEmit":true,"incremental":true,"noLib":true,"module":"esnext","moduleResolution":"bundler","target":"es2022","types":[]},"include":["src"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("node_modules/pkg/package.json"),
        r#"{"name":"pkg","types":"./index.d.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("node_modules/pkg/index.d.ts"),
        "export declare function greet(name: string): string;\n",
    )
    .unwrap();
    fs::write(dir.join("src/b.ts"), "export const answer: number = 42;\n").unwrap();
    fs::write(
        dir.join("src/a.ts"),
        "import { answer } from './b';\nimport { greet } from 'pkg';\nexport const msg = greet(answer ? 'a' : 'b');\n",
    )
    .unwrap();
}

#[test]
fn stat_cache_encode_decode_and_corruption_rejection() {
    let dir = scratch_dir("encode-decode");
    write_project(&dir);
    let (config, program, _fs) = load_config_and_program(&dir);
    let build_info = r#"{"version":"test"}"#;
    let clock = SnapshotClock::from_unix_cutoff(i64::MAX / 2, 0);
    let options_hash = compute_cli_options_hash(&config.compiler_options().unwrap());
    let cache =
        StatCache::build_from_program(program, config.get(), build_info, clock, options_hash, None)
            .expect("stat cache built");

    let encoded = cache.encode();
    let decoded = StatCache::decode(&encoded, build_info).expect("valid decode");
    assert_eq!(cache, decoded);

    // Wrong build_info text rejects the cache.
    assert!(StatCache::decode(&encoded, r#"{"version":"other"}"#).is_none());

    // Any single-bit flip fails checksum verification.
    let mut tampered = encoded.clone();
    let mid = tampered.len() / 2;
    tampered[mid] ^= 0x01;
    assert!(StatCache::decode(&tampered, build_info).is_none());

    // Truncated payload rejects cleanly.
    assert!(StatCache::decode(&encoded[..encoded.len() - 1], build_info).is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn stat_cache_racy_clean_guard_never_trusts_recent_files() {
    let dir = scratch_dir("racy-guard");
    write_project(&dir);
    let (config, program, fs) = load_config_and_program(&dir);
    let build_info = r#"{"version":"racy"}"#;
    // Captured right after writing files: every freshly written file is inside RACY_WINDOW_SECS.
    let clock = SnapshotClock::now();
    let options_hash = compute_cli_options_hash(&config.compiler_options().unwrap());
    let cache =
        StatCache::build_from_program(program, config.get(), build_info, clock, options_hash, None)
            .expect("stat cache built");

    // Non-bundled files written within the racy window must NOT carry a trusted stat.
    let a_entry = cache.files.iter().find(|f| f.file_name.ends_with("/src/a.ts")).unwrap();
    assert!(
        a_entry.stat.is_none(),
        "file written within RACY_WINDOW_SECS ({RACY_WINDOW_SECS}s) must have stat=None"
    );

    // Even if we force a clean clock for environment entries, any file with `stat = None` must be
    // reported dirty (never stat-skipped).
    let mut forced = cache.clone();
    forced.package_jsons.clear();
    forced.watched_dirs.clear();
    forced.symlink_dirs.clear();
    let diff = forced.validate_and_diff(
        config.get(),
        &*fs,
        dir.to_str().unwrap(),
        DEFAULT_LIB,
        options_hash,
        true,
    );
    match diff {
        StatDiff::Valid { dirty } => {
            let a_idx =
                forced.files.iter().position(|f| f.file_name.ends_with("/src/a.ts")).unwrap();
            assert!(dirty.contains(&a_idx), "racy file must be marked dirty for content hashing");
        }
        StatDiff::Invalid => panic!("expected Valid diff with dirty racy files"),
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn stat_cache_detects_same_size_mtime_bump_backdated_mtime_delete_recreate_and_config_changes() {
    let dir = scratch_dir("mutations");
    write_project(&dir);
    let (config, program, fs) = load_config_and_program(&dir);
    let build_info = r#"{"version":"mut"}"#;
    // Use a future cutoff so freshly written files are treated as old-clean in this unit test.
    let future_cutoff = SnapshotClock::from_unix_cutoff(i64::MAX / 2, 0);
    let options_hash = compute_cli_options_hash(&config.compiler_options().unwrap());
    let cache = StatCache::build_from_program(
        program,
        config.get(),
        build_info,
        future_cutoff,
        options_hash,
        None,
    )
    .expect("stat cache built");

    let cwd = dir.to_str().unwrap();
    let lib = DEFAULT_LIB;
    let b_idx = cache.files.iter().position(|f| f.file_name.ends_with("/src/b.ts")).unwrap();
    let b_path = dir.join("src/b.ts");

    // 1. Unchanged -> zero dirty files! Also verify `is_still_missing` handles ENOTDIR
    // (probing `src/b.ts/package.json` where `src/b.ts` is a regular file).
    assert!(tsrs_incremental::statcache::is_still_missing(
        b_path.join("package.json").to_str().unwrap()
    ));
    match cache.validate_and_diff(config.get(), &*fs, cwd, lib, options_hash, true) {
        StatDiff::Valid { dirty } => assert!(dirty.is_empty(), "expected 0 dirty, got {dirty:?}"),
        StatDiff::Invalid => panic!("unchanged project must validate"),
    }

    // 2. Same-size edit with bumped mtime -> b.ts dirty.
    let orig_text = fs::read_to_string(&b_path).unwrap();
    let orig_mtime = fs::metadata(&b_path).unwrap().modified().unwrap();
    let same_size_edit = orig_text.replace("42", "99");
    assert_eq!(orig_text.len(), same_size_edit.len());
    fs::write(&b_path, &same_size_edit).unwrap();
    let bumped = orig_mtime + Duration::from_secs(5);
    File::options()
        .write(true)
        .open(&b_path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(bumped))
        .unwrap();
    match cache.validate_and_diff(config.get(), &*fs, cwd, lib, options_hash, true) {
        StatDiff::Valid { dirty } => assert_eq!(dirty, vec![b_idx]),
        StatDiff::Invalid => panic!("single root file edit must remain Valid"),
    }

    // 3. Same-size edit with restored original mtime (Unix ctime catches it!).
    #[cfg(unix)]
    {
        File::options()
            .write(true)
            .open(&b_path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(orig_mtime))
            .unwrap();
        match cache.validate_and_diff(config.get(), &*fs, cwd, lib, options_hash, true) {
            StatDiff::Valid { dirty } => {
                assert_eq!(dirty, vec![b_idx], "ctime must catch backdated mtime");
            }
            StatDiff::Invalid => panic!("single root file edit must remain Valid"),
        }
    }

    // 4. Delete and recreate at the same path with identical content & restored mtime.
    fs::remove_file(&b_path).unwrap();
    fs::write(&b_path, &orig_text).unwrap();
    File::options()
        .write(true)
        .open(&b_path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(orig_mtime))
        .unwrap();
    #[cfg(unix)]
    match cache.validate_and_diff(config.get(), &*fs, cwd, lib, options_hash, true) {
        StatDiff::Valid { dirty } => {
            assert_eq!(dirty, vec![b_idx], "ino/ctime must catch delete+recreate");
        }
        StatDiff::Invalid => panic!("delete+recreate of root file must remain Valid"),
    }

    // 5. `package.json` edit invalidates the environment.
    fs::write(
        dir.join("node_modules/pkg/package.json"),
        r#"{"name":"pkg","types":"./other.d.ts"}"#,
    )
    .unwrap();
    assert!(matches!(
        cache.validate_and_diff(config.get(), &*fs, cwd, lib, options_hash, true),
        StatDiff::Invalid
    ));

    // 6. `tsconfig.json` edit invalidates the environment.
    fs::write(
        dir.join("node_modules/pkg/package.json"),
        r#"{"name":"pkg","types":"./index.d.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("tsconfig.json"),
        r#"{"compilerOptions":{"strict":false,"noEmit":true,"incremental":true,"module":"esnext","moduleResolution":"bundler","target":"es2022","lib":["es2022"],"types":[]},"include":["src"]}"#,
    )
    .unwrap();
    assert!(matches!(
        cache.validate_and_diff(config.get(), &*fs, cwd, lib, options_hash, true),
        StatDiff::Invalid
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn stat_cache_detects_symlink_file_and_directory_retargets() {
    use std::os::unix::fs::symlink;

    let dir = scratch_dir("symlinks");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("targets")).unwrap();
    fs::create_dir_all(dir.join("pkgs/v1")).unwrap();
    fs::create_dir_all(dir.join("pkgs/v2")).unwrap();
    fs::create_dir_all(dir.join("node_modules")).unwrap();

    let fixed_mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let write_fixed = |path: PathBuf, content: &str| {
        fs::write(&path, content).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(fixed_mtime))
            .unwrap();
    };

    write_fixed(dir.join("targets/v1.ts"), "export const val: number = 11;\n");
    write_fixed(dir.join("targets/v2.ts"), "export const val: string = \"\";\n");
    assert_eq!(
        fs::metadata(dir.join("targets/v1.ts")).unwrap().len(),
        fs::metadata(dir.join("targets/v2.ts")).unwrap().len()
    );
    symlink(dir.join("targets/v1.ts"), dir.join("src/link.ts")).unwrap();

    write_fixed(dir.join("pkgs/v1/package.json"), r#"{"name":"sympkg","types":"./index.d.ts"}"#);
    write_fixed(dir.join("pkgs/v1/index.d.ts"), "export declare const dep: number;\n");
    write_fixed(dir.join("pkgs/v2/package.json"), r#"{"name":"sympkg","types":"./index.d.ts"}"#);
    write_fixed(dir.join("pkgs/v2/index.d.ts"), "export declare const dep: string;\n");
    symlink(dir.join("pkgs/v1"), dir.join("node_modules/sympkg")).unwrap();

    fs::write(
        dir.join("src/main.ts"),
        "import { val } from './link';\nimport { dep } from 'sympkg';\nexport const x = [val, dep];\n",
    )
    .unwrap();
    fs::write(
        dir.join("tsconfig.json"),
        r#"{"compilerOptions":{"strict":true,"noEmit":true,"incremental":true,"noLib":true,"module":"esnext","moduleResolution":"bundler","target":"es2022","types":[]},"include":["src"]}"#,
    )
    .unwrap();

    let (config, program, fs) = load_config_and_program(&dir);
    let build_info = r#"{"version":"sym"}"#;
    let future_cutoff = SnapshotClock::from_unix_cutoff(i64::MAX / 2, 0);
    let options_hash = compute_cli_options_hash(&config.compiler_options().unwrap());
    let cache = StatCache::build_from_program(
        program,
        config.get(),
        build_info,
        future_cutoff,
        options_hash,
        None,
    )
    .expect("stat cache built");

    let cwd = dir.to_str().unwrap();
    let lib = DEFAULT_LIB;

    // Symlink entry records both link lstat and target stat.
    let link_stat = probe_entry_stat(dir.join("src/link.ts").to_str().unwrap()).unwrap();
    assert!(link_stat.link.is_some());

    // 1. Retarget file symlink to same-size, same-mtime file -> must be flagged dirty!
    let link_idx = cache.files.iter().position(|f| f.file_name.ends_with("/src/link.ts")).unwrap();
    fs::remove_file(dir.join("src/link.ts")).unwrap();
    symlink(dir.join("targets/v2.ts"), dir.join("src/link.ts")).unwrap();
    match cache.validate_and_diff(config.get(), &*fs, cwd, lib, options_hash, true) {
        StatDiff::Valid { dirty } => {
            assert!(dirty.contains(&link_idx), "retargeted file symlink must be dirty");
        }
        StatDiff::Invalid => {} // Invalid is also sound.
    }

    // Restore file symlink, then retarget symlinked package directory -> must invalidate!
    fs::remove_file(dir.join("src/link.ts")).unwrap();
    symlink(dir.join("targets/v1.ts"), dir.join("src/link.ts")).unwrap();
    fs::remove_file(dir.join("node_modules/sympkg")).unwrap();
    symlink(dir.join("pkgs/v2"), dir.join("node_modules/sympkg")).unwrap();
    assert!(
        matches!(
            cache.validate_and_diff(config.get(), &*fs, cwd, lib, options_hash, true),
            StatDiff::Invalid
        ),
        "retargeted symlinked directory must invalidate stat cache"
    );

    let _ = fs::remove_dir_all(&dir);
}
