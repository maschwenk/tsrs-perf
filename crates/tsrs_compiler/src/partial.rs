//! Stat-first partial program construction for warm incremental runs.
//!
//! When a cached file graph and stat fingerprints prove that most external modules are unchanged on
//! disk, this builder loads, binds, and resolves only the files required to check and shape the
//! changed/affected subset (plus all global, script, ambient, augmentation, and lib files), while
//! placing lightweight stub `SourceFile` entries at the exact program indices of all remaining
//! unchanged external modules.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_ast::{
    self as ast, Kind, Node, NodeFactory, SourceFile, SourceFileMetaData, SourceFileParseOptions,
    StatStubInfo,
};
use tsrs_core::context::ContextError;
use tsrs_core::tspath::{self, Path};
use tsrs_core::{ModuleKind, P, ScriptKind, alloc_str};
use tsrs_module::{
    self as module, ModeAwareCache, ModeAwareCacheKey, ResolvedModule,
    ResolvedTypeReferenceDirective, Resolver,
};
use tsrs_tsoptions as tsoptions;

use crate::checkerpool::Context;
use crate::fileloader::{
    ContentMapperBookkeeping, JsxRuntimeImportSpecifier, LibFile, PrefetchContext, ProcessedFiles,
    RedirectsFile, add_project_reference_tasks, get_mode_for_type_reference_directive_in_file,
    parse_options_for, prefetch_resolutions, source_file_meta_data,
};
use crate::program::{Program, ProgramOptions, finish_new_program};

/// Cached per-file descriptor in exact program file order.
#[derive(Clone, Debug)]
pub struct PartialFileSpec {
    pub file_name: String,
    pub path: Path,
    pub is_declaration_file: bool,
    pub is_default_lib: bool,
    pub lib_name: Option<String>,
    pub is_found_searching_node_modules: bool,
    pub script_kind: ScriptKind,
    pub metadata: SourceFileMetaData,
    pub node_count: u32,
    pub text_len: u32,
    pub import_count: u32,
    pub has_exports: bool,
    pub has_alias_exports: bool,
    /// Order-sensitive hash of in-program resolved reference/import targets (matching `FilesParser`
    /// traversal order). If an edited file changes this hash, fall back to full load so DFS file
    /// order and program membership match a full run identically.
    pub ref_order_hash: u64,
}

/// Deterministic order-sensitive hash of a file's in-program reference and import targets.
struct RefOrderHasher {
    hash: u64,
    seen: FxHashSet<(u8, u32)>,
}

impl RefOrderHasher {
    fn new() -> Self {
        Self { hash: 0xcbf2_9ce4_8422_2325, seen: FxHashSet::default() }
    }

    fn push(&mut self, tag: u8, target: u32) {
        if self.seen.insert((tag, target)) {
            self.mix(tag);
            for b in target.to_le_bytes() {
                self.mix(b);
            }
        }
    }

    fn mix(&mut self, byte: u8) {
        self.hash ^= u64::from(byte);
        self.hash = self.hash.wrapping_mul(0x0100_0000_01b3);
    }

    fn finish(self) -> u64 {
        self.hash
    }
}

/// Computes the order-sensitive reference/import target hash for `file` in a finished `Program`.
#[expect(clippy::implicit_hasher, reason = "workspace uses FxHashMap")]
pub fn compute_ref_order_hash_from_program(
    program: &Program,
    file: P<SourceFile>,
    self_index: u32,
    default_library_path: &str,
    path_to_index: &FxHashMap<&'static Path, u32>,
) -> u64 {
    let mut hasher = RefOrderHasher::new();
    let compiler_options = program.options();
    if !compiler_options.no_resolve.is_true() {
        for &ref_ in file.referenced_files.get() {
            if let Some(target_sf) = program.get_source_file_from_reference(file, ref_)
                && let Some(&target_idx) = path_to_index.get(target_sf.path())
                && target_idx != self_index
            {
                hasher.push(1, target_idx);
            }
        }
    }
    if compiler_options.no_lib != tsrs_core::Tristate::True {
        for lib in file.lib_reference_directives.get() {
            if let Some(name) = tsoptions::get_lib_file_name(&lib.file_name) {
                let lib_full = tspath::combine_paths(default_library_path, &[&name]);
                if let Some(target_sf) = program.get_source_file(&lib_full)
                    && let Some(&target_idx) = path_to_index.get(target_sf.path())
                    && target_idx != self_index
                {
                    hasher.push(2, target_idx);
                }
            }
        }
    }
    if !compiler_options.no_resolve.is_true()
        && let Some(type_res) = program.get_type_resolutions_in_file().get(file.path())
    {
        let meta = program.get_source_file_meta_data(file.path());
        for &ref_ in file.type_reference_directives.get() {
            let mode =
                get_mode_for_type_reference_directive_in_file(ref_, file, meta, &compiler_options);
            if let Some(resolved) =
                type_res.get(&ModeAwareCacheKey::new(ref_.get().file_name.as_str(), mode))
                && resolved.is_resolved()
                && let Some(target_sf) =
                    <Program as tsrs_checker::Program>::get_source_file_for_resolved_module(
                        program,
                        resolved.resolved_file_name,
                    )
                && let Some(&target_idx) = path_to_index.get(target_sf.path())
                && target_idx != self_index
            {
                hasher.push(3, target_idx);
            }
        }
    }
    let mut push_specifier = |specifier: P<Node>| {
        if let Some(resolved) = program.get_resolved_module_from_module_specifier(file, specifier)
            && resolved.is_resolved()
            && let Some(target_sf) =
                <Program as tsrs_checker::Program>::get_source_file_for_resolved_module(
                    program,
                    resolved.resolved_file_name,
                )
            && let Some(&target_idx) = path_to_index.get(target_sf.path())
            && target_idx != self_index
        {
            hasher.push(4, target_idx);
        }
    };
    if let Some(helpers) = program.get_import_helpers_import_specifier(file.path()) {
        push_specifier(helpers);
    }
    if let Some(jsx) = program.get_jsx_runtime_import_specifier(file.path()).1 {
        push_specifier(jsx);
    }
    for &imp in file.imports() {
        push_specifier(imp);
    }
    for &aug in file.module_augmentations() {
        if aug.kind() == Kind::StringLiteral {
            push_specifier(aug);
        }
    }
    hasher.finish()
}

/// Cached package-deduplicated redirect entry pointing to a file in `specs`.
#[derive(Clone, Debug)]
pub struct PartialRedirectSpec {
    pub file_name: String,
    pub path: Path,
    pub target_index: u32,
    pub redirect_index: u32,
    pub is_found_searching_node_modules: bool,
}

/// A file already parsed, bound, and resolved during an earlier stage of the same incremental run.
#[derive(Clone)]
pub struct PreparsedFile {
    pub file: P<SourceFile>,
    pub metadata: SourceFileMetaData,
    pub resolved_modules: ModeAwareCache<P<ResolvedModule>>,
    pub type_resolutions: ModeAwareCache<P<ResolvedTypeReferenceDirective>>,
    pub jsx_runtime: Option<P<JsxRuntimeImportSpecifier>>,
    pub import_helpers: Option<P<Node>>,
    /// In-program target indices resolved via `resolved_modules` (excluding self).
    pub module_import_targets: Vec<u32>,
    /// All in-program target indices (imports + triple-slash + type/lib directives).
    pub all_targets: Vec<u32>,
}

/// Complete cached dependency graph attached to a partial `Program`.
///
/// Keeps canonical FENNEL slots identical to a full load and lets whole-program alias-export scans
/// prove when a stub cannot re-export a target symbol.
#[derive(Debug)]
pub struct StatStubGraph {
    /// Exact `resolved_modules` in-program target indices per file (for FENNEL adjacency).
    pub module_imports: Vec<Vec<u32>>,
    /// All forward dependency indices per file (imports + triple-slash + type/lib directives).
    pub forward: Vec<Vec<u32>>,
    /// Reverse edges of `forward` (for reachability queries).
    pub reverse: Vec<Vec<u32>>,
    /// File indices that declare an ambient module.
    pub ambient_files: FxHashSet<u32>,
    /// File path -> file index for O(1) lookup from checker export scans.
    file_indices: FxHashMap<Path, u32>,
    /// Cached reverse-reachable ancestor sets per target file index.
    ancestors_cache: Mutex<FxHashMap<u32, Arc<FxHashSet<u32>>>>,
}

impl StatStubGraph {
    pub fn new(
        module_imports: Vec<Vec<u32>>,
        forward: Vec<Vec<u32>>,
        ambient_files: FxHashSet<u32>,
        file_indices: FxHashMap<Path, u32>,
    ) -> StatStubGraph {
        let mut reverse = vec![Vec::new(); forward.len()];
        for (src, targets) in forward.iter().enumerate() {
            for &dst in targets {
                if (dst as usize) < reverse.len() {
                    reverse[dst as usize].push(src as u32);
                }
            }
        }
        for list in &mut reverse {
            list.sort_unstable();
            list.dedup();
        }
        StatStubGraph {
            module_imports,
            forward,
            reverse,
            ambient_files,
            file_indices,
            ancestors_cache: Mutex::new(FxHashMap::default()),
        }
    }

    pub fn index_of(&self, path: &Path) -> Option<u32> {
        self.file_indices.get(path).copied()
    }

    /// Computes the undirected adjacency list matching `checkerpool::get_import_adjacency`.
    pub fn undirected_module_adjacency(&self) -> Vec<Vec<usize>> {
        let n = self.module_imports.len();
        let mut adj = vec![Vec::new(); n];
        for (src, targets) in self.module_imports.iter().enumerate() {
            for &dst in targets {
                let dst = dst as usize;
                if dst < n && dst != src {
                    adj[src].push(dst);
                    adj[dst].push(src);
                }
            }
        }
        adj
    }

    /// Expands `set` in place with the forward transitive closure of its current elements.
    pub fn close_forward(&self, set: &mut FxHashSet<usize>) {
        let mut queue: VecDeque<usize> = set.iter().copied().collect();
        while let Some(idx) = queue.pop_front() {
            if let Some(targets) = self.forward.get(idx) {
                for &dst in targets {
                    let dst = dst as usize;
                    if dst < self.forward.len() && set.insert(dst) {
                        queue.push_back(dst);
                    }
                }
            }
        }
    }

    fn ancestors_of(&self, target: u32) -> Arc<FxHashSet<u32>> {
        if let Some(existing) = self.ancestors_cache.lock().unwrap().get(&target) {
            return Arc::clone(existing);
        }
        let mut visited = FxHashSet::default();
        let mut queue = VecDeque::new();
        visited.insert(target);
        queue.push_back(target);
        while let Some(cur) = queue.pop_front() {
            if let Some(importers) = self.reverse.get(cur as usize) {
                for &imp in importers {
                    if visited.insert(imp) {
                        queue.push_back(imp);
                    }
                }
            }
        }
        let result = Arc::new(visited);
        self.ancestors_cache.lock().unwrap().insert(target, Arc::clone(&result));
        result
    }

    /// Returns `true` iff `stub_idx` provably cannot re-export any symbol declared in
    /// `target_indices`.
    pub fn stub_cannot_reach(&self, stub_idx: u32, target_indices: &[u32]) -> bool {
        if target_indices.is_empty() {
            return false;
        }
        for &target in target_indices {
            if self.ambient_files.contains(&target) {
                return false;
            }
            if self.ancestors_of(target).contains(&stub_idx) {
                return false;
            }
        }
        true
    }
}

/// Result of attempting to construct a stat-first partial `Program`.
pub enum PartialProgramOutcome {
    Built(&'static Program),
    FallbackRequired,
}

struct FreeMapperOnExit(
    &'static crate::projectreferencefilemapper::ProjectReferenceFileMapper,
    std::cell::Cell<bool>,
);

impl Drop for FreeMapperOnExit {
    fn drop(&mut self) {
        if std::thread::panicking() || self.1.get() {
            // SAFETY: no Program took ownership of this mapper; resolver and loader state
            // referencing it were dropped before this guard.
            unsafe {
                crate::program::free_project_reference_file_mapper(
                    std::ptr::from_ref(self.0).cast_mut(),
                );
            }
        }
    }
}

/// Constructs a partial `Program` from `shell_set` and the transitive closure of `demand_set`.
///
/// Files in `shell_set` are loaded without transitively closing their module imports, while
/// `demand_set` is transitively closed under forward dependencies and all remaining unchanged
/// external modules are represented by lightweight stubs. Reuses any entries already present in
/// `preparsed` and inserts newly loaded entries back into `preparsed`.
#[expect(clippy::implicit_hasher, reason = "workspace uses FxHashMap/FxHashSet")]
#[expect(clippy::too_many_arguments, reason = "passes partial program specs, redirects, and graph")]
pub fn new_partial_program(
    ctx: &Context,
    opts: ProgramOptions,
    specs: &[PartialFileSpec],
    redirects: &[PartialRedirectSpec],
    shell_set: &FxHashSet<usize>,
    demand_set: &mut FxHashSet<usize>,
    preparsed: &mut FxHashMap<usize, PreparsedFile>,
    mut graph: StatStubGraph,
    max_load_files: usize,
) -> Result<PartialProgramOutcome, ContextError> {
    if let Some(err) = ctx.err() {
        return Err(err);
    }
    if !opts.config.resolved_project_reference_paths().is_empty()
        || !opts.config.content_mappers().is_empty()
    {
        return Ok(PartialProgramOutcome::FallbackRequired);
    }
    let single_threaded = tsrs_core::NO_THREADS
        || opts
            .single_threaded
            .default_if_unknown(opts.config.compiler_options().unwrap().single_threaded)
            .is_true();

    let _regions = crate::programregions::enter(opts.regions.as_deref());
    let compiler_options = opts.config.compiler_options().unwrap();
    let content_mapper_extensions = opts.config.content_mapper_extensions();
    let supported_extensions =
        tsoptions::get_supported_extensions(Some(&compiler_options), &content_mapper_extensions);
    let supported_extensions_with_json =
        tsoptions::get_supported_extensions_with_json_if_resolve_json_module(
            Some(&compiler_options),
            &supported_extensions,
        );
    let host = Arc::clone(&opts.host);
    let program_config = opts.program_config();
    let project_references =
        add_project_reference_tasks(ctx, &program_config, &host, single_threaded);
    let free_mapper = FreeMapperOnExit(project_references.mapper, std::cell::Cell::new(true));

    let resolver_options = module::ResolverOptions {
        host: project_references.host,
        compiler_options,
        typings_location: opts.typings_location.clone(),
        project_name: opts.project_name.clone(),
        mapped_project_sources: project_references.mapper.content_mapped_sources(),
        extra_extensions: content_mapper_extensions,
        content_mapper_file_matcher: Some(opts.config.get().content_mapper_file_matcher()),
        package_json_cache: None,
        shared_module_resolution_cache: None,
    };
    let resolver: Box<dyn Resolver> = match &opts.create_module_resolver {
        Some(create) => create(resolver_options),
        None => Box::new(module::new_resolver(resolver_options).with_shared_paths()),
    };
    let default_library_path = tspath::get_normalized_absolute_path(
        host.default_library_path(),
        host.get_current_directory(),
    );

    let mut path_to_index: FxHashMap<Path, usize> = FxHashMap::with_capacity_and_hasher(
        specs.len() + redirects.len(),
        rustc_hash::FxBuildHasher,
    );
    for (i, spec) in specs.iter().enumerate() {
        path_to_index.insert(spec.path.clone(), i);
    }
    for redirect in redirects {
        if (redirect.target_index as usize) < specs.len() {
            path_to_index.insert(redirect.path.clone(), redirect.target_index as usize);
        }
    }

    let empty_task_data = FxHashMap::default();
    let content_mapper_mu = Mutex::new(ContentMapperBookkeeping::default());

    let cwd = host.get_current_directory();
    let case_sensitive = host.fs().use_case_sensitive_file_names();

    let mut module_resolution_error: Option<String> = None;

    // Iteratively parse, bind, and resolve `shell_set ∪ demand_set`, closing only `demand_set`
    // transitively under forward dependencies.
    loop {
        graph.close_forward(demand_set);
        let total_needed = shell_set.union(demand_set).count();
        if total_needed > max_load_files {
            return Ok(PartialProgramOutcome::FallbackRequired);
        }
        let mut to_load: Vec<usize> = shell_set
            .union(demand_set)
            .copied()
            .filter(|idx| !preparsed.contains_key(idx))
            .collect();
        if to_load.is_empty() {
            break;
        }
        to_load.sort_unstable();

        let prefetch_ctx = PrefetchContext {
            opts: &program_config,
            host: &*host,
            resolver: &*resolver,
            project_references: &project_references,
            supported_extensions: &supported_extensions,
            supported_extensions_with_json: &supported_extensions_with_json,
            content_mapper_mu: &content_mapper_mu,
            default_library_path: &default_library_path,
            task_data_by_path: &empty_task_data,
            datas: &[],
        };

        let load_one = |idx: usize| -> Result<(usize, PreparsedFile, Option<String>), ()> {
            if ctx.is_canceled() {
                return Err(());
            }
            let _regions = crate::programregions::enter(opts.regions.as_deref());
            let spec = &specs[idx];
            let metadata = if spec.is_default_lib {
                SourceFileMetaData {
                    implied_node_format: ModuleKind::COMMON_JS,
                    ..Default::default()
                }
            } else {
                source_file_meta_data(
                    &program_config,
                    &*resolver,
                    &project_references,
                    &spec.file_name,
                )
            };
            let parse_opts = parse_options_for(
                &*host,
                &project_references,
                &spec.file_name,
                &spec.path,
                &metadata,
            );
            let Some(file) = host.get_source_file(parse_opts) else {
                return Err(());
            };
            tsrs_binder::bind_source_file(file);

            let Some(prefetched) = prefetch_resolutions(ctx, &prefetch_ctx, file, &metadata) else {
                return Err(());
            };
            let mut res_err: Option<String> = None;
            let mut module_import_targets: Vec<u32> = Vec::new();
            let mut all_targets: Vec<u32> = Vec::new();
            let mut ref_order = RefOrderHasher::new();

            // Check triple-slash `/// <reference path="..." />`.
            for (ref_name, diag) in &prefetched.referenced_files {
                if diag.is_some() {
                    return Err(());
                }
                let ref_path = tspath::to_path(ref_name, cwd, case_sensitive);
                let Some(&target_idx) = path_to_index.get(&ref_path) else {
                    return Err(());
                };
                if target_idx != idx {
                    all_targets.push(target_idx as u32);
                    ref_order.push(1, target_idx as u32);
                }
            }

            // Check `/// <reference lib="..." />`.
            if compiler_options.no_lib != tsrs_core::Tristate::True
                && !program_config.skip_module_resolution
            {
                for lib in file.lib_reference_directives.get() {
                    let Some(name) = tsoptions::get_lib_file_name(&lib.file_name) else {
                        return Err(());
                    };
                    let lib_full = tspath::combine_paths(&default_library_path, &[&name]);
                    let lib_path = tspath::to_path(&lib_full, cwd, case_sensitive);
                    let Some(&target_idx) = path_to_index.get(&lib_path) else {
                        return Err(());
                    };
                    if target_idx != idx {
                        all_targets.push(target_idx as u32);
                        ref_order.push(2, target_idx as u32);
                    }
                }
            }

            // Build `type_resolutions_in_file` and collect resolved type reference targets.
            let mut type_resolutions = ModeAwareCache::default();
            for (ref_, (resolved, _)) in
                file.type_reference_directives.get().iter().zip(prefetched.type_references)
            {
                let mode = get_mode_for_type_reference_directive_in_file(
                    *ref_,
                    file,
                    &metadata,
                    &compiler_options,
                );
                type_resolutions
                    .insert(ModeAwareCacheKey::new(alloc_str(&ref_.file_name), mode), resolved);
                if resolved.is_resolved() {
                    let target_path =
                        tspath::to_path(resolved.resolved_file_name, cwd, case_sensitive);
                    let Some(&target_idx) = path_to_index.get(&target_path) else {
                        return Err(());
                    };
                    if target_idx != idx {
                        all_targets.push(target_idx as u32);
                        ref_order.push(3, target_idx as u32);
                    }
                }
            }

            // Inspect resolved imports.
            for import in prefetched.imports.into_iter().flatten() {
                match &import.resolution {
                    Ok((resolved, _)) => {
                        if resolved.is_resolved() {
                            let target_path =
                                tspath::to_path(resolved.resolved_file_name, cwd, case_sensitive);
                            if let Some(&target_idx) = path_to_index.get(&target_path) {
                                if target_idx != idx {
                                    all_targets.push(target_idx as u32);
                                    ref_order.push(4, target_idx as u32);
                                }
                            } else if import.prepared.is_some() {
                                // An edited file resolved to a file not in the cached program graph.
                                return Err(());
                            }
                        }
                    }
                    Err(err) => {
                        if res_err.is_none() {
                            res_err = Some(err.clone());
                        }
                    }
                }
            }

            if ref_order.finish() != spec.ref_order_hash {
                // Imports or reference directives were added, removed, or reordered, which can
                // alter DFS file order or program membership.
                return Err(());
            }

            // Build `module_import_targets` from `resolutions_in_file.values()` with exact edge
            // multiplicities (no dedup), matching `checkerpool::get_import_targets`.
            for resolved in prefetched.resolutions_in_file.values() {
                if resolved.is_resolved() {
                    let target_path =
                        tspath::to_path(resolved.resolved_file_name, cwd, case_sensitive);
                    if let Some(&target_idx) = path_to_index.get(&target_path)
                        && target_idx != idx
                    {
                        module_import_targets.push(target_idx as u32);
                    }
                }
            }
            module_import_targets.sort_unstable();
            all_targets.sort_unstable();
            all_targets.dedup();

            Ok((
                idx,
                PreparsedFile {
                    file,
                    metadata,
                    resolved_modules: prefetched.resolutions_in_file,
                    type_resolutions,
                    jsx_runtime: prefetched.synthetic_imports.jsx_runtime,
                    import_helpers: prefetched.synthetic_imports.helpers,
                    module_import_targets,
                    all_targets,
                },
                res_err,
            ))
        };

        let results: Vec<Result<(usize, PreparsedFile, Option<String>), ()>> =
            if single_threaded || to_load.len() < opts.min_parallel_round_files {
                to_load.into_iter().map(load_one).collect()
            } else {
                crate::program::worker_pool()
                    .install(|| to_load.into_par_iter().map(load_one).collect())
            };

        if let Some(err) = ctx.err() {
            return Err(err);
        }

        let mut newly_discovered = false;
        for result in results {
            let Ok((idx, entry, res_err)) = result else {
                return Ok(PartialProgramOutcome::FallbackRequired);
            };
            if module_resolution_error.is_none() {
                module_resolution_error = res_err;
            }
            if demand_set.contains(&idx) {
                for &target in &entry.all_targets {
                    if demand_set.insert(target as usize) {
                        newly_discovered = true;
                    }
                }
            }
            graph.module_imports[idx].clone_from(&entry.module_import_targets);
            graph.forward[idx].clone_from(&entry.all_targets);
            preparsed.insert(idx, entry);
        }
        if !newly_discovered {
            break;
        }
    }

    // Build `ProcessedFiles` in exact cached program order.
    let n = specs.len();
    let mut files: Vec<P<SourceFile>> = Vec::with_capacity(n);
    let mut files_by_path: FxHashMap<Path, P<SourceFile>> =
        FxHashMap::with_capacity_and_hasher(n, rustc_hash::FxBuildHasher);
    let mut resolved_modules: FxHashMap<Path, ModeAwareCache<P<ResolvedModule>>> =
        FxHashMap::with_capacity_and_hasher(preparsed.len(), rustc_hash::FxBuildHasher);
    let mut type_resolutions_in_file: FxHashMap<
        Path,
        ModeAwareCache<P<ResolvedTypeReferenceDirective>>,
    > = FxHashMap::with_capacity_and_hasher(preparsed.len(), rustc_hash::FxBuildHasher);
    let mut source_file_meta_datas: FxHashMap<Path, SourceFileMetaData> =
        FxHashMap::with_capacity_and_hasher(n, rustc_hash::FxBuildHasher);
    let mut jsx_runtime_import_specifiers: FxHashMap<Path, P<JsxRuntimeImportSpecifier>> =
        FxHashMap::default();
    let mut import_helpers_import_specifiers: FxHashMap<Path, P<Node>> = FxHashMap::default();
    let mut lib_files: FxHashMap<Path, P<LibFile>> = FxHashMap::default();
    let mut source_files_found_searching_node_modules: FxHashSet<Path> = FxHashSet::default();

    let factory = NodeFactory::default();
    let empty_statements = factory.new_node_list(Vec::new());
    for (idx, spec) in specs.iter().enumerate() {
        let path = spec.path.clone();
        if spec.is_found_searching_node_modules {
            source_files_found_searching_node_modules.insert(path.clone());
        }
        if spec.is_default_lib
            && let Some(lib_name) = &spec.lib_name
        {
            lib_files.insert(
                path.clone(),
                P::new(LibFile {
                    name: lib_name.clone(),
                    path: spec.file_name.clone(),
                    replaced: false,
                }),
            );
        }
        if let Some(entry) = preparsed.get(&idx) {
            files.push(entry.file);
            files_by_path.insert(path.clone(), entry.file);
            resolved_modules.insert(path.clone(), entry.resolved_modules.clone());
            if !entry.type_resolutions.is_empty() {
                type_resolutions_in_file.insert(path.clone(), entry.type_resolutions.clone());
            }
            source_file_meta_datas.insert(path.clone(), entry.metadata.clone());
            if let Some(jsx) = entry.jsx_runtime {
                jsx_runtime_import_specifiers.insert(path.clone(), jsx);
            }
            if let Some(helpers) = entry.import_helpers {
                import_helpers_import_specifiers.insert(path, helpers);
            }
        } else {
            let stub = make_stat_stub(&factory, empty_statements, spec, idx);
            files.push(stub);
            files_by_path.insert(path.clone(), stub);
            source_file_meta_datas.insert(path, spec.metadata.clone());
        }
    }

    let mut redirect_targets_map: FxHashMap<Path, Vec<String>> = FxHashMap::default();
    let mut redirect_files_by_path: FxHashMap<Path, RedirectsFile> = FxHashMap::default();
    for redirect in redirects {
        let Some(&target_sf) = files.get(redirect.target_index as usize) else {
            return Ok(PartialProgramOutcome::FallbackRequired);
        };
        let target_path = target_sf.path().clone();
        redirect_targets_map
            .entry(target_path.clone())
            .or_default()
            .push(redirect.file_name.clone());
        redirect_files_by_path.insert(
            redirect.path.clone(),
            RedirectsFile {
                index: redirect.redirect_index as usize,
                file_name: redirect.file_name.clone(),
                path: redirect.path.clone(),
                target: target_path,
            },
        );
        files_by_path.insert(redirect.path.clone(), target_sf);
        if redirect.is_found_searching_node_modules {
            source_files_found_searching_node_modules.insert(redirect.path.clone());
        }
    }

    let resolution_data = resolver.get_resolution_data();
    // Recompute reverse graph in case any edited file's forward edges changed.
    let graph = StatStubGraph::new(
        graph.module_imports,
        graph.forward,
        graph.ambient_files,
        graph.file_indices,
    );
    let adjacency: Arc<[Vec<usize>]> = Arc::from(graph.undirected_module_adjacency());

    let processed = ProcessedFiles {
        finished_processing: true,
        files: tsrs_core::alloc_vec(files),
        duplicate_source_files: Vec::new(),
        files_by_path,
        project_reference_file_mapper: Some(project_references.take_mapper()),
        missing_files: Vec::new(),
        resolved_modules,
        type_resolutions_in_file,
        source_file_meta_datas,
        jsx_runtime_import_specifiers,
        import_helpers_import_specifiers,
        lib_files,
        source_files_found_searching_node_modules,
        file_include_data: crate::includeprocessor::FileIncludeData::default(),
        output_file_to_project_reference_source: FxHashMap::default(),
        redirect_targets_map,
        redirect_files_by_path,
        content_mapper_diagnostics: Vec::new(),
    };
    // Mapper ownership transfers to `Program`.
    free_mapper.1.set(false);
    drop(resolver);

    let program = finish_new_program(
        ctx,
        opts,
        processed,
        resolution_data,
        module_resolution_error,
        Some((Arc::new(graph), adjacency)),
    )?;
    if program.hit_unloaded_stub.load(Ordering::Relaxed) {
        return Ok(PartialProgramOutcome::FallbackRequired);
    }
    Ok(PartialProgramOutcome::Built(program))
}

fn make_stat_stub(
    factory: &NodeFactory,
    empty_statements: P<tsrs_ast::NodeList>,
    spec: &PartialFileSpec,
    index: usize,
) -> P<SourceFile> {
    let parse_options = SourceFileParseOptions {
        file_name: spec.file_name.clone(),
        path: spec.path.clone(),
        external_module_indicator_options: ast::ExternalModuleIndicatorOptions::default(),
    };
    let eof = factory.new_token(Kind::EndOfFile);
    let node = factory.new_source_file(parse_options, "", empty_statements, eof);
    let sf = node.as_source_file_p();
    sf.script_kind.set(spec.script_kind);
    sf.is_declaration_file.set(spec.is_declaration_file);
    sf.node_count.set(spec.node_count as usize);
    sf.external_module_indicator.set(Some(node));
    sf.set_stat_stub(StatStubInfo {
        text_len: spec.text_len,
        import_count: spec.import_count,
        has_exports: spec.has_exports,
        has_alias_exports: spec.has_alias_exports,
        file_index: index as u32,
    });
    sf
}
