//! Resolves only locked cache directories and explicitly configured local inputs.
use super::{BuildError, OutputMode, invalid};
use crate::{
    Cache, PackageId, PackageName, Pins,
    used::{SourceFile, SourceKind, UsedMentions},
};
use sha2::{Digest as _, Sha256};
use sofi_core::{
    codegen::{Backend, CodegenSettings, Layout},
    config::{ConfigEntries, Dependency, Source},
    file::File,
    package_json::PackageJson,
};
use sofi_io as fs;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

pub(super) struct Library {
    pub name: PackageName,
    pub manifest: PathBuf,
    pub settings: CodegenSettings,
    pub bundle: Option<String>,
}

pub(super) struct Project {
    root: PathBuf,
    pub entry_files: BTreeMap<String, PathBuf>,
    pub packages: BTreeMap<PackageName, super::bundle::PackageDir>,
    pub cached: Vec<(PackageId, PathBuf)>,
    pub local: Vec<PathBuf>,
    pub libs: Vec<Library>,
    pub styles: BTreeMap<usize, String>,
    pub assets: BTreeMap<String, PathBuf>,
    pub pins: Pins,
    pub prefix: String,
    pub module: String,
    pub backend: Backend,
    pub mode: OutputMode,
    pub scan: Vec<String>,
}

pub(super) struct Fingerprint {
    pub key: String,
    pub watches: BTreeSet<PathBuf>,
}

fn file_at(path: PathBuf) -> io::Result<File> {
    match super::text_bytes(&path) {
        Ok(bytes) => Ok(File::Found { path, bytes, mode: None }),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(File::Missing { path }),
        Err(err) => Err(err),
    }
}

fn children(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(dir)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", dir.display())))?
        .map(|e| Ok(e?.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

fn files(root: &Path) -> impl Iterator<Item = io::Result<PathBuf>> {
    crate::files::depth_first(root, |path| descend(root, path)).filter_map(Result::transpose)
}

fn descend(root: &Path, path: PathBuf) -> io::Result<(Vec<PathBuf>, Option<PathBuf>)> {
    if path != root {
        reject_link(&path)?;
    }
    if !fs::is_dir(&path) {
        return Ok((Vec::new(), Some(path)));
    }
    let mut paths = children(&path)?;
    paths.retain(|p| {
        !matches!(p.file_name().and_then(|n| n.to_str()), Some("target" | "node_modules" | ".git"))
    });
    paths.reverse();
    Ok((paths, None))
}

fn reject_link(path: &Path) -> io::Result<()> {
    if fs::is_symlink(path) {
        return Err(invalid(format!("symlink in build input: {}", path.display())));
    }
    Ok(())
}

pub(super) fn load(
    root: &Path,
    out: &Path,
    cache: Option<&Cache>,
    tool: &ToolIdentity,
) -> Result<(Project, Fingerprint), BuildError> {
    let cargo = root.join("Cargo.toml");
    let standalone = root.join("sofi.toml");
    // The CLI rejects two config files; a build script prefers Cargo metadata.
    let file = sofi_core::config::select_config_file(
        File::Missing { path: standalone.clone() },
        file_at(cargo.clone())?,
    )
    .map_err(|source| BuildError::ConfigFile(Box::new(source)))?;
    let file = match file {
        File::Missing { path } => file_at(path)?,
        found @ File::Found { .. } => found,
    };
    let (path, text) =
        file.into_text().map_err(|source| BuildError::ConfigFile(Box::new(source)))?;
    let (_, config) = sofi_core::config::read_file(&path, &text)
        .map_err(|problems| BuildError::Configuration { path, problems })?;
    let cached = cached_packages(&config.pins, cache)?;
    let module = config.build.module.clone().unwrap_or_else(|| "ui.rs".to_owned());
    if !module
        .strip_suffix(".rs")
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
    {
        return Err(BuildError::InvalidInput(
            "build.module must be a simple .rs filename".to_owned(),
        ));
    }
    let prefix = config
        .vendor
        .as_ref()
        .and_then(|v| v.url_prefix.as_ref())
        .cloned()
        .unwrap_or_default()
        .to_string();
    if !prefix.starts_with('/') || !safe_url(&prefix) {
        return Err(BuildError::InvalidInput(
            "vendor.url-prefix must be a static site-relative mount path".to_owned(),
        ));
    }
    let backend = config.build.backend.unwrap_or_default();
    let scan = config.vendor.as_ref().map(|v| v.scan.clone()).unwrap_or_default();
    let scan_watches = scan.iter().filter_map(|pattern| scan_watch(root, pattern));
    let watches: BTreeSet<_> = [cargo, root.join("src")]
        .into_iter()
        .chain([standalone, root.join("templates")].into_iter().filter(|p| fs::exists(p)))
        .chain(scan_watches)
        .chain(cached.iter().map(|(_, p)| p.join("package.json")))
        .collect();
    watches
        .iter()
        .filter(|p| fs::exists(p))
        .try_for_each(|watch| checked_input(watch, out).map(drop))?;
    let mut project = Project {
        root: root.into(),
        cached,
        local: Vec::new(),
        entry_files: BTreeMap::new(),
        packages: BTreeMap::new(),
        libs: Vec::new(),
        styles: BTreeMap::new(),
        assets: BTreeMap::new(),
        pins: config.pins.clone(),
        prefix,
        module,
        backend,
        mode: super::output_mode(),
        scan,
    };
    let additions = config
        .dependencies
        .iter()
        .map(|(name, dep)| {
            add(&mut project, name, dep, &config)
                .map_err(|source| BuildError::Library { name: name.clone(), source })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (local, libs): (Vec<_>, Vec<_>) = additions.into_iter().unzip();
    project.local = local.into_iter().flatten().collect();
    project.libs = libs.into_iter().flatten().collect();
    project.backend = head_backend(&project.libs, config.build.backend)?;
    let (facts, additional) = collect_inputs(&project, out)?;
    let watches = watches.into_iter().chain(additional).collect();
    let inputs =
        KeyInputs { config: &text, out, tool, mode: project.mode, cached: &project.cached };
    let key = fingerprint(&inputs, &facts);
    let fingerprint = Fingerprint { key, watches };
    Ok((project, fingerprint))
}

fn scan_watch(root: &Path, pattern: &str) -> Option<PathBuf> {
    let dir_prefix: PathBuf =
        pattern.split(['/', '\\']).take_while(|seg| !seg.contains(['*', '?'])).collect();
    let candidate =
        if dir_prefix.as_os_str().is_empty() { root.to_path_buf() } else { root.join(dir_prefix) };
    fs::exists(&candidate).then_some(candidate)
}

fn add(
    project: &mut Project,
    name: &PackageName,
    dep: &Dependency,
    config: &ConfigEntries,
) -> io::Result<(Option<PathBuf>, Option<Library>)> {
    let (source, settings, build_options) = match dep {
        Dependency::WithOutput(lib) => (&lib.source, Some(&lib.settings), None),
        Dependency::WithoutOutput(source, options) => {
            (source, None, (!options.is_empty()).then_some(options))
        }
    };
    let root = match source {
        Source::Path(path) => fs::canonicalize(project.root.join(path))?,
        Source::Registry(range) => project
            .cached
            .iter()
            .find(|(id, _)| &id.name == name && range.allows(&id.version))
            .map(|(_, p)| p.clone())
            .ok_or_else(|| {
                invalid(format!("no matching pin for {name}@{range}; run 'sofi update'"))
            })?,
    };
    let local = matches!(source, Source::Path(_)).then(|| root.clone());
    let package: PackageJson =
        serde_json::from_slice(&super::text_bytes(&root.join("package.json"))?).map_err(invalid)?;
    if package.name.as_ref() != Some(name) {
        return Err(invalid(format!("package.json at {} does not name {name}", root.display())));
    }
    verify_requirements(name, &package, config)?;
    project
        .packages
        .entry(name.clone())
        .or_insert_with(|| super::bundle::PackageDir::resolved(&root, &package));
    let id =
        package.version.as_ref().map(|v| format!("{name}@{v}")).unwrap_or_else(|| name.to_string());
    config
        .assets
        .get(name)
        .into_iter()
        .flatten()
        .try_for_each(|asset| add_assets(project, &root, &id, asset.as_path()))?;
    let bundle = explicit_entry(project, (&root, &id), name, config)?;
    if package.custom_elements.is_none() && settings.is_none() && build_options.is_none() {
        return Ok((local, None));
    }
    let manifest = package
        .custom_elements_target()
        .ok_or_else(|| invalid(format!("{name} has no valid customElements path")))?
        .join_under(&root);
    inside(&root, &manifest)?;
    let mut settings = match (settings, build_options) {
        (Some(settings), _) => settings.clone(),
        (None, Some(opts)) => CodegenSettings {
            types: opts.types.clone(),
            backend: opts.backend.unwrap_or(project.backend),
            only: opts.only.clone(),
            except: opts.except.clone(),
            rename: opts.rename.clone(),
            strip_prefix: opts.strip_prefix.clone(),
            meta: opts.meta,
            serde: opts.serde,
            tokens: opts.tokens.clone(),
            ..CodegenSettings::default()
        },
        (None, None) => CodegenSettings { backend: project.backend, ..CodegenSettings::default() },
    };
    if settings.layout != Layout::File {
        return Err(invalid(format!(
            "{name}: build.rs produces one include module; use layout = 'file'"
        )));
    }
    settings.types = settings.types.map(|p| project.root.join(p));
    settings.tokens = settings.tokens.iter().map(|p| project.root.join(p)).collect();
    settings.tokens.iter().try_for_each(|token| {
        let filename = token
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| invalid("invalid token filename"))?;
        asset(project, format!("tokens/{name}/{filename}"), token.clone())
    })?;
    Ok((local, Some(Library { name: name.clone(), manifest, settings, bundle })))
}

fn verify_requirements(
    owner: &PackageName,
    package: &PackageJson,
    config: &ConfigEntries,
) -> io::Result<()> {
    package.required_dependencies().into_iter().try_for_each(|(name, range)| {
        let local = matches!(
            config.dependencies.get(name),
            Some(
                Dependency::WithOutput(sofi_core::config::LibraryGeneration {
                    source: Source::Path(_),
                    ..
                }) | Dependency::WithoutOutput(Source::Path(_), _)
            )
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
    (root, id): (&Path, &str),
    name: &PackageName,
    config: &ConfigEntries,
) -> io::Result<Option<String>> {
    let Some(rel) = config.bundle_file(name) else {
        return Ok(None);
    };
    add_assets(project, root, id, rel)?;
    let specifier = name.to_string();
    project.entry_files.entry(specifier.clone()).or_insert_with(|| root.join(rel));
    Ok(Some(specifier))
}

fn add_assets(project: &mut Project, root: &Path, id: &str, rel: &Path) -> io::Result<()> {
    let path = root.join(rel);
    inside(root, &path)?;
    files(&path).try_for_each(|file| {
        let p = file?;
        let relative = p
            .strip_prefix(root)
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
    if project.assets.get(&dest).is_some_and(|old| *old != path) {
        return Err(invalid(format!("conflicting asset: {dest}")));
    }
    if Path::new(&dest).extension().is_some_and(|ext| ext == "css")
        && !project.assets.contains_key(&dest)
    {
        // Keep stylesheet cascade order even though assets are keyed by URL.
        project.styles.entry(project.assets.len()).or_insert_with(|| dest.clone());
    }
    project.assets.entry(dest).or_insert(path);
    Ok(())
}

// Cargo may relink a path build-dependency without changing its published version.
pub(super) struct ToolIdentity {
    executable: PathBuf,
    modified_nanos: u128,
    len: u64,
}

impl ToolIdentity {
    pub(super) fn current() -> io::Result<Self> {
        let executable = fs::current_exe()?;
        let metadata = fs::metadata(&executable)?;
        let modified =
            metadata.modified()?.duration_since(std::time::UNIX_EPOCH).map_err(invalid)?;
        Ok(Self { executable, modified_nanos: modified.as_nanos(), len: metadata.len() })
    }
}

struct KeyInputs<'a> {
    config: &'a str,
    out: &'a Path,
    tool: &'a ToolIdentity,
    mode: OutputMode,
    cached: &'a [(PackageId, PathBuf)],
}

fn collect_file(
    facts: &mut BTreeMap<PathBuf, String>,
    file: io::Result<PathBuf>,
) -> io::Result<()> {
    facts.entry(file?).or_default();
    Ok(())
}

fn collect_inputs(
    project: &Project,
    out: &Path,
) -> io::Result<(BTreeMap<PathBuf, String>, Vec<PathBuf>)> {
    let mutable: BTreeSet<_> = project
        .local
        .iter()
        .chain(project.libs.iter().filter_map(|l| l.settings.types.as_ref()))
        .chain(project.assets.values())
        .collect();
    let mut facts = BTreeMap::new();
    let watches = mutable
        .into_iter()
        .map(|path| {
            let real = checked_input(path, out)?;
            files(&real).try_for_each(|file| collect_file(&mut facts, file))?;
            Ok(real)
        })
        .collect::<io::Result<_>>()?;
    let mut index = super::digests::Index::load(out)?;
    for (path, content) in &mut facts {
        *content = index.hash(path, |p| fs::open(p))?;
    }
    index.save(out)?;
    Ok((facts, watches))
}

fn fingerprint(inputs: &KeyInputs<'_>, facts: &BTreeMap<PathBuf, String>) -> String {
    // Bump the format when changing emitted code or selection semantics between releases.
    let mut hash = Sha256::new();
    hash.update(b"sofi-build-v8");
    hash.update([
        u8::from(cfg!(feature = "maud-macro")),
        match inputs.mode {
            OutputMode::Plain => 0,
            OutputMode::Axum => 1,
        },
    ]);
    hash_field(&mut hash, env!("CARGO_PKG_VERSION").as_bytes());
    hash_field(&mut hash, inputs.config.as_bytes());
    hash.update(inputs.tool.modified_nanos.to_le_bytes());
    hash.update(inputs.tool.len.to_le_bytes());
    hash_field(&mut hash, inputs.tool.executable.as_os_str().as_encoded_bytes());
    hash_field(&mut hash, inputs.out.as_os_str().as_encoded_bytes());
    hash.update(facts.len().to_le_bytes());
    for (path, content) in facts {
        hash_field(&mut hash, path.as_os_str().as_encoded_bytes());
        hash_field(&mut hash, content.as_bytes());
    }
    hash.update(inputs.cached.len().to_le_bytes());
    for (_, path) in inputs.cached {
        hash_field(&mut hash, path.as_os_str().as_encoded_bytes());
    }
    data_encoding::HEXLOWER.encode(&hash.finalize())
}

// Frame variable-width fields so bytes cannot move across input boundaries.
fn hash_field(hash: &mut Sha256, bytes: &[u8]) {
    hash.update(bytes.len().to_le_bytes());
    hash.update(bytes);
}

pub(super) fn mentions(project: &Project) -> io::Result<UsedMentions> {
    if !project.scan.is_empty() {
        let files =
            crate::files::read::project_sources_with_scan(&project.root, None, &project.scan)?;
        return Ok(UsedMentions::scan(&files));
    }
    let files = [
        (project.root.join("src"), SourceKind::Rust),
        (project.root.join("templates"), SourceKind::Html),
    ]
    .into_iter()
    .map(|(path, kind)| read_sources(&path, kind))
    .collect::<io::Result<Vec<_>>>()?
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    Ok(UsedMentions::scan(&files))
}

fn head_backend(libs: &[Library], configured: Option<Backend>) -> io::Result<Backend> {
    if let Some(b) = configured {
        return Ok(b);
    }
    let backend = libs.first().map(|l| l.settings.backend).unwrap_or_default();
    if libs.iter().any(|l| l.settings.backend != backend) {
        return Err(invalid("mixed backends: set build.backend for the shared head helper"));
    }
    Ok(backend)
}

fn checked_input(path: &Path, out: &Path) -> io::Result<PathBuf> {
    let real = fs::canonicalize(path)?;
    if real.starts_with(out) || out.starts_with(&real) {
        return Err(invalid(format!("build input overlaps OUT_DIR: {}", real.display())));
    }
    Ok(real)
}

fn read_sources(dir: &Path, layout: SourceKind) -> io::Result<Vec<SourceFile>> {
    if !fs::is_dir(dir) {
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
            let text = crate::files::read::text(path).map_err(|err| super::at_path(path, &err))?;
            Ok(SourceFile { kind, text })
        })
        .transpose()
}

fn safe_url(s: &str) -> bool {
    s.bytes().all(|c| c.is_ascii_alphanumeric() || b"/-_.@~".contains(&c))
        && !s.split('/').any(|p| matches!(p, "." | ".."))
}

fn inside(root: &Path, file: &Path) -> io::Result<()> {
    if fs::canonicalize(file)?.starts_with(fs::canonicalize(root)?) {
        Ok(())
    } else {
        Err(invalid(format!("{} escapes package root", file.display())))
    }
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
                .filter(crate::PackageDir::exists)
                .ok_or_else(|| BuildError::MissingPackage(id.clone()))?;
            Ok((id, path.path().into()))
        })
        .collect()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod fingerprint_tests {
    use super::*;

    fn key(exe: &str, out: &str) -> String {
        let tool = ToolIdentity { executable: exe.into(), modified_nanos: 1, len: 2 };
        let inputs = KeyInputs {
            config: "",
            out: Path::new(out),
            tool: &tool,
            mode: OutputMode::Plain,
            cached: &[],
        };
        fingerprint(&inputs, &BTreeMap::new())
    }

    #[test]
    fn moving_a_path_segment_between_executable_and_output_invalidates_the_key() {
        assert_ne!(key("/bin/tool", "/app/out"), key("/bin/tool/app", "/out"));
    }
}
