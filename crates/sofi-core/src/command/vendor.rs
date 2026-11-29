//! `sofi vendor`: the files a browser loads, from the cache and the library
//! folders, into a directory a web server serves.

use alloc::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::{
    command::{
        Command,
        fetch::{self, Fetch},
    },
    config::{Assets, Bundles},
    exchange::{CacheKeys, InCache},
    file::{self, Dir, Dirs, File, Paths},
    integrity::Integrity,
    package_json::{is_runtime_file, lacks_runtime_files},
    package_name::{PackageId, PackageName},
    plan::{
        Plan, Project,
        answer::{Cached, Listed, Read},
        stage::{Settled, Stage},
    },
    range::{ParseError, Version},
    report::Report,
};

/// Copies the JavaScript of the libraries into a directory a server serves.
#[derive(Debug, Clone, clap::Args)]
pub struct Vendor {
    /// The directory to write `<name>@<version>/...` into, for example `static/vendor`
    pub dir: PathBuf,
    /// The library's custom-elements.json; the nearest package.json above it is resolved like a registry library's [default: the path libraries and the `[pins]` of the config file]
    #[arg(long, value_name = "PATH")]
    pub manifest: Option<PathBuf>,
    /// The config file read when there is no `--manifest`
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// The cache to read packages from; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

/// Why the files cannot be vendored.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// A file to copy is gone, or cannot be used.
    #[error(transparent)]
    #[diagnostic(transparent)]
    File(#[from] file::Error),
    /// A package is pinned and there is no cache directory to find it in.
    #[error("there is no cache directory")]
    #[diagnostic(help("set XDG_CACHE_HOME or HOME"))]
    NoCache,
    /// The name of the library's package.json, which names its vendor
    /// directory, is not a package name.
    #[error("cannot vendor the library at {}", path.display())]
    Library {
        /// The library folder.
        path: PathBuf,
        /// Why the name is not one.
        #[source]
        source: ParseError,
    },
    /// The `version` of a package.json is not a version.
    #[error("{text} in {} is not a version", path.display())]
    NotAVersion {
        /// The package.json.
        path: PathBuf,
        /// Its `version`.
        text: String,
    },
    /// An entry lists an asset the package does not have.
    #[error("{name} lists the asset {} and the package has no such file", path.display())]
    NoAsset {
        /// The entry.
        name: PackageName,
        /// The listed path.
        path: PathBuf,
    },
    /// Strict vendoring cannot identify the requested library and version.
    #[error("cannot locate the package or version for bundle {0}")]
    BundlePackage(PackageName),
    /// The package does not contain its configured bundle as a regular file.
    #[error("{name} does not contain the configured bundle {}", path.display())]
    MissingBundle {
        /// The configured dependency.
        name: PackageName,
        /// The package-relative bundle.
        path: PathBuf,
    },
    /// An earlier publication or a user file would remain beside a strict bundle.
    #[error("unexpected existing vendor file {}", path.display())]
    #[diagnostic(help(
        "choose a fresh vendor directory or move the existing file before retrying"
    ))]
    Stale {
        /// The existing file.
        path: PathBuf,
    },
    /// Another package needs the original modules from a bundle-only dependency.
    #[error("{from} needs modules from {bundle}, which is configured to publish only its bundle")]
    BundleRequired {
        /// The ordinary module package.
        from: PackageName,
        /// Its dependency.
        bundle: PackageName,
    },
    /// An ordinary package lacks readable metadata for selecting its dependencies.
    #[error("cannot read dependencies from {}", path.display())]
    DependencyMetadata {
        /// The package manifest.
        path: PathBuf,
        /// The parse error when the manifest exists.
        #[source]
        source: Option<serde_json::Error>,
    },
}

impl Command for Vendor {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        let Self { dir, manifest, config, .. } = self;
        match manifest {
            Some(path) => vendor_manifest(project, dir, path),
            None => vendor_config(project, dir, config),
        }
    }
}

/// The folder's dependencies are searched, as `sofi add` searches a path library's.
fn vendor_manifest(project: Project<'_>, out: PathBuf, manifest: PathBuf) -> Plan<'_, Report> {
    let project_packages = fetch::resolve_manifest_dependencies(project, &manifest)
        .map(fetch::packages_from_resolution);
    plan_vendor(project_packages, out, Some(manifest))
}

/// The config file has its pins already.
fn vendor_config(project: Project<'_>, out: PathBuf, config: PathBuf) -> Plan<'_, Report> {
    let flags = Fetch { manifest: None, config, cache: None };
    plan_vendor(fetch::config_packages(project, flags), out, None)
}

/// Plans file copies under `out` from the config entries or manifest dependencies.
fn plan_vendor<S: Stage<Settled = S> + Settled>(
    project_packages: Plan<'_, fetch::ProjectPackages, S>,
    out: PathBuf,
    manifest: Option<PathBuf>,
) -> Plan<'_, Report> {
    project_packages
        .map(|project_packages| VendorSources { project_packages, out, manifest }) // pure:   what is to be vendored
        .cached() //                                                                  effect: where the cache keeps each package
        .map(VendorSources::package_directories)
        .read()
        .try_map(select_packages)
        .list()
        .try_map(planned_copies)
        .read()
        .try_map(CopyPlan::report_changes)
        .report()
}

/// The packages and libraries to vendor, and where to.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct VendorSources {
    project_packages: fetch::ProjectPackages,
    out: PathBuf,
    manifest: Option<PathBuf>,
}

impl CacheKeys for VendorSources {
    fn cache_keys(&self) -> Vec<Integrity> {
        self.releases().into_iter().map(|(_, integrity)| integrity).collect()
    }
}

/// The folder of a package that is in the cache, or of a library.
fn in_cache(
    (id, found): (PackageId, InCache),
) -> Result<(Option<PackageId>, PathBuf), (PackageName, Error)> {
    match found {
        InCache::Dir(path) => Ok((Some(id), path)),
        InCache::Absent => Err((id.name.clone(), file::Error::Uncached(id).into())),
        InCache::NoCache => Err((id.name, Error::NoCache)),
    }
}

/// Available package folders and pins whose cache entries are missing.
#[derive(Debug)]
struct PackageDirectories {
    folders: Vec<(Option<PackageId>, PathBuf)>,
    unavailable: Vec<(PackageName, Error)>,
    pinned_packages: Vec<PackageId>,
    assets: Assets,
    bundles: Bundles,
    out: PathBuf,
    manifest: Option<PathBuf>,
}

impl VendorSources {
    fn releases(&self) -> Vec<(PackageId, Integrity)> {
        let bundles = self.project_packages.bundles();
        let only_bundles = !bundles.files.is_empty() && bundles.files.len() == bundles.roots.len();
        self.project_packages
            .pins()
            .iter()
            .filter(|(name, _)| !only_bundles || bundles.files.contains_key(*name))
            .map(|pin| (PackageId::from(pin), pin.1.integrity.clone()))
            .collect()
    }

    fn package_directories(cached: Cached<Self>) -> PackageDirectories {
        let (sources, found) = cached.into_parts();
        let ids = sources.releases().into_iter().map(|(id, _)| id);
        let Self { project_packages, out, manifest } = sources;
        let (available, unavailable): (Vec<_>, Vec<_>) =
            ids.zip(found).map(in_cache).partition(Result::is_ok);
        let libraries = project_packages.libraries().iter().map(|root| (None, root.clone()));
        PackageDirectories {
            folders: libraries.chain(available.into_iter().filter_map(Result::ok)).collect(),
            unavailable: unavailable.into_iter().filter_map(Result::err).collect(),
            pinned_packages: project_packages.pins().iter().map(PackageId::from).collect(),
            assets: project_packages.assets().clone(),
            bundles: project_packages.bundles().clone(),
            out,
            manifest,
        }
    }
}

impl Paths for PackageDirectories {
    fn paths(&self) -> Vec<PathBuf> {
        self.folders.iter().map(|(_, root)| root.join("package.json")).collect()
    }
}

#[derive(Debug)]
struct Package {
    name: Option<PackageName>,
    label: Option<String>,
    root: PathBuf,
    cached: bool,
    metadata: File,
}

fn package_of((id, root): (Option<PackageId>, PathBuf), metadata: File) -> Result<Package, Error> {
    let (name, label, cached) = if let Some(id) = id {
        (Some(id.name.clone()), Some(id.to_string()), true)
    } else {
        let json = parse_package_json(&metadata).ok();
        let name = json.as_ref().and_then(|j| j.get("name")?.as_str()?.parse().ok());
        (name, library_label(json.as_ref(), &root)?, false)
    };
    Ok(Package { name, label, root, cached, metadata })
}

fn dependencies(
    package: &Package,
    from: &PackageName,
    bundles: &Bundles,
) -> Result<BTreeSet<PackageName>, Error> {
    let json = parse_package_json(&package.metadata)?;
    let optional = |name: &str| {
        package.cached
            && (json.get("optionalDependencies").is_some_and(|deps| deps.get(name).is_some())
                || json
                    .get("peerDependenciesMeta")
                    .and_then(|meta| meta.get(name))
                    .and_then(|meta| meta.get("optional"))
                    .and_then(serde_json::Value::as_bool)
                    == Some(true))
    };
    let dependencies: BTreeSet<_> = ["dependencies", "peerDependencies"]
        .into_iter()
        .filter_map(|field| json.get(field)?.as_object())
        .flat_map(serde_json::Map::keys)
        .filter(|name| !optional(name))
        .filter_map(|name| name.parse::<PackageName>().ok())
        .collect();
    if let Some(bundle) = dependencies.iter().find(|name| bundles.files.contains_key(*name)) {
        return Err(Error::BundleRequired { from: from.clone(), bundle: bundle.clone() });
    }
    Ok(dependencies)
}

/// Ordinary roots need their transitive modules. A standalone bundle needs only itself.
fn required_packages(
    packages: &[Package],
    bundles: &Bundles,
) -> Result<BTreeSet<PackageName>, Error> {
    let ordinary: BTreeMap<_, _> = packages
        .iter()
        .filter_map(|p| Some((p.name.as_ref()?, p)))
        .filter(|(name, _)| !bundles.files.contains_key(*name))
        .collect();
    let visit = |name: &PackageName,
                 seen: &mut BTreeSet<PackageName>,
                 pending: &mut BTreeSet<PackageName>|
     -> Result<(), Error> {
        let deps = ordinary
            .get(name)
            .map(|p| dependencies(p, name, bundles))
            .transpose()?
            .unwrap_or_default();
        let mut fresh = deps.difference(seen).cloned().collect(); // mut: drained into the work list.
        seen.append(&mut BTreeSet::clone(&fresh));
        pending.append(&mut fresh);
        Ok(())
    };
    let mut seen = bundles.roots.clone(); // mut: accumulates already scheduled names, including cycles.
    let mut pending = seen.clone(); // mut: drives the work list until every reachable name is visited.
    core::iter::from_fn(|| Some(visit(&pending.pop_first()?, &mut seen, &mut pending)))
        .collect::<Result<(), Error>>()?;
    Ok(seen)
}

#[derive(Debug)]
struct VendorSelection {
    packages: Vec<Package>,
    assets: Assets,
    destinations: BTreeMap<PathBuf, Vec<PathBuf>>,
    out: PathBuf,
    manifest: Option<PathBuf>,
}

fn select_packages(read: Read<PackageDirectories>) -> Result<VendorSelection, Error> {
    let (
        PackageDirectories {
            folders,
            unavailable,
            pinned_packages,
            assets,
            bundles,
            out,
            manifest,
        },
        metadata_files,
    ) = read.into_parts();
    let packages = folders
        .into_iter()
        .zip(metadata_files)
        .map(|(folder, json)| package_of(folder, json))
        .collect::<Result<Vec<_>, _>>()?;
    let has_bundles = !bundles.files.is_empty();
    let reachable_packages =
        if has_bundles { required_packages(&packages, &bundles)? } else { BTreeSet::new() };
    let is_required = |name: &PackageName| !has_bundles || reachable_packages.contains(name);
    if let Some((_, error)) = unavailable.into_iter().find(|(name, _)| is_required(name)) {
        return Err(error);
    }
    if let Some(name) = bundles
        .files
        .keys()
        .find(|name| !packages.iter().any(|p| p.name.as_ref() == Some(*name) && p.label.is_some()))
    {
        return Err(Error::BundlePackage(name.clone()));
    }
    let packages: Vec<_> =
        packages.into_iter().filter(|p| p.name.as_ref().is_none_or(&is_required)).collect();
    let bundled = packages.iter().filter_map(|p| {
        let name = p.name.as_ref()?;
        let bundle = bundles.files.get(name)?;
        let paths = core::iter::once(bundle)
            .chain(assets.get(name).into_iter().flatten())
            .map(|file| file.as_path().to_owned())
            .collect();
        Some((out.join(p.label.as_ref()?), paths))
    });
    let unused = pinned_packages
        .into_iter()
        .filter(|id| !is_required(&id.name))
        .map(|id| (out.join(id.to_string()), Vec::new()));
    let destinations = bundled.chain(unused).collect();
    Ok(VendorSelection { packages, assets, destinations, out, manifest })
}

fn source_dir(selection: &VendorSelection, package: &Package) -> Dir {
    let paths = package
        .label
        .as_ref()
        .and_then(|label| selection.destinations.get(&selection.out.join(label)));
    match paths {
        Some(files) => Dir::Bundle { root: package.root.clone(), files: files.clone() },
        None => Dir::Folder(package.root.clone()),
    }
}

impl Dirs for VendorSelection {
    fn dirs(&self) -> Vec<Dir> {
        self.packages
            .iter()
            .map(|package| source_dir(self, package))
            .chain(self.destinations.keys().cloned().map(Dir::VendorDestination))
            .collect()
    }
}

fn parse_package_json(file: &File) -> Result<serde_json::Value, Error> {
    match file {
        File::Found { bytes, path, .. } => serde_json::from_slice(bytes).map_err(|source| {
            Error::DependencyMetadata { path: path.clone(), source: Some(source) }
        }),
        File::Missing { path } => {
            Err(Error::DependencyMetadata { path: path.clone(), source: None })
        }
    }
}

/// The `name@version` a library is vendored under, from its package.json;
/// none when it has no name and version. Both become a path, so a name or a
/// version that is not one is an error.
fn library_label(json: Option<&serde_json::Value>, root: &Path) -> Result<Option<String>, Error> {
    let field = |key| json.and_then(|json| json.get(key)?.as_str());
    let (Some(name), Some(version)) = (field("name"), field("version")) else {
        return Ok(None);
    };
    let name = name
        .parse::<PackageName>()
        .map_err(|source| Error::Library { path: root.to_owned(), source })?;
    // The semver error says only that it failed, which the head already says.
    let version = Version::parse(version).map_err(|_| Error::NotAVersion {
        path: root.join("package.json"),
        text: version.to_owned(),
    })?;
    Ok(Some(format!("{name}@{version}")))
}

/// The files to copy of one source, and what is said of them.
#[derive(Debug)]
struct CopyGroup {
    label: String,
    pairs: Vec<(PathBuf, PathBuf)>,
}

impl CopyGroup {
    /// Each pair of the group, as one of group number `group_index`.
    fn with_group_index(self, group_index: usize) -> impl Iterator<Item = CopyPaths> {
        self.pairs.into_iter().map(move |(from, to)| CopyPaths { group: group_index, from, to })
    }
}

fn group(
    package: &Package,
    files: &[PathBuf],
    selection: &VendorSelection,
) -> Result<Option<CopyGroup>, Error> {
    let Some(label) = &package.label else {
        return Ok(Some(CopyGroup {
            label: package.root.display().to_string(),
            pairs: Vec::new(),
        }));
    };
    let to = selection.out.join(label);
    let pair = |path: &Path| (package.root.join(path), to.join(path));
    let expected = selection.destinations.get(&to);
    if let Some(name) = &package.name
        && let Some(path) = expected.into_iter().flatten().find(|path| !files.contains(path))
    {
        return Err(Error::MissingBundle { name: name.clone(), path: path.clone() });
    }
    if let Some(paths) = expected {
        let pairs = paths.iter().map(|path| pair(path)).collect();
        return Ok(Some(CopyGroup { label: label.clone(), pairs }));
    }
    let listed = package
        .name
        .as_ref()
        .and_then(|n| selection.assets.get(n))
        .map(Vec::as_slice)
        .unwrap_or_default();
    if let Some((name, asset)) = package
        .name
        .as_ref()
        .zip(listed.iter().find(|asset| !files.iter().any(|p| p.starts_with(asset.as_path()))))
    {
        return Err(Error::NoAsset { name: name.clone(), path: asset.as_path().to_owned() });
    }
    if package.cached
        && listed.is_empty()
        && lacks_runtime_files(files.iter().map(PathBuf::as_path))
    {
        return Ok(None);
    }
    let pairs = files
        .iter()
        .filter(|file| {
            is_runtime_file(file) || listed.iter().any(|a| file.starts_with(a.as_path()))
        })
        .map(|p| pair(p))
        .collect();
    Ok(Some(CopyGroup { label: label.clone(), pairs }))
}

/// A file to copy, and the group that says how many of its kind were written.
#[derive(Debug)]
struct CopyPaths {
    group: usize,
    from: PathBuf,
    to: PathBuf,
}

/// Each file to copy, from where it is to its target, and what is said of
/// each group of them, and the count of packages left out.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct CopyPlan {
    group_labels: Vec<String>,
    pairs: Vec<CopyPaths>,
    skipped: usize,
    out: PathBuf,
}

/// The files to copy. A manifest given as a flag names one group of
/// everything; the config file names one group for each library and pin.
fn planned_copies(listed: Listed<VendorSelection>) -> Result<CopyPlan, Error> {
    let (selection, dirs) = listed.into_parts();
    let mut existing = dirs.iter().skip(selection.packages.len()); // mut: find_map consumes the listing iterator.
    if let Some(path) = existing.find_map(|(_, root, files)| {
        let expected = selection.destinations.get(root)?;
        files.iter().find(|path| !expected.contains(path)).map(|path| root.join(path))
    }) {
        return Err(Error::Stale { path });
    }
    let planned = selection
        .packages
        .iter()
        .zip(&dirs)
        .map(|(p, (_, _, files))| group(p, files, &selection))
        .collect::<Result<Vec<_>, _>>()?;
    let VendorSelection { manifest, out, .. } = selection;
    let skipped = planned.iter().filter(|group| group.is_none()).count();
    let groups: Vec<CopyGroup> = planned.into_iter().flatten().collect();
    let group_labels = match &manifest {
        Some(manifest) => vec![manifest.display().to_string()],
        None => groups.iter().map(|group| group.label.clone()).collect(),
    };
    // With a manifest every pair is of group 0, the one line.
    let per_package = usize::from(manifest.is_none());
    let pairs = groups
        .into_iter()
        .enumerate()
        .flat_map(|(at, group)| group.with_group_index(at * per_package))
        .collect();
    Ok(CopyPlan { group_labels, pairs, skipped, out })
}

/// Each file, then its target: read in pairs.
impl Paths for CopyPlan {
    fn paths(&self) -> Vec<PathBuf> {
        self.pairs.iter().flat_map(|pair| [pair.from.clone(), pair.to.clone()]).collect()
    }
}

/// A file to write, as the report has it: its bytes and its mode.
type Copy = (PathBuf, (Vec<u8>, Option<u32>));

/// The file to write for `pair` when its target differs from it; the second
/// argument is the file and its target as read.
fn changed_file(
    pair: &CopyPaths,
    [from, target]: &[File; 2],
) -> Option<Result<(usize, Copy), Error>> {
    match (from, target) {
        (File::Missing { path }, _) => {
            Some(Err(file::Error::Missing { path: path.clone() }.into()))
        }
        (File::Found { bytes, mode, .. }, File::Found { bytes: there, mode: actual, .. })
            if there == bytes && mode.is_none_or(|mode| Some(mode & 0o755) == *actual) =>
        {
            None
        }
        (File::Found { bytes, mode, .. }, _) => {
            // Never the write bits of group and others, nor setuid, setgid or sticky.
            let mode = mode.map(|mode| mode & 0o755);
            Some(Ok((pair.group, (pair.to.clone(), (bytes.clone(), mode)))))
        }
    }
}

/// The line that says how many of `file_writes` are of group `index`, called `label`.
fn group_summary(index: usize, label: &str, file_writes: &[(usize, Copy)], out: &Path) -> String {
    let count = file_writes.iter().filter(|(group, _)| *group == index).count();
    format!("{label}: {count} files written to {}", out.display())
}

impl CopyPlan {
    /// Each file whose target differs, with its bytes and its mode, and a line
    /// for each group: how many files it wrote.
    fn report_changes(read: Read<Self>) -> Result<Report, Error> {
        let (Self { group_labels, pairs, skipped, out }, found) = read.into_parts();
        let file_writes = pairs
            .iter()
            .zip(found.as_chunks::<2>().0)
            .filter_map(|(pair, files)| changed_file(pair, files))
            .collect::<Result<Vec<_>, _>>()?;
        let group_summaries = group_labels
            .iter()
            .enumerate()
            .map(|(index, label)| group_summary(index, label, &file_writes, &out));
        let plural = "s".repeat(usize::from(skipped != 1));
        let skipped_summary =
            (skipped > 0).then(|| format!("skipped {skipped} type-only package{plural}"));
        let lines = group_summaries.chain(skipped_summary).collect();
        let files = file_writes.into_iter().map(|(_, copy)| copy).collect::<BTreeMap<_, _>>();
        Ok(Report { files, generated_under: vec![out], lines, ..Report::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::{pending_request, round_error, round_report, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Request, Responses},
    };
    use rstest::rstest;

    const CONFIG: &str = "[dependencies]\n\n[pins]\nkit = { version = \"1.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
    const CACHED: &str = "cache/kit@1.0.0";

    fn vendor() -> Vendor {
        Vendor { dir: "static".into(), manifest: None, config: "sofi.toml".into(), cache: None }
    }

    fn found(path: &str, text: &str, mode: Option<u32>) -> (PathBuf, Result<File, file::Error>) {
        (path.into(), Ok(File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode }))
    }

    fn cache_key() -> Integrity {
        "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse().unwrap()
    }

    /// The answers of a run whose pinned `kit` is in the cache with these files.
    fn responses(package_json: &str, files: &[&str], read: &[(&str, &str)]) -> Responses {
        let listed = (CACHED.into(), files.iter().map(PathBuf::from).collect());
        let texts = read.iter().map(|(path, text)| found(path, text, Some(0o755)));
        Responses {
            read: sofi_toml_only(
                [
                    found("sofi.toml", CONFIG, None),
                    found("cache/kit@1.0.0/package.json", package_json, None),
                ]
                .into_iter()
                .chain(texts),
            ),
            cached: [(cache_key(), InCache::Dir(CACHED.into()))].into_iter().collect(),
            list: [(Dir::Folder(CACHED.into()), Ok(listed))].into_iter().collect(),
            ..Responses::default()
        }
    }

    const ASSET_CONFIG: &str = "[dependencies]\nkit = { version = \"^1\", assets = [\"dist/assets\"] }\n\n[pins]\nkit = { version = \"1.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";

    /// `answers` of a run whose config file lists `dist/assets` for `kit`.
    fn with_assets(answers: Responses) -> Responses {
        let config = found("sofi.toml", ASSET_CONFIG, None);
        Responses { read: answers.read.into_iter().chain([config]).collect(), ..answers }
    }

    #[rstest]
    #[case::fresh(Vec::new(), None)]
    #[case::already_vendored(vec![PathBuf::from("dist/kit.min.js")], None)]
    #[case::stale(vec![PathBuf::from("kit.js")], Some("unexpected existing vendor file static/kit@1.0.0/kit.js"))]
    fn bundle_vendoring_checks_the_destination_before_writing(
        #[case] existing: Vec<PathBuf>,
        #[case] error: Option<&str>,
    ) {
        let package = PathBuf::from("static/kit@1.0.0");
        let config = CONFIG.replace("[dependencies]", "[dependencies]\nkit = { version = \"^1\", loader = \"bundle\", bundle = \"dist/kit.min.js\" }");
        let relative = PathBuf::from("dist/kit.min.js");
        let present = existing.iter().find(|file| **file == relative);
        let path = package.join(&relative);
        let expected = error.is_none().then_some(usize::from(present.is_none()));
        let prior = present
            .map(|_| found("static/kit@1.0.0/dist/kit.min.js", "min", Some(0o755)))
            .unwrap_or_else(|| (path.clone(), Ok(File::Missing { path })));
        let answers = responses(
            "{}",
            &["dist/kit.min.js", "kit.js", "dist/kit.min.js.map"],
            &[("cache/kit@1.0.0/dist/kit.min.js", "min")],
        );
        let answers = Responses {
            read: answers
                .read
                .into_iter()
                .chain([found("sofi.toml", &config, None), prior])
                .collect(),
            list: answers
                .list
                .into_iter()
                .chain([
                    (
                        Dir::Bundle { root: CACHED.into(), files: vec![relative.clone()] },
                        Ok((CACHED.into(), vec![relative])),
                    ),
                    (Dir::VendorDestination(package.clone()), Ok((package, existing))),
                ])
                .collect(),
            ..answers
        };
        let result = || run(vendor(), &answers, Verbosity::Normal);
        assert_eq!(round_error(result()).map(|err| err.to_string()).as_deref(), error);
        assert_eq!(round_report(result()).map(|report| report.files.len()), expected);
    }

    #[test]
    fn mixed_bundle_vendoring_keeps_the_json_error_from_a_required_package() {
        let name = "kit".parse::<PackageName>().unwrap();
        let package = package_of(
            (
                Some(PackageId { name: name.clone(), version: Version::parse("1.0.0").unwrap() }),
                CACHED.into(),
            ),
            found("kit/package.json", "{", None).1.unwrap(),
        )
        .unwrap();
        let bundles = Bundles { roots: BTreeSet::from([name]), ..Bundles::default() };
        let error = required_packages(&[package], &bundles).unwrap_err();
        let source = core::error::Error::source(&error).unwrap();
        assert!(source.downcast_ref::<serde_json::Error>().unwrap().is_eof());
    }

    #[test]
    fn every_file_under_a_listed_asset_is_copied_whatever_it_is() {
        let answers = with_assets(responses(
            r#"{"main": "a.js"}"#,
            &["a.js", "dist/assets/icons/x.svg", "dist/assets/b.js", "other/y.svg"],
            &[
                ("cache/kit@1.0.0/a.js", "a"),
                ("static/kit@1.0.0/a.js", ""),
                ("cache/kit@1.0.0/dist/assets/icons/x.svg", "<svg/>"),
                ("static/kit@1.0.0/dist/assets/icons/x.svg", ""),
                ("cache/kit@1.0.0/dist/assets/b.js", "b"),
                ("static/kit@1.0.0/dist/assets/b.js", ""),
            ],
        ));

        let report = round_report(run(vendor(), &answers, Verbosity::Normal)).unwrap();

        let copied = report.files.keys().map(|path| path.display().to_string()).collect::<Vec<_>>();
        assert_eq!(
            (copied, report.lines),
            (
                vec![
                    "static/kit@1.0.0/a.js".to_owned(),
                    "static/kit@1.0.0/dist/assets/b.js".to_owned(),
                    "static/kit@1.0.0/dist/assets/icons/x.svg".to_owned(),
                ],
                vec!["kit@1.0.0: 3 files written to static".to_owned()]
            )
        );
    }

    #[test]
    fn an_asset_the_package_lacks_is_an_error_naming_the_entry_and_the_path() {
        let answers = with_assets(responses(r#"{"main": "a.js"}"#, &["a.js", "other/y.svg"], &[]));

        let error = round_error(run(vendor(), &answers, Verbosity::Normal)).unwrap();

        assert_eq!(
            error.to_string(),
            "kit lists the asset dist/assets and the package has no such file"
        );
    }

    #[test]
    fn served_files_that_differ_are_copied_with_their_mode() {
        let answers = responses(
            r#"{"main": "a.js"}"#,
            &["a.js", "b.js", "a.d.ts", "README.md"],
            &[
                ("cache/kit@1.0.0/a.js", "new"),
                ("static/kit@1.0.0/a.js", "old"),
                ("cache/kit@1.0.0/b.js", "same"),
                ("static/kit@1.0.0/b.js", "same"),
            ],
        );

        let report = round_report(run(vendor(), &answers, Verbosity::Normal)).unwrap();

        let copied = (PathBuf::from("static/kit@1.0.0/a.js"), (b"new".to_vec(), Some(0o755)));
        assert_eq!(report.files, BTreeMap::from([copied]));
        assert_eq!(report.lines, ["kit@1.0.0: 1 files written to static"]);
    }

    #[rstest]
    #[case::everyone_writes(0o777, 0o755)]
    #[case::group_writes(0o664, 0o644)]
    #[case::setuid(0o4750, 0o750)]
    fn a_copied_file_never_has_a_write_bit_of_group_or_others(
        #[case] cached: u32,
        #[case] copied: u32,
    ) {
        let answers = responses(r#"{"main": "a.js"}"#, &["a.js"], &[]);
        let files = [
            found("cache/kit@1.0.0/a.js", "new", Some(cached)),
            found("static/kit@1.0.0/a.js", "old", None),
        ];
        let answers =
            Responses { read: answers.read.into_iter().chain(files).collect(), ..answers };

        let report = round_report(run(vendor(), &answers, Verbosity::Normal)).unwrap();

        let expected = (PathBuf::from("static/kit@1.0.0/a.js"), (b"new".to_vec(), Some(copied)));
        assert_eq!(report.files, BTreeMap::from([expected]));
    }

    #[test]
    fn every_file_to_copy_and_its_target_is_asked_in_one_request() {
        let answers = responses(r#"{"main": "a.js"}"#, &["a.js", "b.js"], &[]);

        let round = pending_request(run(vendor(), &answers, Verbosity::Normal));

        let paths = [
            "cache/kit@1.0.0/a.js",
            "static/kit@1.0.0/a.js",
            "cache/kit@1.0.0/b.js",
            "static/kit@1.0.0/b.js",
        ];
        let asked = Request::Reads(paths.map(PathBuf::from).to_vec());
        assert_eq!(round.map(|(request, _)| request), Some(asked));
    }

    #[test]
    fn a_package_with_only_declarations_is_counted_and_not_copied() {
        let answers = responses(r#"{"types": "index.d.ts"}"#, &["index.d.ts"], &[]);

        let report = round_report(run(vendor(), &answers, Verbosity::Normal)).unwrap();

        assert_eq!(
            (report.files, report.lines),
            (BTreeMap::new(), vec!["skipped 1 type-only package".to_owned()])
        );
    }

    #[test]
    fn a_package_without_an_entry_point_is_copied_for_its_files_imported_by_path() {
        let answers = responses(
            r#"{"name": "kit", "version": "1.0.0"}"#,
            &["button/filled-button.js", "button/filled-button.d.ts"],
            &[
                ("cache/kit@1.0.0/button/filled-button.js", "export {}"),
                ("static/kit@1.0.0/button/filled-button.js", ""),
            ],
        );

        let report = round_report(run(vendor(), &answers, Verbosity::Normal)).unwrap();

        let copied = report.files.keys().map(|path| path.display().to_string()).collect::<Vec<_>>();
        assert_eq!(
            (copied, report.lines),
            (
                vec!["static/kit@1.0.0/button/filled-button.js".to_owned()],
                vec!["kit@1.0.0: 1 files written to static".to_owned()]
            )
        );
    }

    #[test]
    fn a_package_the_cache_lacks_says_to_fetch() {
        let answers = Responses {
            cached: [(cache_key(), InCache::Absent)].into_iter().collect(),
            ..responses("{}", &[], &[])
        };

        let error = round_error(run(vendor(), &answers, Verbosity::Normal)).unwrap();

        assert_eq!(error.to_string(), "kit@1.0.0 is not in the cache");
        let help = miette::Diagnostic::help(&error).map(|help| help.to_string());
        assert_eq!(help, Some("run sofi fetch".to_owned()));
    }

    #[rstest]
    #[case::version_not_one(
        r#"{"name": "ui", "version": "one"}"#,
        "one in ui/package.json is not a version"
    )]
    #[case::name_not_one(
        r#"{"name": "a/b/c", "version": "1.0.0"}"#,
        "cannot vendor the library at ui"
    )]
    fn a_library_that_is_not_one_is_not_vendored(#[case] text: &str, #[case] expected: &str) {
        let json = found("ui/package.json", text, None).1.unwrap();

        let error =
            library_label(parse_package_json(&json).ok().as_ref(), Path::new("ui")).unwrap_err();

        assert_eq!(error.to_string(), expected);
    }

    #[test]
    fn a_library_without_name_and_version_has_no_label() {
        let json = found("ui/package.json", "{}", None).1.unwrap();

        assert_eq!(
            library_label(parse_package_json(&json).ok().as_ref(), Path::new("ui")).unwrap(),
            None
        );
    }
}
