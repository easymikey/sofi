//! Resolves only locked cache directories and explicitly configured local inputs.
mod maud;

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

use graviola::hashing::sha2::Sha256Context;
use sofi_codegen::{MaudVersion, OutputMode};
use sofi_core::{
    config::{BundleBudget, ConfigEntries, Dependency, LibraryOptions, Source},
    file::File,
    package_json::PackageJson,
};
use sofi_types::{
    package_name::{PackageId, PackageName},
    pin::Pins,
};

use crate::{
    build::{
        bundle::{CssMode, registry::RegisteredPackage},
        error::BuildError,
        invalid,
    },
    files::read::{scan_error, scan_metadata},
    packages::{Cache, PackageDir},
    plan::elements::BindingPolicy,
    used::{SourceFile, SourceKind, UsedMentions},
};

pub(in crate::build) struct Library {
    pub name: PackageName,
    pub manifest: PathBuf,
    pub policy: BindingPolicy,
    pub settings: LibraryOptions,
    pub bundle: Option<String>,
}

pub(in crate::build) struct Project {
    root: PathBuf,
    pub entry_files: BTreeMap<String, PathBuf>,
    pub packages: BTreeMap<PackageName, RegisteredPackage>,
    pub cached: Vec<(PackageId, PathBuf)>,
    pub local: Vec<PathBuf>,
    pub libs: Vec<Library>,
    pub budget: BundleBudget,
    pub css: CssMode,
    pub assets: Vec<(String, PathBuf)>,
    asset_index: BTreeMap<String, usize>,
    pub pins: Pins,
    pub prefix: String,
    pub module: String,
    pub mode: OutputMode,
    pub maud: MaudVersion,
    pub scan: Vec<String>,
    pub data_attributes: Option<BTreeSet<sofi_types::codegen::DataAttributeName>>,
}

pub(in crate::build) struct Fingerprint {
    pub key: String,
    pub watches: BTreeSet<PathBuf>,
    pub(in crate::build) facts: BTreeMap<PathBuf, String>,
}

fn file_at(path: PathBuf) -> io::Result<File> {
    match crate::build::text_bytes(&path) {
        Ok(bytes) => Ok(File::Found { path, bytes, mode: None }),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(File::Missing { path }),
        Err(err) => Err(err),
    }
}

fn children(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let at_dir = scan_error(dir);
    let mut paths = crate::files::bounded::read_dir(dir)
        .map_err(at_dir)?
        .map(|entry| Ok(entry.map_err(at_dir)?.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

fn files(root: &Path) -> impl Iterator<Item = io::Result<PathBuf>> {
    crate::files::depth_first(root, |path| descend(root, path)).filter_map(Result::transpose)
}

fn descend(root: &Path, path: PathBuf) -> io::Result<(Vec<PathBuf>, Option<PathBuf>)> {
    let meta = match path.as_path() {
        start if start == root => crate::files::bounded::metadata(start),
        child => crate::files::bounded::symlink_metadata(child),
    }
    .map_err(scan_error(&path))?;
    if meta.is_symlink() {
        return Err(invalid(format!("symlink in build input: {}", path.display())));
    }
    if !meta.is_dir() {
        return Ok((Vec::new(), Some(path)));
    }
    let mut paths = children(&path)?;
    paths.retain(|p| !crate::files::read::is_ignored_workspace_dir(p));
    paths.reverse();
    Ok((paths, None))
}

fn load_lockfile(
    lock_file: File,
    config: &mut ConfigEntries,
) -> Result<Option<String>, BuildError> {
    let File::Found { .. } = lock_file else {
        return Ok(None);
    };
    let (lock_path, lock_text) =
        lock_file.into_text().map_err(|source| BuildError::ConfigFile(Box::new(source)))?;
    config.pins = sofi_core::config::read_lockfile(&lock_path, &lock_text)
        .map_err(|problems| BuildError::Configuration { path: lock_path, problems })?;
    Ok(Some(lock_text))
}

pub(in crate::build) fn load(
    root: &Path,
    out: &Path,
    cache: Option<&Cache>,
    tool: &ToolIdentity,
) -> Result<(Project, Fingerprint), BuildError> {
    let standalone = root.join("sofi.toml");
    let file = file_at(standalone.clone())?;
    let (path, text) =
        file.into_text().map_err(|source| BuildError::ConfigFile(Box::new(source)))?;
    let (_, mut config) = sofi_core::config::read_file(&path, &text)
        .map_err(|problems| BuildError::Configuration { path, problems })?;
    let lock_path = root.join("sofi.lock");
    let lock_text = load_lockfile(file_at(lock_path.clone())?, &mut config)?;
    let cached = cached_packages(&config.pins, cache)?;
    let module = config.build.module.take().unwrap_or_else(|| "ui.rs".to_owned());
    if !module
        .strip_suffix(".rs")
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
    {
        return Err(BuildError::InvalidInput(
            "build.module must be a simple .rs filename".to_owned(),
        ));
    }
    let prefix = config.build.url_prefix.take().unwrap_or_else(|| "/vendor".to_owned());
    if !prefix.starts_with('/') || !safe_url(&prefix) {
        return Err(BuildError::InvalidInput(
            "build.url-prefix must be a static site-relative mount path".to_owned(),
        ));
    }
    let scan = std::mem::take(&mut config.build.scan);
    let mut watches: BTreeSet<_> = std::iter::once(standalone)
        .chain(lock_text.is_some().then_some(lock_path))
        .chain(default_sources(root).filter(|_| scan.is_empty()).map(|(dir, _)| dir))
        .chain(scan.iter().map(|pattern| scan_watch(root, pattern)))
        .chain(cached.iter().map(|(_, p)| p.join("package.json")))
        .collect();
    let maud = maud::detect(root, &mut watches)?;
    watches.iter().try_for_each(|watch| match checked_input(watch, out) {
        Err(err) if err.kind() == io::ErrorKind::NotFound && !watch.starts_with(out) => Ok(()),
        result => result.map(drop),
    })?;
    let css = if config.build.minify_css { CssMode::Minify } else { CssMode::Preserve };
    let mut project = Project {
        root: root.into(),
        cached,
        local: Vec::new(),
        entry_files: BTreeMap::new(),
        packages: BTreeMap::new(),
        libs: Vec::new(),
        budget: config.build.budget,
        css,
        assets: Vec::new(),
        asset_index: BTreeMap::new(),
        pins: config.pins.clone(),
        prefix,
        module,
        mode: tool.mode,
        maud,
        scan,
        data_attributes: config.build.data_attributes.take(),
    };
    let (local, libs): (Vec<_>, Vec<_>) = config
        .ordered_dependencies()
        .map(|(name, dep)| {
            add(&mut project, name, dep, &config)
                .map_err(|source| BuildError::Library { name: name.clone(), source })
        })
        .collect::<Result<_, _>>()?;
    project.local = local.into_iter().flatten().collect();
    project.libs = libs.into_iter().flatten().collect();
    let (facts, additional) = collect_inputs(&project, out)?;
    let watches = watches.into_iter().chain(additional).collect();
    let inputs = KeyInputs {
        config: &text,
        lock: lock_text.as_deref(),
        out,
        tool,
        cached: &project.cached,
        maud,
    };
    let key = fingerprint(&inputs, &facts);
    let fingerprint = Fingerprint { key, watches, facts };
    Ok((project, fingerprint))
}

fn scan_watch(root: &Path, pattern: &str) -> PathBuf {
    let prefix = pattern.split(['/', '\\']).take_while(|seg| !seg.contains(['*', '?']));
    std::iter::once(root).chain(prefix.map(Path::new)).collect()
}

struct PackageRoot<'a> {
    path: &'a Path,
    canonical: &'a Path,
}

impl PackageRoot<'_> {
    fn check(&self, file: &Path) -> io::Result<()> {
        crate::files::bounded::canonicalize(file)?
            .starts_with(self.canonical)
            .then_some(())
            .ok_or_else(|| invalid(format!("{} escapes package root", file.display())))
    }
}

fn add(
    project: &mut Project,
    name: &PackageName,
    dep: &Dependency,
    config: &ConfigEntries,
) -> io::Result<(Option<PathBuf>, Option<Library>)> {
    let source = &dep.source;
    let has_options = !dep.options.is_empty();
    let root = match source {
        Source::Path(path) => crate::files::bounded::canonicalize(project.root.join(path))?,
        // cached_packages preserves the unique name order of Pins::iter.
        Source::Registry(range) => project
            .cached
            .binary_search_by(|(id, _)| id.name.cmp(name))
            .ok()
            .and_then(|index| project.cached.get(index))
            .filter(|(id, _)| range.allows(&id.version))
            .map(|(_, p)| p.clone())
            .ok_or_else(|| {
                invalid(format!("no matching pin for {name}@{range}; run 'sofi update'"))
            })?,
    };
    let local = matches!(source, Source::Path(_)).then(|| root.clone());
    let bytes = crate::build::text_bytes(&root.join("package.json"))?;
    let package: PackageJson = serde_json::from_slice(&bytes).map_err(invalid)?;
    if package.name.as_ref() != Some(name) {
        return Err(invalid(format!("package.json at {} does not name {name}", root.display())));
    }
    verify_requirements(name, &package, config)?;
    let id =
        package.version.as_ref().map(|v| format!("{name}@{v}")).unwrap_or_else(|| name.to_string());
    let cached_root =
        local.is_none().then(|| crate::files::bounded::canonicalize(&root)).transpose()?;
    let package_root =
        PackageRoot { path: &root, canonical: cached_root.as_deref().unwrap_or(&root) };
    config
        .assets
        .get(name)
        .into_iter()
        .flatten()
        .try_for_each(|asset| add_assets(project, &package_root, &id, asset.as_path()))?;
    let bundle = explicit_entry(project, (&package_root, &id), name, config)?;
    let declared = package.custom_elements_target();
    if package.custom_elements.is_some() && declared.is_none() {
        return Err(invalid(format!("{name} has no valid customElements path")));
    }
    let cem = declared
        .map(|path| path.join_under(&root))
        .unwrap_or_else(|| root.join("custom-elements.json"));
    let infer = !config.assets.contains_key(name) && bundle.is_none();
    let (manifest, policy) = if scan_metadata(&cem)?.is_some() {
        (Some(cem), BindingPolicy::Required)
    } else {
        let assets_only = !has_options
            && package.custom_elements.is_none()
            && (!infer
                || !package.inferred_assets().is_empty()
                // A JS dependency imported by another package need not define elements.
                || package.exports.is_some()
                || package.module.is_some()
                || package.main.is_some());
        let entry = declaration_entry(&root, &package)?;
        match (entry, assets_only) {
            (entry, true) => (entry, BindingPolicy::IfDeclared),
            (Some(path), false) => (Some(path), BindingPolicy::Required),
            (None, false) => return Err(missing_declarations(name)),
        }
    };
    if matches!(policy, BindingPolicy::IfDeclared) && infer {
        add_inferred_assets(project, &package_root, &id, &package)?;
    }
    project
        .packages
        .entry(name.clone())
        .or_insert_with(|| RegisteredPackage::resolved(&root, package, bytes));
    let Some(manifest) = manifest else { return Ok((local, None)) };
    package_root.check(&manifest)?;
    let resolved = LibraryOptions {
        types: dep.options.types.as_ref().map(|p| project.root.join(p)),
        only: dep.options.only.clone(),
        except: dep.options.except.clone(),
        strip_prefix: dep.options.strip_prefix.clone(),
        tokens: dep.options.tokens.iter().map(|p| project.root.join(p)).collect(),
    };
    resolved.tokens.iter().try_for_each(|token| {
        let filename = token
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| invalid("invalid token filename"))?;
        asset(project, format!("tokens/{name}/{filename}"), token.clone())
    })?;
    Ok((local, Some(Library { name: name.clone(), manifest, policy, settings: resolved, bundle })))
}

fn missing_declarations(name: &PackageName) -> io::Error {
    invalid(format!(
        "{name}: no custom-elements.json or HTMLElementTagNameMap in package declarations (exports.types, types, typings, index.d.ts)"
    ))
}

fn declaration_entry(root: &Path, package: &PackageJson) -> io::Result<Option<PathBuf>> {
    use sofi_types::exports::{PackagePath, export_target};

    let exported = package.exports.as_ref().and_then(|exports| {
        export_target(exports, ".", &["types"])
            .or_else(|| export_target(exports, ".", &["types", "import", "default"]))
    });
    [exported.as_deref(), package.types.as_deref(), Some("index.d.ts")]
        .into_iter()
        .flatten()
        .filter(|path| crate::manifest::declarations::is_declaration_path(path))
        .find_map(|candidate| {
            let path = match candidate.parse::<PackagePath>() {
                Ok(path) => path.join_under(root),
                Err(problem) => return Some(Err(invalid(problem))),
            };
            scan_metadata(&path).map(|metadata| metadata.map(|_| path)).transpose()
        })
        .transpose()
}

fn add_inferred_assets(
    project: &mut Project,
    package_root: &PackageRoot<'_>,
    id: &str,
    package: &PackageJson,
) -> io::Result<()> {
    package
        .inferred_assets()
        .into_iter()
        .filter_map(|rel| match scan_metadata(&package_root.path.join(rel.as_str())) {
            Ok(Some(_)) => Some(Ok(rel)),
            Ok(None) => None,
            Err(err) => Some(Err(err)),
        })
        .try_for_each(|rel| {
            let rel = rel?;
            add_assets(project, package_root, id, Path::new(rel.as_str()))
        })
}

fn verify_requirements(
    owner: &PackageName,
    package: &PackageJson,
    config: &ConfigEntries,
) -> io::Result<()> {
    package.required_dependencies().into_iter().try_for_each(|(name, range)| {
        let local = matches!(
            config.dependencies.get(name),
            Some(Dependency { source: Source::Path(_), .. })
        );
        let range = range.as_ref().map_err(invalid)?;
        let pinned = config.pins.get(name).is_some_and(|pin| range.allows(&pin.version));
        let missing = || invalid(format!(
            "{owner} requires {name}@{range}, but no matching pin is configured; run 'sofi update'"
        ));
        (local || pinned).then_some(()).ok_or_else(missing)
    })
}

fn explicit_entry(
    project: &mut Project,
    (root, id): (&PackageRoot<'_>, &str),
    name: &PackageName,
    config: &ConfigEntries,
) -> io::Result<Option<String>> {
    let Some(rel) = config.bundle_file(name) else {
        return Ok(None);
    };
    add_assets(project, root, id, rel)?;
    let specifier = name.to_string();
    project.entry_files.entry(specifier.clone()).or_insert_with(|| root.path.join(rel));
    Ok(Some(specifier))
}

fn add_assets(
    project: &mut Project,
    root: &PackageRoot<'_>,
    id: &str,
    rel: &Path,
) -> io::Result<()> {
    let path = root.path.join(rel);
    root.check(&path)?;
    files(&path).try_for_each(|file| {
        let p = file?;
        let relative = p
            .strip_prefix(root.path)
            .map_err(invalid)?
            .to_str()
            .ok_or_else(|| invalid("non-UTF8 asset path"))?
            .replace(std::path::MAIN_SEPARATOR, "/");
        asset(project, format!("{id}/{relative}"), p)
    })
}

fn asset(project: &mut Project, dest: String, path: PathBuf) -> io::Result<()> {
    if !safe_url(&dest) {
        return Err(invalid(format!("asset requires URL escaping: {dest}")));
    }
    match project.asset_index.entry(dest.clone()) {
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert(project.assets.len());
            let _asset = project.assets.push_mut((dest, path));
        }
        std::collections::btree_map::Entry::Occupied(slot)
            if project.assets.get(*slot.get()).is_none_or(|(_, old)| *old != path) =>
        {
            return Err(invalid(format!("conflicting asset: {dest}")));
        }
        std::collections::btree_map::Entry::Occupied(_) => {}
    }
    Ok(())
}

// Cargo may relink a path build-dependency without changing its published version.
pub(in crate::build) struct ToolIdentity {
    mode: OutputMode,
    executable: PathBuf,
    modified_nanos: u128,
    len: u64,
}

impl ToolIdentity {
    pub(in crate::build) fn current(mode: OutputMode) -> io::Result<Self> {
        let executable = crate::build_host::executable()?;
        let metadata = crate::files::bounded::metadata(&executable)?;
        let modified =
            metadata.modified()?.duration_since(std::time::UNIX_EPOCH).map_err(invalid)?;
        Ok(Self { mode, executable, modified_nanos: modified.as_nanos(), len: metadata.len() })
    }
}

struct KeyInputs<'a> {
    config: &'a str,
    lock: Option<&'a str>,
    out: &'a Path,
    tool: &'a ToolIdentity,
    cached: &'a [(PackageId, PathBuf)],
    maud: MaudVersion,
}

fn collect_inputs(
    project: &Project,
    out: &Path,
) -> io::Result<(BTreeMap<PathBuf, String>, Vec<PathBuf>)> {
    let mutable: BTreeSet<_> = project
        .local
        .iter()
        .chain(project.libs.iter().filter_map(|l| l.settings.types.as_ref()))
        .chain(project.assets.iter().map(|(_, path)| path))
        .collect();
    let watches: Vec<PathBuf> =
        mutable.into_iter().map(|path| checked_input(path, out)).collect::<io::Result<_>>()?;
    let paths: BTreeSet<PathBuf> =
        watches.iter().flat_map(|real| files(real)).collect::<io::Result<_>>()?;
    let mut index = crate::build::digests::Index::load(out)?;
    // Fingerprint the same manifest snapshot that drives selection and bundling.
    let manifests: BTreeMap<_, _> = project
        .packages
        .values()
        .map(|pkg| (pkg.root.join("package.json"), &pkg.source.bytes))
        .collect();
    let facts = paths
        .into_iter()
        .map(|path| {
            let digest = match manifests.get(&path) {
                Some(bytes) => crate::build::digest(bytes),
                None => index.hash(&path, |p| crate::files::bounded::open(p))?,
            };
            Ok((path, digest))
        })
        .collect::<io::Result<BTreeMap<_, _>>>()?;
    index.save(out)?;
    Ok((facts, watches))
}

fn fingerprint(inputs: &KeyInputs<'_>, facts: &BTreeMap<PathBuf, String>) -> String {
    // Bump the format when changing emitted code or selection semantics between releases.
    let mode_byte = match inputs.tool.mode {
        OutputMode::Plain => 0,
        OutputMode::Axum => 1,
    };
    let mut hash = Sha256Context::new();
    hash.update(b"sofi-build-v17");
    hash.update(&[
        u8::from(cfg!(feature = "minify-css")),
        u8::from(inputs.maud == MaudVersion::V028),
        mode_byte,
    ]);
    hash_field(&mut hash, crate::VERSION.as_bytes());
    hash_field(&mut hash, inputs.config.as_bytes());
    hash_field(&mut hash, inputs.lock.unwrap_or("").as_bytes());
    hash.update(&inputs.tool.modified_nanos.to_le_bytes());
    hash.update(&inputs.tool.len.to_le_bytes());
    hash_field(&mut hash, inputs.tool.executable.as_os_str().as_encoded_bytes());
    hash_field(&mut hash, inputs.out.as_os_str().as_encoded_bytes());
    hash.update(&facts.len().to_le_bytes());
    for (path, content) in facts {
        hash_field(&mut hash, path.as_os_str().as_encoded_bytes());
        hash_field(&mut hash, content.as_bytes());
    }
    hash.update(&inputs.cached.len().to_le_bytes());
    for (_, path) in inputs.cached {
        hash_field(&mut hash, path.as_os_str().as_encoded_bytes());
    }
    data_encoding::HEXLOWER.encode(&hash.finish())
}

// Frame variable-width fields so bytes cannot move across input boundaries.
fn hash_field(hash: &mut Sha256Context, bytes: &[u8]) {
    hash.update(&bytes.len().to_le_bytes());
    hash.update(bytes);
}

fn default_sources(root: &Path) -> impl Iterator<Item = (PathBuf, SourceKind)> {
    [(root.join("src"), SourceKind::Rust), (root.join("templates"), SourceKind::Html)].into_iter()
}

pub(in crate::build) fn mentions(project: &Project) -> io::Result<UsedMentions> {
    if !project.scan.is_empty() {
        let files = crate::files::read::project_sources(&project.root, &project.scan)?;
        return Ok(UsedMentions::scan(&files));
    }
    let files = default_sources(&project.root)
        .map(|(path, kind)| read_sources(&path, kind))
        .collect::<io::Result<Vec<_>>>()?;
    Ok(UsedMentions::scan_iter(files.iter().flatten()))
}

fn checked_input(path: &Path, out: &Path) -> io::Result<PathBuf> {
    let real = crate::files::bounded::canonicalize(path).map_err(scan_error(path))?;
    if real.starts_with(out) || out.starts_with(&real) {
        return Err(invalid(format!("build input overlaps OUT_DIR: {}", real.display())));
    }
    Ok(real)
}

fn read_sources(dir: &Path, layout: SourceKind) -> io::Result<Vec<SourceFile>> {
    if !scan_metadata(dir)?.is_some_and(|meta| meta.is_dir()) {
        return Ok(Vec::new());
    }
    files(dir)
        .filter_map(|file| file.and_then(|path| read_source(&path, layout)).transpose())
        .collect()
}

fn read_source(path: &Path, layout: SourceKind) -> io::Result<Option<SourceFile>> {
    let source = match layout {
        SourceKind::Html => crate::files::read::scan_file_kind(path),
        SourceKind::Rust => path.extension().is_some_and(|ext| ext == "rs").then_some(layout),
    };
    source
        .map(|kind| {
            let text = crate::files::read::text(path).map_err(scan_error(path))?;
            Ok(SourceFile { kind, text })
        })
        .transpose()
}

// Asset URLs include absolute prefixes and allow
// empty segments, but every byte must be safe without URL escaping.
fn safe_url(s: &str) -> bool {
    s.bytes().all(|c| c.is_ascii_alphanumeric() || b"/-_.@~".contains(&c))
        && !s.split('/').any(|p| matches!(p, "." | ".."))
}

fn cached_packages(
    pins: &Pins,
    cache: Option<&Cache>,
) -> Result<Vec<(PackageId, PathBuf)>, BuildError> {
    pins.iter()
        .map(|entry| {
            let id = PackageId::from(entry);
            let path = cache
                .map(|c| c.package(&entry.1.integrity))
                .filter(PackageDir::exists)
                .ok_or_else(|| BuildError::MissingPackage(id.clone()))?;
            Ok((id, path.path().into()))
        })
        .collect()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod url_policy_tests {
    #[rstest::rstest]
    #[case::scoped_package("@ui/button-1.0/_~.js", (true, true))]
    #[case::empty("", (true, false))]
    #[case::absolute("/assets", (true, false))]
    #[case::trailing_separator("assets/", (true, false))]
    #[case::empty_segment("assets//main.js", (true, false))]
    #[case::unicode("café.js", (false, true))]
    #[case::space("my file.js", (false, true))]
    #[case::current("assets/./main.js", (false, false))]
    #[case::parent("assets/..", (false, false))]
    #[case::encoded("assets/%2e", (false, false))]
    #[case::control("main\n.js", (false, false))]
    fn asset_and_module_url_paths(#[case] path: &str, #[case] expected: (bool, bool)) {
        assert_eq!(
            (crate::build::project::safe_url(path), sofi_types::exports::safe_url_path(path)),
            expected
        );
    }
}

#[cfg(test)]
mod fingerprint_tests {
    #[cfg(unix)]
    use std::io;
    use std::{collections::BTreeMap, path::Path};

    use sofi_codegen::OutputMode;
    #[cfg(unix)]
    use sofi_test_common::fixture;

    use crate::build::project::{KeyInputs, ToolIdentity, fingerprint};
    #[cfg(unix)]
    use crate::{
        build::{error::BuildError, project::load},
        packages::Cache,
    };

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::second_asset("assets = ['first.css', 'link/second.css']", None, "second.css")]
    #[case::bundle("bundle = 'link/app.min.js'", None, "app.min.js")]
    #[case::manifest("assets = ['first.css']", Some("link/custom.json"), "custom.json")]
    fn package_inputs_reject_symlinked_parents(
        #[case] options: &str,
        #[case] manifest: Option<&str>,
        #[case] file: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let ui = root.join("ui");
        crate::files::bounded::create_dir_all(&ui).unwrap();
        fixture::write(
            root.join("sofi.toml"),
            format!("[dependencies]\nui = {{ path = 'ui', {options} }}\n"),
        )
        .unwrap();
        let package = if let Some(path) = manifest {
            serde_json::json!({"name":"ui", "customElements": path})
        } else {
            serde_json::json!({"name":"ui"})
        };
        fixture::write(ui.join("package.json"), package.to_string()).unwrap();
        fixture::write(ui.join("first.css"), "").unwrap();
        fixture::write(root.join(file), "").unwrap();
        fixture::symlink(root, ui.join("link")).unwrap();
        let tool = ToolIdentity::current(OutputMode::Plain).unwrap();
        let error = load(root, &root.join("out"), None, &tool).err().unwrap();
        let path = crate::files::bounded::canonicalize(&ui).unwrap().join("link").join(file);
        assert!(
            matches!(&error, BuildError::Library { source, .. } if source.to_string() == format!("{} escapes package root", path.display())),
            "{error}"
        );
    }

    #[cfg(unix)]
    fn unpack_styles(dir: &Path) -> io::Result<()> {
        fixture::write(dir.join("package.json"), r#"{"name":"ui","version":"1.0.0"}"#)?;
        fixture::write(dir.join("b.css"), "")?;
        fixture::write(dir.join("a.css"), "")
    }

    #[cfg(unix)]
    #[test]
    fn cached_assets_keep_original_paths_and_canonical_file_watches() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        crate::files::bounded::create_dir_all(&out).unwrap();
        fixture::symlink(root, root.join("alias")).unwrap();
        let cache = Cache::new(root.join("alias/cache"));
        let integrity = crate::test_support::integrity(b"ui");
        let package = cache.package(&integrity);
        package.store(unpack_styles).unwrap();
        fixture::write(
            root.join("sofi.toml"),
            r#"
[dependencies]
ui = { version = "^1", assets = ["b.css", "a.css"] }
"#,
        )
        .unwrap();
        fixture::write(
            root.join("sofi.lock"),
            format!(
                r#"version = 1
[pins]
ui = {{ version = "1.0.0", integrity = "{integrity}" }}
"#
            ),
        )
        .unwrap();
        let tool = ToolIdentity::current(OutputMode::Plain).unwrap();
        let (project, fingerprint) = load(root, &out, Some(&cache), &tool).unwrap();
        assert!(fingerprint.watches.contains(&package.path().join("package.json")));
        let paths: Vec<_> = project.assets.iter().map(|(_, path)| path).collect();
        assert_eq!(paths, [&package.path().join("b.css"), &package.path().join("a.css")]);
        let canonical = |p| crate::files::bounded::canonicalize(p).unwrap();
        assert!(paths.iter().all(|p| fingerprint.watches.contains(&canonical(p))));
    }

    fn key(exe: &str, out: &str) -> String {
        let tool = ToolIdentity {
            mode: OutputMode::Plain,
            executable: exe.into(),
            modified_nanos: 1,
            len: 2,
        };
        let inputs = KeyInputs {
            config: "",
            lock: None,
            out: Path::new(out),
            tool: &tool,
            cached: &[],
            maud: sofi_codegen::MaudVersion::compiled(),
        };
        fingerprint(&inputs, &BTreeMap::new())
    }

    #[test]
    fn moving_a_path_segment_between_executable_and_output_invalidates_the_key() {
        assert_ne!(key("/bin/tool", "/app/out"), key("/bin/tool/app", "/out"));
    }
}
