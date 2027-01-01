//! Stat-first file-graph cache for warm `--incremental` runs.
//!
//! Stores per-file filesystem metadata (`size`, `mtime`, and on Unix `ctime`, `dev`, `ino`, plus
//! symlink `lstat` metadata), directory/config/package.json validation entries, and the cached
//! import/reference graph in a compact binary sidecar file bound to `.tsbuildinfo` via its
//! 128-bit xxh3 hash.
//!
//! Soundness invariants:
//! - Racy-clean guard: a file's stat is only trusted if its `mtime` (and `ctime` on Unix) is
//!   strictly older than `scan_start - RACY_WINDOW_SECS` (2 s). Files modified within or after the
//!   racy window are recorded with `stat = None` and always re-read and content-hashed.
//! - Symlinks: `lstat` is used as the single probe syscall for regular files; symlinks additionally
//!   record both link `lstat` and target `stat`, and symlinked ancestor directories are tracked
//!   explicitly so retargeting a symlink (even to a same-size/same-mtime or hardlinked target)
//!   always invalidates.
//! - Graph & environment integrity: root file list hash, tsconfig/extended config content hashes,
//!   existing/missing `package.json` states, symlinked ancestor directories, and non-root parent /
//!   `node_modules` directories are all verified before trusting any stat-skipped file.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use bitflags::bitflags;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_ast::{self as ast, SourceFile, SourceFileMetaData, SymbolFlags};
use tsrs_checker::Program as _;
use tsrs_compiler::partial::{PartialFileSpec, PartialRedirectSpec, StatStubGraph};
use tsrs_compiler::{Program as CompilerProgram, worker_pool};
use tsrs_core::tspath::{self, Path};
use tsrs_core::{ModuleKind, P, ResolutionMode, ScriptKind};
use tsrs_tsoptions::ParsedCommandLine;
use tsrs_vfs::FS;
use xxhash_rust::xxh3::{Xxh3, xxh3_64, xxh3_128};

const MAGIC: &[u8; 8] = b"tsrstat1";
/// Conservative racy-clean margin in seconds (covers 1 s coarse FS timestamps + kernel clock skew).
pub const RACY_WINDOW_SECS: i64 = 2;

/// Upper bound on declaration-file dependencies eagerly pulled into the augmentation shell.
const MAX_AUGMENTATION_SHELL: usize = 512;

/// Wall-clock timestamp captured BEFORE scanning/reading any files for an incremental run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotClock {
    pub cutoff_secs: i64,
    pub cutoff_nanos: u32,
}

impl SnapshotClock {
    pub fn now() -> SnapshotClock {
        let Ok(dur) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return SnapshotClock { cutoff_secs: 0, cutoff_nanos: 0 };
        };
        let secs = i64::try_from(dur.as_secs()).unwrap_or(0);
        SnapshotClock {
            cutoff_secs: secs.saturating_sub(RACY_WINDOW_SECS),
            cutoff_nanos: dur.subsec_nanos(),
        }
    }

    pub fn from_unix_cutoff(cutoff_secs: i64, cutoff_nanos: u32) -> SnapshotClock {
        SnapshotClock { cutoff_secs, cutoff_nanos }
    }
}

/// Cross-platform file metadata fingerprint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileStat {
    pub size: u64,
    pub mtime_secs: i64,
    pub mtime_nanos: u32,
    pub ctime_secs: i64,
    pub ctime_nanos: u32,
    pub dev: u64,
    pub ino: u64,
}

impl FileStat {
    fn from_metadata(md: &std::fs::Metadata) -> Option<FileStat> {
        let mtime = md.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        let mtime_secs = i64::try_from(mtime.as_secs()).ok()?;
        let mtime_nanos = mtime.subsec_nanos();
        #[cfg(unix)]
        let (ctime_secs, ctime_nanos, dev, ino) = {
            use std::os::unix::fs::MetadataExt;
            (md.ctime(), u32::try_from(md.ctime_nsec()).unwrap_or(0), md.dev(), md.ino())
        };
        #[cfg(not(unix))]
        let (ctime_secs, ctime_nanos, dev, ino) = (0, 0, 0, 0);
        Some(FileStat {
            size: md.len(),
            mtime_secs,
            mtime_nanos,
            ctime_secs,
            ctime_nanos,
            dev,
            ino,
        })
    }

    /// Returns `true` iff this stat's `mtime` (and `ctime` on Unix) is strictly before the cutoff.
    pub fn is_clean_before(self, cutoff_secs: i64, cutoff_nanos: u32) -> bool {
        if self.mtime_secs <= 0 || cutoff_secs <= 0 {
            return false;
        }
        let mtime_ok = (self.mtime_secs, self.mtime_nanos) < (cutoff_secs, cutoff_nanos);
        if !mtime_ok {
            return false;
        }
        #[cfg(unix)]
        {
            if self.ctime_secs <= 0 {
                return false;
            }
            (self.ctime_secs, self.ctime_nanos) < (cutoff_secs, cutoff_nanos)
        }
        #[cfg(not(unix))]
        {
            true
        }
    }
}

/// Metadata for a regular file or symlink-to-file (or directory / symlink-to-directory).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryStat {
    /// Target file/directory metadata.
    pub file: FileStat,
    /// Present iff the path itself is a symlink (stores the symlink's own `lstat`).
    pub link: Option<FileStat>,
}

impl EntryStat {
    pub fn is_clean_before(self, cutoff_secs: i64, cutoff_nanos: u32) -> bool {
        #[cfg(not(unix))]
        if self.link.is_some() {
            return false;
        }
        self.file.is_clean_before(cutoff_secs, cutoff_nanos)
            && self.link.is_none_or(|l| l.is_clean_before(cutoff_secs, cutoff_nanos))
    }
}

/// Probes a regular file or symlink-to-regular-file in 1 syscall for regular files (2 for symlinks).
#[expect(
    clippy::filetype_is_file,
    reason = "must distinguish regular files from symlinks, directories, and special files"
)]
pub fn probe_entry_stat(path: &str) -> Option<EntryStat> {
    let md = std::fs::symlink_metadata(path).ok()?;
    let ft = md.file_type();
    if ft.is_file() {
        return Some(EntryStat { file: FileStat::from_metadata(&md)?, link: None });
    }
    if ft.is_symlink() {
        let link = FileStat::from_metadata(&md)?;
        let target_md = std::fs::metadata(path).ok()?;
        if !target_md.file_type().is_file() {
            return None;
        }
        return Some(EntryStat { file: FileStat::from_metadata(&target_md)?, link: Some(link) });
    }
    None
}

/// Probes a directory or symlink-to-directory.
pub fn probe_dir_stat(path: &str) -> Option<EntryStat> {
    let md = std::fs::symlink_metadata(path).ok()?;
    let ft = md.file_type();
    if ft.is_dir() {
        return Some(EntryStat { file: FileStat::from_metadata(&md)?, link: None });
    }
    if ft.is_symlink() {
        let link = FileStat::from_metadata(&md)?;
        let target_md = std::fs::metadata(path).ok()?;
        if !target_md.file_type().is_dir() {
            return None;
        }
        return Some(EntryStat { file: FileStat::from_metadata(&target_md)?, link: Some(link) });
    }
    None
}

/// Returns `true` iff `path` definitely does not exist (`NotFound` or `NotADirectory` when a
/// parent component is a regular file, e.g. probing `foo.js/package.json`).
pub fn is_still_missing(path: &str) -> bool {
    matches!(
        std::fs::symlink_metadata(path),
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
    )
}

bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct CachedFileFlags: u16 {
        const IS_DECLARATION_FILE             = 1 << 0;
        const IS_DEFAULT_LIB                  = 1 << 1;
        const IS_BUNDLED_LIB                  = 1 << 2;
        const IS_FOUND_SEARCHING_NODE_MODULES = 1 << 3;
        const AFFECTS_GLOBAL_SCOPE            = 1 << 4;
        const IS_EXTERNAL_MODULE              = 1 << 5;
        const IS_EXTERNAL_OR_COMMON_JS_MODULE = 1 << 6;
        const HAS_AMBIENT_MODULES             = 1 << 7;
        const HAS_MODULE_AUGMENTATIONS        = 1 << 8;
        const HAS_GLOBAL_EXPORTS              = 1 << 9;
        const HAS_EXPORTS                     = 1 << 10;
        const HAS_ALIAS_EXPORTS               = 1 << 11;
        const HAS_SYNTAX_OR_BIND_DIAGNOSTICS  = 1 << 12;
        const HAS_CHECK_JS_DIRECTIVE          = 1 << 13;
        const IS_IMPORTED_BY_OTHER            = 1 << 14;
        const IS_AUGMENTATION_TARGET          = 1 << 15;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedFileEntry {
    pub file_name: String,
    pub lib_name: Option<String>,
    /// `None` for bundled libs or files that were within the racy window at snapshot time.
    pub stat: Option<EntryStat>,
    pub flags: CachedFileFlags,
    pub script_kind: ScriptKind,
    pub implied_node_format: ResolutionMode,
    pub package_json_type: String,
    pub package_json_directory: String,
    pub node_count: u32,
    pub text_len: u32,
    pub import_count: u32,
    /// Order-sensitive hash of in-program resolved reference/import targets.
    pub ref_order_hash: u64,
    /// Sorted unique in-program target indices resolved via `resolved_modules`.
    pub module_import_targets: Vec<u32>,
    /// Sorted unique extra in-program target indices (triple-slash, type/lib directives).
    pub extra_ref_targets: Vec<u32>,
}

impl CachedFileEntry {
    /// Whether this file must always be parsed and bound in any partial program (globals, scripts,
    /// ambient modules, module augmentations and their direct targets, libs, JS, syntax/bind errors).
    pub fn must_always_load(&self) -> bool {
        self.flags.intersects(
            CachedFileFlags::IS_DEFAULT_LIB
                | CachedFileFlags::IS_BUNDLED_LIB
                | CachedFileFlags::AFFECTS_GLOBAL_SCOPE
                | CachedFileFlags::HAS_AMBIENT_MODULES
                | CachedFileFlags::HAS_MODULE_AUGMENTATIONS
                | CachedFileFlags::IS_AUGMENTATION_TARGET
                | CachedFileFlags::HAS_GLOBAL_EXPORTS
                | CachedFileFlags::HAS_SYNTAX_OR_BIND_DIAGNOSTICS
                | CachedFileFlags::HAS_CHECK_JS_DIRECTIVE,
        ) || (!self.flags.contains(CachedFileFlags::IS_EXTERNAL_MODULE)
            && self.script_kind != ScriptKind::JSON)
            || !matches!(self.script_kind, ScriptKind::TS | ScriptKind::TSX | ScriptKind::JSON)
    }

    pub fn to_partial_spec(&self, cwd: &str, case_sensitive: bool) -> PartialFileSpec {
        let path = tspath::to_path(&self.file_name, cwd, case_sensitive);
        PartialFileSpec {
            file_name: self.file_name.clone(),
            path,
            is_declaration_file: self.flags.contains(CachedFileFlags::IS_DECLARATION_FILE),
            is_default_lib: self.flags.contains(CachedFileFlags::IS_DEFAULT_LIB),
            lib_name: self.lib_name.clone(),
            is_found_searching_node_modules: self
                .flags
                .contains(CachedFileFlags::IS_FOUND_SEARCHING_NODE_MODULES),
            script_kind: self.script_kind,
            metadata: SourceFileMetaData {
                package_json_type: self.package_json_type.clone(),
                package_json_directory: self.package_json_directory.clone(),
                implied_node_format: self.implied_node_format,
            },
            node_count: self.node_count,
            text_len: self.text_len,
            import_count: self.import_count,
            has_exports: self.flags.contains(CachedFileFlags::HAS_EXPORTS),
            has_alias_exports: self.flags.contains(CachedFileFlags::HAS_ALIAS_EXPORTS),
            ref_order_hash: self.ref_order_hash,
        }
    }
}

/// Cached package-deduplicated redirect entry (file alias -> canonical target file index).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedRedirectEntry {
    pub file_name: String,
    pub target_index: u32,
    pub redirect_index: u32,
    pub is_found_searching_node_modules: bool,
    pub stat: Option<EntryStat>,
}

/// Complete stat-first sidecar cache paired with one `.tsbuildinfo`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatCache {
    pub build_info_hash: u128,
    pub cutoff_secs: i64,
    pub cutoff_nanos: u32,
    pub cwd: String,
    pub default_lib_path: String,
    pub case_sensitive: bool,
    pub root_files_hash: u128,
    pub options_hash: u128,
    pub config_files: Vec<(String, u128)>,
    pub package_jsons: Vec<(String, Option<EntryStat>)>,
    pub missing_package_jsons: Vec<String>,
    pub symlink_dirs: Vec<(String, Option<EntryStat>)>,
    pub watched_dirs: Vec<(String, Option<EntryStat>)>,
    pub redirects: Vec<CachedRedirectEntry>,
    pub implicit_targets: Vec<u32>,
    /// True iff the paired `.tsbuildinfo` was written with zero errors, zero pending checks,
    /// zero changed files, and zero per-file semantic diagnostics (enables zero-JSON-parse Case 0).
    pub clean_zero_errors: bool,
    pub total_lines: u64,
    pub total_identifiers: u64,
    pub total_symbols: u64,
    pub files: Vec<CachedFileEntry>,
}

/// Outcome of validating a [`StatCache`] against the live filesystem.
#[derive(Debug)]
pub enum StatDiff {
    /// Environment/config/root-set/package.json/directory state changed or was racy: do full load.
    Invalid,
    /// All environment invariants hold; `dirty` lists the file indices whose stat mismatched or
    /// was within the racy window. `dirty.is_empty()` means zero files changed on disk.
    Valid { dirty: Vec<usize> },
}

/// Computes the canonical hash of a `ParsedCommandLine`'s ordered root file names.
pub fn hash_root_files(file_names: &[String]) -> u128 {
    let mut hash = Xxh3::new();
    hash.update(&(file_names.len() as u64).to_le_bytes());
    for name in file_names {
        hash.update(&(name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
    }
    hash.digest128()
}

/// Computes the environment/mode hash for CLI `tsrs --incremental` stat caches.
pub fn compute_cli_options_hash(options: &tsrs_core::CompilerOptions) -> u128 {
    let mut normalized = options.clone();
    normalized.diagnostics = tsrs_core::Tristate::Unknown;
    normalized.extended_diagnostics = tsrs_core::Tristate::Unknown;
    normalized.pretty = tsrs_core::Tristate::Unknown;
    normalized.single_threaded = tsrs_core::Tristate::Unknown;
    normalized.checkers = None;
    let mut h = Xxh3::new();
    h.update(b"tsrs-cli-stat-v2\0");
    h.update(crate::buildinfo::TSRS_VERSION.as_bytes());
    h.update(&[
        u8::from(tsrs_core::fast::enabled()),
        u8::from(tsrs_core::lazymembers::enabled()),
        u8::from(tsrs_compiler::lazy_dts_allowed()),
        u8::from(tsrs_core::compat::go_compatible_history()),
        u8::from(tsrs_core::compat::fast_union_traversal()),
    ]);
    h.update(format!("{normalized:?}").as_bytes());
    h.digest128()
}

/// Collects and hashes `config.config_name()` and all `config.extended_source_files()`.
pub fn hash_config_files(config: &ParsedCommandLine, fs: &dyn FS) -> Option<Vec<(String, u128)>> {
    let name = config.config_name();
    if name.is_empty() {
        return None;
    }
    let mut paths: Vec<String> =
        std::iter::once(name.to_owned()).chain(config.extended_source_files()).collect();
    paths.sort_unstable();
    paths.dedup();
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        let text = fs.read_file(&path)?;
        out.push((path, xxh3_128(text.as_bytes())));
    }
    Some(out)
}

/// Companion sidecar path for a given `.tsbuildinfo` path.
pub fn stat_cache_path_for(build_info_path: &FsPath) -> PathBuf {
    let mut os = build_info_path.as_os_str().to_owned();
    os.push(".statcache");
    PathBuf::from(os)
}

/// Reads and decodes a `StatCache` bound to `build_info_text`.
pub fn read_stat_cache(path: &FsPath, build_info_text: &str) -> Option<StatCache> {
    let bytes = std::fs::read(path).ok()?;
    StatCache::decode(&bytes, build_info_text)
}

/// Atomically writes `cache` to `path` via temp file + rename.
pub fn write_stat_cache(path: &FsPath, cache: &StatCache) -> std::io::Result<()> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    tmp.push(format!(".{}-{count}.tmp", std::process::id()));
    let bytes = cache.encode();
    let res = std::fs::write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

impl StatCache {
    /// Updates `build_info_hash` and `clean_zero_errors` after `.tsbuildinfo` has been marshaled.
    pub fn set_build_info_meta(&mut self, build_info_text: &str, clean_zero_errors: bool) {
        self.build_info_hash = xxh3_128(build_info_text.as_bytes());
        self.clean_zero_errors = clean_zero_errors;
    }

    /// Builds a `StatCache` from a finished `Program` (full or partial).
    /// Returns `None` if the program uses features excluded from stat-first skipping
    /// (content mappers, project references, redirects, missing files, or processing/program errors).
    pub fn build_from_program(
        program: &'static CompilerProgram,
        config: &ParsedCommandLine,
        build_info_text: &str,
        clock: SnapshotClock,
        options_hash: u128,
        previous: Option<&StatCache>,
    ) -> Option<StatCache> {
        if program.content_mapper_project().is_some()
            || !config.content_mappers().is_empty()
            || !config.resolved_project_reference_paths().is_empty()
            || program.has_processing_diagnostics()
            || !program.get_missing_files().is_empty()
            || !program.get_program_diagnostics().is_empty()
        {
            return None;
        }
        let host = program.host();
        let fs = host.fs();
        let config_files = hash_config_files(config, fs)?;
        let cwd = host.get_current_directory().to_owned();
        let default_lib_path =
            tspath::get_normalized_absolute_path(host.default_library_path(), &cwd);
        let case_sensitive = fs.use_case_sensitive_file_names();
        let root_files_hash = hash_root_files(config.file_names());
        let build_info_hash = xxh3_128(build_info_text.as_bytes());
        let source_files = program.get_source_files();
        let single_threaded = program.single_threaded();

        let mut path_to_index: FxHashMap<&'static Path, u32> =
            FxHashMap::with_capacity_and_hasher(source_files.len(), rustc_hash::FxBuildHasher);
        for (i, &sf) in source_files.iter().enumerate() {
            path_to_index.insert(sf.get().path(), i as u32);
        }

        let reuse_previous =
            previous.filter(|prev| program.is_partial() && prev.files.len() == source_files.len());

        let build_entry = |(i, &sf): (usize, &P<SourceFile>)| -> CachedFileEntry {
            if sf.is_stat_stub()
                && let Some(prev) = reuse_previous
            {
                let mut entry = prev.files[i].clone();
                // Keep stat only if still strictly before the new clock cutoff.
                if let Some(st) = entry.stat
                    && !st.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos)
                {
                    entry.stat = None;
                }
                entry.flags.remove(CachedFileFlags::IS_IMPORTED_BY_OTHER);
                return entry;
            }
            let file_name = sf.file_name().to_owned();
            let is_bundled = file_name.starts_with("bundled:");
            let lib_file = program.get_default_lib_file(sf.path());
            let is_default_lib = lib_file.is_some();
            let lib_name = lib_file.filter(|l| !l.replaced).map(|l| l.name.clone());

            let stat = if is_bundled {
                None
            } else {
                probe_entry_stat(&file_name)
                    .filter(|st| st.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos))
            };

            tsrs_binder::bind_source_file(sf);
            let is_external = ast::is_external_module(sf);
            let is_ext_or_cjs = ast::is_external_or_common_js_module(sf);
            let affects_global = crate::programtosnapshot::file_affects_global_scope(sf);
            let has_ambient = !sf.ambient_module_names().is_empty()
                || !sf.pattern_ambient_modules().is_empty()
                || (!is_ext_or_cjs
                    && sf
                        .statements()
                        .nodes()
                        .iter()
                        .any(|&stmt| ast::is_module_with_string_literal_name(stmt)));
            let has_augmentations = !sf.module_augmentations().is_empty();
            let has_global_exports = sf.global_exports().is_some_and(|g| !g.is_empty());
            let (has_exports, has_alias_exports) =
                sf.symbol().and_then(|s| s.exports()).map_or((false, false), |exports| {
                    let has_any = !exports.is_empty();
                    let has_alias = exports.entries().iter().any(|&(name, s)| {
                        name == ast::INTERNAL_SYMBOL_NAME_EXPORT_EQUALS
                            || name == ast::INTERNAL_SYMBOL_NAME_EXPORT_STAR
                            || s.flags().intersects(SymbolFlags::Alias | SymbolFlags::ExportStar)
                    });
                    (has_any, has_alias)
                });
            let has_diags = !sf.diagnostics().is_empty()
                || !sf.bind_diagnostics().is_empty()
                || !sf.js_diagnostics().is_empty()
                || !sf.jsdoc_diagnostics().is_empty();
            let mut flags = CachedFileFlags::empty();
            if sf.is_declaration_file.get() {
                flags |= CachedFileFlags::IS_DECLARATION_FILE;
            }
            if is_default_lib {
                flags |= CachedFileFlags::IS_DEFAULT_LIB;
            }
            if is_bundled {
                flags |= CachedFileFlags::IS_BUNDLED_LIB;
            }
            if program.is_found_searching_node_modules(sf.path()) {
                flags |= CachedFileFlags::IS_FOUND_SEARCHING_NODE_MODULES;
            }
            if affects_global {
                flags |= CachedFileFlags::AFFECTS_GLOBAL_SCOPE;
            }
            if is_external {
                flags |= CachedFileFlags::IS_EXTERNAL_MODULE;
            }
            if is_ext_or_cjs {
                flags |= CachedFileFlags::IS_EXTERNAL_OR_COMMON_JS_MODULE;
            }
            if has_ambient {
                flags |= CachedFileFlags::HAS_AMBIENT_MODULES;
            }
            if has_augmentations {
                flags |= CachedFileFlags::HAS_MODULE_AUGMENTATIONS;
            }
            if has_global_exports {
                flags |= CachedFileFlags::HAS_GLOBAL_EXPORTS;
            }
            if has_exports {
                flags |= CachedFileFlags::HAS_EXPORTS;
            }
            if has_alias_exports {
                flags |= CachedFileFlags::HAS_ALIAS_EXPORTS;
            }
            if has_diags {
                flags |= CachedFileFlags::HAS_SYNTAX_OR_BIND_DIAGNOSTICS;
            }
            if sf.check_js_directive.get().is_some() {
                flags |= CachedFileFlags::HAS_CHECK_JS_DIRECTIVE;
            }

            let meta = program.get_source_file_meta_data(sf.path());

            let mut module_import_targets: Vec<u32> = Vec::new();
            if let Some(resolved_map) = program.get_resolved_modules().get(sf.path()) {
                for resolved in resolved_map.values() {
                    if resolved.is_resolved()
                        && let Some(target_sf) =
                            program.get_source_file_for_resolved_module(resolved.resolved_file_name)
                        && let Some(&target_idx) = path_to_index.get(target_sf.path())
                        && target_idx as usize != i
                    {
                        module_import_targets.push(target_idx);
                    }
                }
            }
            // Keep exact `resolved_modules.values()` edge multiplicities (do not dedup) so
            // `tsgo_default_check_slots` and `canonical_check_signature` match a full load.
            module_import_targets.sort_unstable();

            let mut extra_ref_targets: Vec<u32> = Vec::new();
            for &ref_ in sf.referenced_files.get() {
                if let Some(target_sf) = program.get_source_file_from_reference(sf, ref_)
                    && let Some(&target_idx) = path_to_index.get(target_sf.path())
                    && target_idx as usize != i
                    && module_import_targets.binary_search(&target_idx).is_err()
                {
                    extra_ref_targets.push(target_idx);
                }
            }
            if let Some(type_res) = program.get_type_resolutions_in_file().get(sf.path()) {
                for resolved in type_res.values() {
                    if resolved.is_resolved()
                        && let Some(target_sf) =
                            program.get_source_file_for_resolved_module(resolved.resolved_file_name)
                        && let Some(&target_idx) = path_to_index.get(target_sf.path())
                        && target_idx as usize != i
                        && module_import_targets.binary_search(&target_idx).is_err()
                    {
                        extra_ref_targets.push(target_idx);
                    }
                }
            }
            for lib in sf.lib_reference_directives.get() {
                if let Some(name) = tsrs_tsoptions::get_lib_file_name(&lib.file_name) {
                    let lib_full = tspath::combine_paths(&default_lib_path, &[&name]);
                    if let Some(target_sf) = program.get_source_file(&lib_full)
                        && let Some(&target_idx) = path_to_index.get(target_sf.path())
                        && target_idx as usize != i
                        && module_import_targets.binary_search(&target_idx).is_err()
                    {
                        extra_ref_targets.push(target_idx);
                    }
                }
            }
            extra_ref_targets.sort_unstable();
            extra_ref_targets.dedup();
            let ref_order_hash = tsrs_compiler::partial::compute_ref_order_hash_from_program(
                program,
                sf,
                i as u32,
                &default_lib_path,
                &path_to_index,
            );

            CachedFileEntry {
                file_name,
                lib_name,
                stat,
                flags,
                script_kind: sf.script_kind.get(),
                implied_node_format: meta.implied_node_format,
                package_json_type: meta.package_json_type.clone(),
                package_json_directory: meta.package_json_directory.clone(),
                node_count: u32::try_from(sf.node_count.get()).unwrap_or(u32::MAX),
                text_len: u32::try_from(sf.text().len()).unwrap_or(u32::MAX),
                import_count: u32::try_from(sf.imports().len()).unwrap_or(u32::MAX),
                ref_order_hash,
                module_import_targets,
                extra_ref_targets,
            }
        };

        let mut files: Vec<CachedFileEntry> = if single_threaded || source_files.len() < 256 {
            source_files.iter().enumerate().map(build_entry).collect()
        } else {
            worker_pool().install(|| source_files.par_iter().enumerate().map(build_entry).collect())
        };

        // Mark `IS_IMPORTED_BY_OTHER` across all files.
        let mut imported_bitmap = vec![false; files.len()];
        for entry in &files {
            for &dst in &entry.module_import_targets {
                if let Some(slot) = imported_bitmap.get_mut(dst as usize) {
                    *slot = true;
                }
            }
        }
        for (entry, is_imported) in files.iter_mut().zip(imported_bitmap) {
            if is_imported {
                entry.flags |= CachedFileFlags::IS_IMPORTED_BY_OTHER;
            }
        }

        // Mark direct string-literal `declare module '...'` augmentation target files so
        // `Checker::initialize_checker` can merge module augmentations without hitting stubs.
        let mut aug_target_bitmap = vec![false; files.len()];
        for &sf in source_files {
            if sf.is_stat_stub() {
                continue;
            }
            for &aug in sf.module_augmentations() {
                if ast::is_string_literal(aug)
                    && let Some(resolved) =
                        program.get_resolved_module_from_module_specifier(sf, aug)
                    && resolved.is_resolved()
                    && let Some(target_sf) =
                        program.get_source_file_for_resolved_module(resolved.resolved_file_name)
                    && let Some(&target_idx) = path_to_index.get(target_sf.path())
                    && let Some(slot) = aug_target_bitmap.get_mut(target_idx as usize)
                {
                    *slot = true;
                }
            }
        }
        // Also include `.d.ts` dependencies of augmented declaration modules (e.g. barrel
        // `index.d.ts` re-exporting internal declaration files) so `Checker::new_checker`
        // merges module augmentations on Stage 1 without hitting stubs.
        let mut aug_count = aug_target_bitmap.iter().filter(|&&b| b).count();
        let mut aug_q: VecDeque<usize> = aug_target_bitmap
            .iter()
            .enumerate()
            .filter_map(|(idx, &is_t)| is_t.then_some(idx))
            .collect();
        while let Some(idx) = aug_q.pop_front() {
            if aug_count >= MAX_AUGMENTATION_SHELL {
                break;
            }
            let entry = &files[idx];
            if !entry.flags.contains(CachedFileFlags::IS_DECLARATION_FILE) {
                continue;
            }
            for &dst in &entry.module_import_targets {
                let dst = dst as usize;
                if dst < files.len()
                    && files[dst].flags.contains(CachedFileFlags::IS_DECLARATION_FILE)
                    && !aug_target_bitmap[dst]
                {
                    aug_target_bitmap[dst] = true;
                    aug_count += 1;
                    aug_q.push_back(dst);
                    if aug_count >= MAX_AUGMENTATION_SHELL {
                        break;
                    }
                }
            }
        }
        for (entry, is_target) in files.iter_mut().zip(aug_target_bitmap) {
            if is_target {
                entry.flags |= CachedFileFlags::IS_AUGMENTATION_TARGET;
            }
        }

        // Collect implicit JSX runtime / tslib helper targets.
        let mut implicit_set: FxHashSet<u32> = FxHashSet::default();
        if let Some(prev) = reuse_previous {
            implicit_set.extend(prev.implicit_targets.iter().copied());
        }
        for &sf in source_files {
            if sf.is_stat_stub() {
                continue;
            }
            let Some(modules) = program.get_resolved_modules().get(sf.path()) else {
                continue;
            };
            let (jsx_runtime, _) = program.get_jsx_runtime_import_specifier(sf.path());
            let helpers =
                program.get_import_helpers_import_specifier(sf.path()).map_or("", |s| s.text());
            if jsx_runtime.is_empty() && helpers.is_empty() {
                continue;
            }
            for (specifier, resolved) in modules {
                let name = specifier.name();
                if (name == jsx_runtime || name == helpers)
                    && resolved.is_resolved()
                    && let Some(target_sf) =
                        program.get_source_file_for_resolved_module(resolved.resolved_file_name)
                    && let Some(&target_idx) = path_to_index.get(target_sf.path())
                {
                    implicit_set.insert(target_idx);
                }
            }
        }
        let mut implicit_targets: Vec<u32> = implicit_set.into_iter().collect();
        implicit_targets.sort_unstable();

        // Collect package-deduplicated redirect entries.
        let redirects: Vec<CachedRedirectEntry> = if let Some(prev) = reuse_previous {
            prev.redirects
                .iter()
                .map(|r| {
                    let mut entry = r.clone();
                    if let Some(st) = entry.stat
                        && !st.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos)
                    {
                        entry.stat = None;
                    }
                    entry
                })
                .collect()
        } else {
            let raw = program.get_redirect_files();
            let mut out = Vec::with_capacity(raw.len());
            for (file_name, target_path, redirect_index, is_found_searching_node_modules) in raw {
                let &target_index = path_to_index.get(&target_path)?;
                let stat = probe_entry_stat(&file_name)
                    .filter(|s| s.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos));
                out.push(CachedRedirectEntry {
                    file_name,
                    target_index,
                    redirect_index: u32::try_from(redirect_index).ok()?,
                    is_found_searching_node_modules,
                    stat,
                });
            }
            out
        };

        // Collect package.jsons, missing package.jsons, symlink dirs, and watched dirs.
        let (package_jsons, missing_package_jsons, symlink_dirs, watched_dirs) = if let Some(prev) =
            reuse_previous
        {
            let refresh_files = |entries: &[(String, Option<EntryStat>)]| {
                entries
                    .iter()
                    .map(|(p, st)| {
                        let kept = st
                            .filter(|s| s.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos))
                            .or_else(|| {
                                probe_entry_stat(p).filter(|s| {
                                    s.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos)
                                })
                            });
                        (p.clone(), kept)
                    })
                    .collect()
            };
            let refresh_dirs = |entries: &[(String, Option<EntryStat>)]| {
                entries
                    .iter()
                    .map(|(p, st)| {
                        let kept = st
                            .filter(|s| s.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos))
                            .or_else(|| {
                                probe_dir_stat(p).filter(|s| {
                                    s.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos)
                                })
                            });
                        (p.clone(), kept)
                    })
                    .collect()
            };
            (
                refresh_files(&prev.package_jsons),
                prev.missing_package_jsons.clone(),
                refresh_dirs(&prev.symlink_dirs),
                refresh_dirs(&prev.watched_dirs),
            )
        } else {
            collect_environment_entries(program, config, &files, &redirects, clock, single_threaded)
        };

        let (total_lines, total_identifiers, total_symbols) = if let Some(prev) = reuse_previous {
            (prev.total_lines, prev.total_identifiers, prev.total_symbols)
        } else {
            (
                program.line_count() as u64,
                program.identifier_count() as u64,
                program.symbol_count() as u64,
            )
        };

        Some(StatCache {
            build_info_hash,
            cutoff_secs: clock.cutoff_secs,
            cutoff_nanos: clock.cutoff_nanos,
            cwd,
            default_lib_path,
            case_sensitive,
            root_files_hash,
            options_hash,
            config_files,
            package_jsons,
            missing_package_jsons,
            symlink_dirs,
            watched_dirs,
            redirects,
            implicit_targets,
            clean_zero_errors: false,
            total_lines,
            total_identifiers,
            total_symbols,
            files,
        })
    }

    /// Validates environment invariants and stats every tracked file in parallel.
    pub fn validate_and_diff(
        &self,
        config: &ParsedCommandLine,
        fs: &dyn FS,
        cwd: &str,
        default_lib_path: &str,
        options_hash: u128,
        single_threaded: bool,
    ) -> StatDiff {
        if self.cwd != cwd
            || self.default_lib_path != tspath::get_normalized_absolute_path(default_lib_path, cwd)
            || self.case_sensitive != fs.use_case_sensitive_file_names()
            || self.options_hash != options_hash
            || self.root_files_hash != hash_root_files(config.file_names())
        {
            return StatDiff::Invalid;
        }
        let Some(current_configs) = hash_config_files(config, fs) else {
            return StatDiff::Invalid;
        };
        if current_configs != self.config_files {
            return StatDiff::Invalid;
        }

        let cutoff_secs = self.cutoff_secs;
        let cutoff_nanos = self.cutoff_nanos;

        let check_pkg = |(path, expected): &(String, Option<EntryStat>)| -> bool {
            let Some(expected) = *expected else {
                return false;
            };
            expected.is_clean_before(cutoff_secs, cutoff_nanos)
                && probe_entry_stat(path) == Some(expected)
        };
        let check_dir = |(path, expected): &(String, Option<EntryStat>)| -> bool {
            let Some(expected) = *expected else {
                return false;
            };
            expected.is_clean_before(cutoff_secs, cutoff_nanos)
                && probe_dir_stat(path) == Some(expected)
        };

        let check_redirect = |r: &CachedRedirectEntry| -> bool {
            let Some(expected) = r.stat else {
                return false;
            };
            expected.is_clean_before(cutoff_secs, cutoff_nanos)
                && probe_entry_stat(&r.file_name) == Some(expected)
        };

        let env_valid = if single_threaded {
            self.package_jsons.iter().all(check_pkg)
                && self.missing_package_jsons.iter().all(|p| is_still_missing(p))
                && self.symlink_dirs.iter().all(check_dir)
                && self.watched_dirs.iter().all(check_dir)
                && self.redirects.iter().all(check_redirect)
        } else {
            worker_pool().install(|| {
                self.package_jsons.par_iter().all(check_pkg)
                    && self.missing_package_jsons.par_iter().all(|p| is_still_missing(p))
                    && self.symlink_dirs.par_iter().all(check_dir)
                    && self.watched_dirs.par_iter().all(check_dir)
                    && self.redirects.par_iter().all(check_redirect)
            })
        };
        if !env_valid {
            return StatDiff::Invalid;
        }

        let is_dirty = |(idx, entry): (usize, &CachedFileEntry)| -> Option<usize> {
            if entry.flags.contains(CachedFileFlags::IS_BUNDLED_LIB) {
                return None;
            }
            let Some(expected) = entry.stat else {
                return Some(idx);
            };
            if !expected.is_clean_before(cutoff_secs, cutoff_nanos)
                || probe_entry_stat(&entry.file_name) != Some(expected)
            {
                return Some(idx);
            }
            None
        };

        let mut dirty: Vec<usize> = if single_threaded || self.files.len() < 256 {
            self.files.iter().enumerate().filter_map(is_dirty).collect()
        } else {
            worker_pool()
                .install(|| self.files.par_iter().enumerate().filter_map(is_dirty).collect())
        };
        dirty.sort_unstable();
        StatDiff::Valid { dirty }
    }

    /// Updates `stat` and cutoff for files that were stat-dirty (e.g. racy or touched) but verified
    /// content-hash identical, so subsequent warm runs can stat-skip them.
    pub fn refresh_verified_clean(&mut self, indices: &[usize], clock: SnapshotClock) -> bool {
        let mut updated = false;
        for &idx in indices {
            if let Some(entry) = self.files.get_mut(idx)
                && !entry.flags.contains(CachedFileFlags::IS_BUNDLED_LIB)
                && let Some(st) = probe_entry_stat(&entry.file_name)
                    .filter(|s| s.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos))
            {
                entry.stat = Some(st);
                updated = true;
            }
        }
        if updated
            && (clock.cutoff_secs, clock.cutoff_nanos) > (self.cutoff_secs, self.cutoff_nanos)
        {
            self.cutoff_secs = clock.cutoff_secs;
            self.cutoff_nanos = clock.cutoff_nanos;
        }
        updated
    }

    /// Builds the `PartialFileSpec` vector, `PartialRedirectSpec` vector, and `StatStubGraph` for
    /// partial program loading.
    pub fn to_partial_inputs(
        &self,
    ) -> (Vec<PartialFileSpec>, Vec<PartialRedirectSpec>, StatStubGraph) {
        let specs: Vec<PartialFileSpec> =
            self.files.iter().map(|e| e.to_partial_spec(&self.cwd, self.case_sensitive)).collect();
        let redirects: Vec<PartialRedirectSpec> = self
            .redirects
            .iter()
            .map(|r| PartialRedirectSpec {
                file_name: r.file_name.clone(),
                path: tspath::to_path(&r.file_name, &self.cwd, self.case_sensitive),
                target_index: r.target_index,
                redirect_index: r.redirect_index,
                is_found_searching_node_modules: r.is_found_searching_node_modules,
            })
            .collect();
        let mut module_imports = Vec::with_capacity(self.files.len());
        let mut forward = Vec::with_capacity(self.files.len());
        let mut ambient_files = FxHashSet::default();
        let mut file_indices =
            FxHashMap::with_capacity_and_hasher(specs.len(), rustc_hash::FxBuildHasher);
        for (i, (entry, spec)) in self.files.iter().zip(&specs).enumerate() {
            file_indices.insert(spec.path.clone(), i as u32);
            if entry.flags.contains(CachedFileFlags::HAS_AMBIENT_MODULES) {
                ambient_files.insert(i as u32);
            }
            module_imports.push(entry.module_import_targets.clone());
            let mut all = entry.module_import_targets.clone();
            all.extend_from_slice(&entry.extra_ref_targets);
            all.sort_unstable();
            all.dedup();
            forward.push(all);
        }
        let graph = StatStubGraph::new(module_imports, forward, ambient_files, file_indices);
        (specs, redirects, graph)
    }

    /// Returns `(shell, demand)` sets for partial program loading:
    /// - `shell`: global/script/ambient/augmentation/lib/JS files loaded WITHOUT transitively
    ///   closing their module imports (so a global augmentation file importing a huge app graph
    ///   does not force loading thousands of untouched files; any import actually dereferenced
    ///   during checking is hydrated on demand).
    /// - `demand`: `seeds` closed transitively under all forward dependencies.
    pub fn initial_shell_and_demand(
        &self,
        seeds: &[usize],
    ) -> (FxHashSet<usize>, FxHashSet<usize>) {
        let mut shell: FxHashSet<usize> = FxHashSet::default();
        for (i, entry) in self.files.iter().enumerate() {
            if entry.must_always_load() {
                shell.insert(i);
            }
        }
        // Close default/bundled lib files over their `/// <reference lib=...>` chains.
        let mut lib_q: VecDeque<usize> = shell
            .iter()
            .copied()
            .filter(|&i| {
                self.files[i]
                    .flags
                    .intersects(CachedFileFlags::IS_DEFAULT_LIB | CachedFileFlags::IS_BUNDLED_LIB)
            })
            .collect();
        while let Some(idx) = lib_q.pop_front() {
            for &dst in &self.files[idx].extra_ref_targets {
                let dst = dst as usize;
                if dst < self.files.len() && shell.insert(dst) {
                    lib_q.push_back(dst);
                }
            }
        }

        let mut demand: FxHashSet<usize> = FxHashSet::default();
        for &seed in seeds {
            if seed < self.files.len() {
                demand.insert(seed);
            }
        }
        let mut queue: VecDeque<usize> = demand.iter().copied().collect();
        while let Some(idx) = queue.pop_front() {
            let entry = &self.files[idx];
            for &dst in entry.module_import_targets.iter().chain(&entry.extra_ref_targets) {
                let dst = dst as usize;
                if dst < self.files.len() && demand.insert(dst) {
                    queue.push_back(dst);
                }
            }
        }
        (shell, demand)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Writer(Vec::with_capacity(256 + self.files.len() * 96));
        out.0.extend_from_slice(MAGIC);
        out.0.extend_from_slice(&[0; 8]); // checksum placeholder
        out.u128(self.build_info_hash);
        out.i64(self.cutoff_secs);
        out.u32(self.cutoff_nanos);
        out.text(&self.cwd);
        out.text(&self.default_lib_path);
        out.u8(u8::from(self.case_sensitive));
        out.u128(self.root_files_hash);
        out.u128(self.options_hash);

        out.usize(self.config_files.len());
        for (path, hash) in &self.config_files {
            out.text(path);
            out.u128(*hash);
        }
        out.usize(self.package_jsons.len());
        for (path, stat) in &self.package_jsons {
            out.text(path);
            out.opt_entry_stat(*stat);
        }
        out.usize(self.missing_package_jsons.len());
        for path in &self.missing_package_jsons {
            out.text(path);
        }
        out.usize(self.symlink_dirs.len());
        for (path, stat) in &self.symlink_dirs {
            out.text(path);
            out.opt_entry_stat(*stat);
        }
        out.usize(self.watched_dirs.len());
        for (path, stat) in &self.watched_dirs {
            out.text(path);
            out.opt_entry_stat(*stat);
        }
        out.usize(self.redirects.len());
        for r in &self.redirects {
            out.text(&r.file_name);
            out.usize(r.target_index as usize);
            out.usize(r.redirect_index as usize);
            out.u8(u8::from(r.is_found_searching_node_modules));
            out.opt_entry_stat(r.stat);
        }
        out.usize(self.implicit_targets.len());
        for &idx in &self.implicit_targets {
            out.usize(idx as usize);
        }
        out.u8(u8::from(self.clean_zero_errors));
        out.u64(self.total_lines);
        out.u64(self.total_identifiers);
        out.u64(self.total_symbols);

        // Deduplicated directory table for file names and package_json_directory.
        let mut dirs: Vec<&str> = Vec::new();
        let mut dir_ids: FxHashMap<&str, usize> = FxHashMap::default();
        let mut file_parts: Vec<(usize, &str, usize)> = Vec::with_capacity(self.files.len());
        for entry in &self.files {
            let (dir, base) = split_dir_base(&entry.file_name);
            let dir_id = *dir_ids.entry(dir).or_insert_with(|| {
                let id = dirs.len();
                dirs.push(dir);
                id
            });
            let pkg_dir = entry.package_json_directory.as_str();
            let pkg_dir_id = *dir_ids.entry(pkg_dir).or_insert_with(|| {
                let id = dirs.len();
                dirs.push(pkg_dir);
                id
            });
            file_parts.push((dir_id, base, pkg_dir_id));
        }
        out.usize(dirs.len());
        for dir in &dirs {
            out.text(dir);
        }

        out.usize(self.files.len());
        for (entry, (dir_id, base, pkg_dir_id)) in self.files.iter().zip(file_parts) {
            out.usize(dir_id);
            out.text(base);
            match &entry.lib_name {
                Some(name) => {
                    out.u8(1);
                    out.text(name);
                }
                None => out.u8(0),
            }
            out.opt_entry_stat(entry.stat);
            out.u16(entry.flags.bits());
            out.u8(script_kind_to_u8(entry.script_kind));
            out.i32(entry.implied_node_format.value());
            out.text(&entry.package_json_type);
            out.usize(pkg_dir_id);
            out.usize(entry.node_count as usize);
            out.usize(entry.text_len as usize);
            out.usize(entry.import_count as usize);
            out.u64(entry.ref_order_hash);
            out.delta_u32_list(&entry.module_import_targets);
            out.delta_u32_list(&entry.extra_ref_targets);
        }

        let checksum = xxh3_64(&out.0[16..]);
        out.0[8..16].copy_from_slice(&checksum.to_le_bytes());
        out.0
    }

    pub fn decode(bytes: &[u8], build_info_text: &str) -> Option<StatCache> {
        let mut input = Reader(bytes);
        if input.bytes::<8>()? != *MAGIC {
            return None;
        }
        let checksum = u64::from_le_bytes(input.bytes()?);
        if checksum != xxh3_64(input.0) {
            return None;
        }
        let build_info_hash = input.u128()?;
        if build_info_hash != xxh3_128(build_info_text.as_bytes()) {
            return None;
        }
        let cutoff_secs = input.i64()?;
        let cutoff_nanos = input.u32()?;
        let cwd = input.text()?;
        let default_lib_path = input.text()?;
        let case_sensitive = match input.u8()? {
            0 => false,
            1 => true,
            _ => return None,
        };
        let root_files_hash = input.u128()?;
        let options_hash = input.u128()?;

        let config_len = input.usize()?;
        let mut config_files = Vec::with_capacity(config_len);
        for _ in 0..config_len {
            config_files.push((input.text()?, input.u128()?));
        }
        let pkg_len = input.usize()?;
        let mut package_jsons = Vec::with_capacity(pkg_len);
        for _ in 0..pkg_len {
            package_jsons.push((input.text()?, input.opt_entry_stat()?));
        }
        let missing_len = input.usize()?;
        let mut missing_package_jsons = Vec::with_capacity(missing_len);
        for _ in 0..missing_len {
            missing_package_jsons.push(input.text()?);
        }
        let sym_len = input.usize()?;
        let mut symlink_dirs = Vec::with_capacity(sym_len);
        for _ in 0..sym_len {
            symlink_dirs.push((input.text()?, input.opt_entry_stat()?));
        }
        let watch_len = input.usize()?;
        let mut watched_dirs = Vec::with_capacity(watch_len);
        for _ in 0..watch_len {
            watched_dirs.push((input.text()?, input.opt_entry_stat()?));
        }
        let redirect_len = input.usize()?;
        let mut redirects = Vec::with_capacity(redirect_len);
        for _ in 0..redirect_len {
            let file_name = input.text()?;
            let target_index = u32::try_from(input.usize()?).ok()?;
            let redirect_index = u32::try_from(input.usize()?).ok()?;
            let is_found_searching_node_modules = match input.u8()? {
                0 => false,
                1 => true,
                _ => return None,
            };
            let stat = input.opt_entry_stat()?;
            redirects.push(CachedRedirectEntry {
                file_name,
                target_index,
                redirect_index,
                is_found_searching_node_modules,
                stat,
            });
        }
        let implicit_len = input.usize()?;
        let mut implicit_targets = Vec::with_capacity(implicit_len);
        for _ in 0..implicit_len {
            implicit_targets.push(u32::try_from(input.usize()?).ok()?);
        }
        let clean_zero_errors = match input.u8()? {
            0 => false,
            1 => true,
            _ => return None,
        };
        let total_lines = input.u64()?;
        let total_identifiers = input.u64()?;
        let total_symbols = input.u64()?;

        let dir_count = input.usize()?;
        let mut dirs = Vec::with_capacity(dir_count);
        for _ in 0..dir_count {
            dirs.push(input.text()?);
        }

        let file_count = input.usize()?;
        let mut files = Vec::with_capacity(file_count);
        for _ in 0..file_count {
            let dir = dirs.get(input.usize()?)?;
            let base = input.text()?;
            let file_name = join_dir_base(dir, &base);
            let lib_name = match input.u8()? {
                0 => None,
                1 => Some(input.text()?),
                _ => return None,
            };
            let stat = input.opt_entry_stat()?;
            let flags = CachedFileFlags::from_bits(input.u16()?)?;
            let script_kind = script_kind_from_u8(input.u8()?)?;
            let implied_node_format = ModuleKind(input.i32()?);
            let package_json_type = input.text()?;
            let package_json_directory = dirs.get(input.usize()?)?.clone();
            let node_count = u32::try_from(input.usize()?).ok()?;
            let text_len = u32::try_from(input.usize()?).ok()?;
            let import_count = u32::try_from(input.usize()?).ok()?;
            let ref_order_hash = input.u64()?;
            let module_import_targets = input.delta_u32_list()?;
            let extra_ref_targets = input.delta_u32_list()?;
            files.push(CachedFileEntry {
                file_name,
                lib_name,
                stat,
                flags,
                script_kind,
                implied_node_format,
                package_json_type,
                package_json_directory,
                node_count,
                text_len,
                import_count,
                ref_order_hash,
                module_import_targets,
                extra_ref_targets,
            });
        }

        if !input.0.is_empty() {
            return None;
        }
        Some(StatCache {
            build_info_hash,
            cutoff_secs,
            cutoff_nanos,
            cwd,
            default_lib_path,
            case_sensitive,
            root_files_hash,
            options_hash,
            config_files,
            package_jsons,
            missing_package_jsons,
            symlink_dirs,
            watched_dirs,
            redirects,
            implicit_targets,
            clean_zero_errors,
            total_lines,
            total_identifiers,
            total_symbols,
            files,
        })
    }
}

fn collect_environment_entries(
    program: &'static CompilerProgram,
    config: &ParsedCommandLine,
    files: &[CachedFileEntry],
    redirects: &[CachedRedirectEntry],
    clock: SnapshotClock,
    single_threaded: bool,
) -> (
    Vec<(String, Option<EntryStat>)>,
    Vec<String>,
    Vec<(String, Option<EntryStat>)>,
    Vec<(String, Option<EntryStat>)>,
) {
    let mut existing_pkgs: Vec<String> = Vec::new();
    let mut existing_pkg_dirs: Vec<String> = Vec::new();
    let mut missing_pkgs: Vec<String> = Vec::new();
    let mut nm_dirs_set: FxHashSet<String> = FxHashSet::default();

    let mut add_nm_ancestors = |path: &str| {
        let mut cur = path;
        while let Some(pos) = cur.rfind("/node_modules") {
            let nm = &cur[..pos + "/node_modules".len()];
            nm_dirs_set.insert(nm.to_owned());
            let rest = &cur[pos + "/node_modules".len()..];
            if rest.starts_with("/@types/") || rest == "/@types" {
                nm_dirs_set.insert(format!("{nm}/@types"));
            }
            cur = &cur[..pos];
        }
    };

    program.package_json_cache_entries(|_key, value| {
        let pkg_path = tspath::combine_paths(value.package_directory, &["package.json"]);
        add_nm_ancestors(&pkg_path);
        if value.exists() {
            existing_pkgs.push(pkg_path);
            existing_pkg_dirs.push(value.package_directory.to_owned());
        } else {
            missing_pkgs.push(pkg_path);
        }
        true
    });
    existing_pkgs.sort_unstable();
    existing_pkgs.dedup();
    missing_pkgs.sort_unstable();
    missing_pkgs.dedup();

    let root_set: FxHashSet<&str> = config.file_names().iter().map(String::as_str).collect();
    let mut root_parent_dirs: FxHashSet<&str> = FxHashSet::default();
    for root in config.file_names() {
        let (dir, _) = split_dir_base(root);
        if !dir.is_empty() {
            root_parent_dirs.insert(dir);
        }
    }

    let mut all_ancestors: FxHashSet<String> = FxHashSet::default();
    let mut watched_dirs_set: FxHashSet<String> = FxHashSet::default();
    for entry in files {
        if entry.flags.contains(CachedFileFlags::IS_BUNDLED_LIB) {
            continue;
        }
        add_nm_ancestors(&entry.file_name);
        let (parent, _) = split_dir_base(&entry.file_name);
        if !parent.is_empty() {
            if !root_set.contains(entry.file_name.as_str()) && !root_parent_dirs.contains(parent) {
                watched_dirs_set.insert(parent.to_owned());
            }
            let mut cur = parent;
            while !cur.is_empty() && cur != "/" {
                if !all_ancestors.insert(cur.to_owned()) {
                    break;
                }
                let (next, _) = split_dir_base(cur);
                if next == cur {
                    break;
                }
                cur = next;
            }
        }
    }
    for redirect in redirects {
        add_nm_ancestors(&redirect.file_name);
        let (parent, _) = split_dir_base(&redirect.file_name);
        if !parent.is_empty() {
            if !root_parent_dirs.contains(parent) {
                watched_dirs_set.insert(parent.to_owned());
            }
            let mut cur = parent;
            while !cur.is_empty() && cur != "/" {
                if !all_ancestors.insert(cur.to_owned()) {
                    break;
                }
                let (next, _) = split_dir_base(cur);
                if next == cur {
                    break;
                }
                cur = next;
            }
        }
    }
    let mut nm_dirs: Vec<String> = nm_dirs_set.into_iter().collect();
    nm_dirs.sort_unstable();
    for nm in nm_dirs {
        if std::fs::symlink_metadata(&nm).is_ok() {
            watched_dirs_set.insert(nm);
        }
    }
    for pkg_dir in &existing_pkg_dirs {
        if !root_parent_dirs.contains(pkg_dir.as_str())
            && std::fs::symlink_metadata(pkg_dir).is_ok()
        {
            watched_dirs_set.insert(pkg_dir.clone());
        }
    }

    let mut ancestors_vec: Vec<String> = all_ancestors.into_iter().collect();
    ancestors_vec.sort_unstable();
    let mut watched_vec: Vec<String> = watched_dirs_set.into_iter().collect();
    watched_vec.sort_unstable();

    let probe_pkg = |p: String| {
        let st = probe_entry_stat(&p)
            .filter(|s| s.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos));
        (p, st)
    };
    let probe_sym = |dir: String| -> Option<(String, Option<EntryStat>)> {
        let md = std::fs::symlink_metadata(&dir).ok()?;
        if !md.file_type().is_symlink() {
            return None;
        }
        let st = probe_dir_stat(&dir)
            .filter(|s| s.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos));
        Some((dir, st))
    };
    let probe_watch = |dir: String| {
        let st = probe_dir_stat(&dir)
            .filter(|s| s.is_clean_before(clock.cutoff_secs, clock.cutoff_nanos));
        (dir, st)
    };

    let (package_jsons, symlink_dirs, watched_dirs) = if single_threaded {
        (
            existing_pkgs.into_iter().map(probe_pkg).collect(),
            ancestors_vec.into_iter().filter_map(probe_sym).collect(),
            watched_vec.into_iter().map(probe_watch).collect(),
        )
    } else {
        worker_pool().install(|| {
            let pkgs = existing_pkgs.into_par_iter().map(probe_pkg).collect();
            let syms = ancestors_vec.into_par_iter().filter_map(probe_sym).collect();
            let watched = watched_vec.into_par_iter().map(probe_watch).collect();
            (pkgs, syms, watched)
        })
    };

    (package_jsons, missing_pkgs, symlink_dirs, watched_dirs)
}

fn split_dir_base(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some(("", base)) => ("/", base),
        Some((dir, base)) => (dir, base),
        None => ("", path),
    }
}

fn join_dir_base(dir: &str, base: &str) -> String {
    if dir.is_empty() {
        base.to_owned()
    } else if dir == "/" {
        format!("/{base}")
    } else {
        format!("{dir}/{base}")
    }
}

fn script_kind_to_u8(kind: ScriptKind) -> u8 {
    match kind {
        ScriptKind::Unknown => 0,
        ScriptKind::JS => 1,
        ScriptKind::JSX => 2,
        ScriptKind::TS => 3,
        ScriptKind::TSX => 4,
        ScriptKind::JSON => 6,
    }
}

fn script_kind_from_u8(v: u8) -> Option<ScriptKind> {
    match v {
        0 => Some(ScriptKind::Unknown),
        1 => Some(ScriptKind::JS),
        2 => Some(ScriptKind::JSX),
        3 => Some(ScriptKind::TS),
        4 => Some(ScriptKind::TSX),
        6 => Some(ScriptKind::JSON),
        _ => None,
    }
}

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u128(&mut self, v: u128) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn usize(&mut self, mut n: usize) {
        while n >= 0x80 {
            self.0.push((n & 0x7f) as u8 | 0x80);
            n >>= 7;
        }
        self.0.push(n as u8);
    }
    fn text(&mut self, s: &str) {
        self.usize(s.len());
        self.0.extend_from_slice(s.as_bytes());
    }
    fn file_stat(&mut self, s: FileStat) {
        self.u64(s.size);
        self.i64(s.mtime_secs);
        self.u32(s.mtime_nanos);
        self.i64(s.ctime_secs);
        self.u32(s.ctime_nanos);
        self.u64(s.dev);
        self.u64(s.ino);
    }
    fn opt_entry_stat(&mut self, s: Option<EntryStat>) {
        match s {
            None => self.u8(0),
            Some(EntryStat { file, link: None }) => {
                self.u8(1);
                self.file_stat(file);
            }
            Some(EntryStat { file, link: Some(link) }) => {
                self.u8(2);
                self.file_stat(file);
                self.file_stat(link);
            }
        }
    }
    fn delta_u32_list(&mut self, list: &[u32]) {
        self.usize(list.len());
        let mut prev = 0u32;
        for &v in list {
            self.usize((v - prev) as usize);
            prev = v;
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*head)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.bytes::<1>()?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.bytes()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes()?))
    }
    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.bytes()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.bytes()?))
    }
    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.bytes()?))
    }
    fn u128(&mut self) -> Option<u128> {
        Some(u128::from_le_bytes(self.bytes()?))
    }
    fn usize(&mut self) -> Option<usize> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.u8()?;
            n |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return usize::try_from(n).ok();
            }
        }
        None
    }
    fn text(&mut self) -> Option<String> {
        let len = self.usize()?;
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(std::str::from_utf8(head).ok()?.to_owned())
    }
    fn file_stat(&mut self) -> Option<FileStat> {
        Some(FileStat {
            size: self.u64()?,
            mtime_secs: self.i64()?,
            mtime_nanos: self.u32()?,
            ctime_secs: self.i64()?,
            ctime_nanos: self.u32()?,
            dev: self.u64()?,
            ino: self.u64()?,
        })
    }
    #[expect(
        clippy::option_option,
        reason = "outer Option is decode failure, inner is absent stat"
    )]
    fn opt_entry_stat(&mut self) -> Option<Option<EntryStat>> {
        match self.u8()? {
            0 => Some(None),
            1 => Some(Some(EntryStat { file: self.file_stat()?, link: None })),
            2 => Some(Some(EntryStat { file: self.file_stat()?, link: Some(self.file_stat()?) })),
            _ => None,
        }
    }
    fn delta_u32_list(&mut self) -> Option<Vec<u32>> {
        let len = self.usize()?;
        let mut out = Vec::with_capacity(len);
        let mut prev = 0u32;
        for _ in 0..len {
            let delta = u32::try_from(self.usize()?).ok()?;
            prev = prev.checked_add(delta)?;
            out.push(prev);
        }
        Some(out)
    }
}
