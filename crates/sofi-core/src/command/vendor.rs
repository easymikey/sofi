//! `sofi vendor`: the files a browser loads, from the cache and the library
//! folders, into a directory a web server serves.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{
    command::{
        Command,
        fetch::{self, Fetch},
    },
    config::{AssetPath, Assets},
    exchange::{CacheKeys, InCache},
    file::{self, Dir, Dirs, File, Paths},
    integrity::Integrity,
    package_json::{served, type_only},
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
}

impl Command for Vendor {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        let Self { dir, manifest, config, .. } = self;
        match manifest {
            Some(path) => of_library(project, dir, path),
            None => of_config(project, dir, config),
        }
    }
}

/// The folder's dependencies are searched, as `sofi add` searches a path library's.
fn of_library(project: Project<'_>, out: PathBuf, manifest: PathBuf) -> Plan<'_, Report> {
    let pinned = fetch::manifested(project, &manifest).map(fetch::searched);
    vendored(pinned, out, Some(manifest))
}

/// The config file has its pins already.
fn of_config(project: Project<'_>, out: PathBuf, config: PathBuf) -> Plan<'_, Report> {
    let flags = Fetch { manifest: None, config, cache: None };
    vendored(fetch::pinned(project, flags), out, None)
}

/// The files of `pinned` vendored into `dir`, at whichever stage the plan has settled.
fn vendored<S: Stage<Settled = S> + Settled>(
    pinned: Plan<'_, fetch::Pinned, S>,
    out: PathBuf,
    manifest: Option<PathBuf>,
) -> Plan<'_, Report> {
    pinned
        .map(|pinned| Sources { pinned, out, manifest }) // pure: what is to be vendored
        .cached() //                     effect: where the cache keeps each package
        .try_map(Sources::located) //    pure:   the folder of each package and library
        .list() //                       effect: the files of each folder
        .map(Located::listed) //         pure:   Listed<Located> -> Listing
        .read() //                       effect: the package.json of each folder
        .try_map(Listing::copies) //     pure:   Read<Listing> -> Copies
        .read() //                       effect: each file and what is at its target
        .try_map(Copies::vendored) //    pure:   Read<Copies> -> the Report
        .report()
}

/// The packages and libraries to vendor, and where to.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Sources {
    pinned: fetch::Pinned,
    out: PathBuf,
    manifest: Option<PathBuf>,
}

impl CacheKeys for Sources {
    fn cache_keys(&self) -> Vec<Integrity> {
        self.releases().into_iter().map(|(_, integrity)| integrity).collect()
    }
}

/// The folder of a package that is in the cache, or of a library.
fn in_cache((id, found): (PackageId, InCache)) -> Result<(Dir, PathBuf), Error> {
    match found {
        InCache::Dir(path) => Ok((Dir::Cached(id), path)),
        InCache::Absent => Err(file::Error::Uncached(id).into()),
        InCache::NoCache => Err(Error::NoCache),
    }
}

/// Each source folder, with what it is: a cached package or a library.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Located {
    sources: Vec<(Dir, PathBuf)>,
    assets: Assets,
    out: PathBuf,
    manifest: Option<PathBuf>,
}

impl Sources {
    /// The packages to vendor, each with the digest that names its directory.
    fn releases(&self) -> Vec<(PackageId, Integrity)> {
        self.pinned
            .pins()
            .iter()
            .map(|pin| (PackageId::from(pin), pin.1.integrity.clone()))
            .collect()
    }

    /// The libraries, then the packages the cache holds with their digest.
    fn located(cached: Cached<Self>) -> Result<Located, Error> {
        let (sources, found) = cached.into_parts();
        let ids = sources.releases().into_iter().map(|(id, _)| id);
        let Self { pinned, out, manifest } = sources;
        let libraries =
            pinned.libraries().iter().map(|root| Ok((Dir::Folder(root.clone()), root.clone())));
        let packages = ids.zip(found).map(in_cache);
        Ok(Located {
            sources: libraries.chain(packages).collect::<Result<_, Error>>()?,
            assets: pinned.assets().clone(),
            out,
            manifest,
        })
    }
}

impl Dirs for Located {
    fn dirs(&self) -> Vec<Dir> {
        self.sources.iter().map(|(_, path)| Dir::Folder(path.clone())).collect()
    }
}

/// A source folder and the files under it.
#[derive(Debug)]
struct Source {
    dir: Dir,
    root: PathBuf,
    files: Vec<PathBuf>,
}

/// The source folders with their files.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Listing {
    sources: Vec<Source>,
    assets: Assets,
    out: PathBuf,
    manifest: Option<PathBuf>,
}

impl Located {
    fn listed(listed: Listed<Self>) -> Listing {
        let (Self { sources, assets, out, manifest }, dirs) = listed.into_parts();
        let sources = sources
            .into_iter()
            .zip(dirs)
            .map(|((dir, _), (_, root, files))| Source { dir, root, files })
            .collect();
        Listing { sources, assets, out, manifest }
    }
}

/// The package.json of each folder is read: it says what a library is called,
/// and what a package serves.
impl Paths for Listing {
    fn paths(&self) -> Vec<PathBuf> {
        self.sources.iter().map(|source| source.root.join("package.json")).collect()
    }
}

/// The JSON of a package.json that is there and is JSON.
fn parsed(file: &File) -> Option<serde_json::Value> {
    match file {
        File::Found { bytes, .. } => serde_json::from_slice(bytes).ok(),
        File::Missing { .. } => None,
    }
}

/// The `name@version` a library is vendored under, from its package.json;
/// none when it has no name and version. Both become a path, so a name or a
/// version that is not one is an error.
fn library(package_json: &File, root: &Path) -> Result<Option<String>, Error> {
    let json = parsed(package_json);
    let field = |key| json.as_ref().and_then(|json| json.get(key)?.as_str());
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
struct Group {
    what: String,
    pairs: Vec<(PathBuf, PathBuf)>,
}

impl Group {
    /// Each pair of the group, as one of group number `number`.
    fn paired(self, number: usize) -> impl Iterator<Item = Pair> {
        self.pairs.into_iter().map(move |(from, to)| Pair { group: number, from, to })
    }
}

impl Source {
    /// Each served file of the folder and each file under a listed asset, with
    /// its place under `out/label`.
    fn pairs(&self, label: &str, out: &Path, listed: &[AssetPath]) -> Vec<(PathBuf, PathBuf)> {
        let to = out.join(label);
        let under = |file: &Path| listed.iter().any(|asset| file.starts_with(asset.as_path()));
        let files = self.files.iter().filter(|file| served(file) || under(file));
        files.map(|file| (self.root.join(file), to.join(file))).collect()
    }

    /// Whether the folder has a file at `asset` or under it.
    fn holds(&self, asset: &AssetPath) -> bool {
        self.files.iter().any(|file| file.starts_with(asset.as_path()))
    }

    /// What `assets` lists for the package `name`; an error when the folder
    /// has no file at one of the paths.
    fn listed<'a>(&self, name: &PackageName, assets: &'a Assets) -> Result<&'a [AssetPath], Error> {
        let listed = assets.get(name).map(Vec::as_slice).unwrap_or_default();
        let missing =
            |asset: &AssetPath| Error::NoAsset { name: name.clone(), path: asset.as_path().into() };
        match listed.iter().find(|asset| !self.holds(asset)) {
            Some(asset) => Err(missing(asset)),
            None => Ok(listed),
        }
    }

    /// What to copy of the source.
    fn planned(
        &self,
        package_json: &File,
        assets: &Assets,
        out: &Path,
    ) -> Result<Option<Group>, Error> {
        match &self.dir {
            Dir::Cached(id) => self.packaged(&id.name, assets, out),
            Dir::Folder(_) => self.libraried(package_json, assets, out).map(Some),
        }
    }

    /// The files of a cached package; none of one with nothing a browser
    /// loads and no asset.
    fn packaged(
        &self,
        name: &PackageName,
        assets: &Assets,
        out: &Path,
    ) -> Result<Option<Group>, Error> {
        let listed = self.listed(name, assets)?;
        let what = self.dir.to_string();
        let loads = !type_only(self.files.iter().map(PathBuf::as_path));
        Ok((loads || !listed.is_empty())
            .then(|| Group { pairs: self.pairs(&what, out, listed), what }))
    }

    /// The files of a library; none when it has no name and version.
    fn libraried(&self, package_json: &File, assets: &Assets, out: &Path) -> Result<Group, Error> {
        let root = &self.root;
        let label = library(package_json, root)?;
        let name = parsed(package_json)
            .and_then(|json| json.get("name")?.as_str()?.parse::<PackageName>().ok());
        let listed = name.map(|name| self.listed(&name, assets)).transpose()?.unwrap_or_default();
        let pairs = label.as_ref().map(|label| self.pairs(label, out, listed)).unwrap_or_default();
        // The summary is keyed as the directory the files go to is.
        Ok(Group { what: label.unwrap_or_else(|| root.display().to_string()), pairs })
    }
}

/// A file to copy, and the group that says how many of its kind were written.
#[derive(Debug)]
struct Pair {
    group: usize,
    from: PathBuf,
    to: PathBuf,
}

/// Each file to copy, from where it is to its target, and what is said of
/// each group of them, and the count of packages left out.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Copies {
    whats: Vec<String>,
    pairs: Vec<Pair>,
    skipped: usize,
    out: PathBuf,
}

impl Listing {
    /// The files to copy. A manifest given as a flag names one group of
    /// everything; the config file names one group for each library and pin.
    fn copies(read: Read<Self>) -> Result<Copies, Error> {
        let (Self { sources, assets, out, manifest }, jsons) = read.into_parts();
        let planned = sources
            .iter()
            .zip(&jsons)
            .map(|(source, json)| source.planned(json, &assets, &out))
            .collect::<Result<Vec<_>, _>>()?;
        let skipped = planned.iter().filter(|group| group.is_none()).count();
        let groups: Vec<Group> = planned.into_iter().flatten().collect();
        let whats = match &manifest {
            Some(manifest) => vec![manifest.display().to_string()],
            None => groups.iter().map(|group| group.what.clone()).collect(),
        };
        // With a manifest every pair is of group 0, the one line.
        let each = usize::from(manifest.is_none());
        let pairs = groups
            .into_iter()
            .enumerate()
            .flat_map(|(at, group)| group.paired(at * each))
            .collect();
        Ok(Copies { whats, pairs, skipped, out })
    }
}

/// Each file, then its target: read in pairs.
impl Paths for Copies {
    fn paths(&self) -> Vec<PathBuf> {
        self.pairs.iter().flat_map(|pair| [pair.from.clone(), pair.to.clone()]).collect()
    }
}

/// A file to write, as the report has it: its bytes and its mode.
type Copy = (PathBuf, (Vec<u8>, Option<u32>));

/// The file to write for `pair` when its target differs from it; the second
/// argument is the file and its target as read.
fn differs(pair: &Pair, [from, target]: &[File; 2]) -> Option<Result<(usize, Copy), Error>> {
    match (from, target) {
        (File::Missing { path }, _) => {
            Some(Err(file::Error::Missing { path: path.clone() }.into()))
        }
        (File::Found { bytes, .. }, File::Found { bytes: there, .. }) if there == bytes => None,
        (File::Found { bytes, mode, .. }, _) => {
            // Never the write bits of group and others, nor setuid, setgid or sticky.
            let mode = mode.map(|mode| mode & 0o755);
            Some(Ok((pair.group, (pair.to.clone(), (bytes.clone(), mode)))))
        }
    }
}

/// The line that says how many of `copies` are of group `index`, called `what`.
fn told(index: usize, what: &str, copies: &[(usize, Copy)], out: &Path) -> String {
    let count = copies.iter().filter(|(group, _)| *group == index).count();
    format!("{what}: {count} files written to {}", out.display())
}

impl Copies {
    /// Each file whose target differs, with its bytes and its mode, and a line
    /// for each group: how many files it wrote.
    fn vendored(read: Read<Self>) -> Result<Report, Error> {
        let (Self { whats, pairs, skipped, out }, found) = read.into_parts();
        let copies = pairs
            .iter()
            .zip(found.as_chunks::<2>().0)
            .filter_map(|(pair, files)| differs(pair, files))
            .collect::<Result<Vec<_>, _>>()?;
        let written =
            whats.iter().enumerate().map(|(index, what)| told(index, what, &copies, &out));
        let plural = "s".repeat(usize::from(skipped != 1));
        let left = (skipped > 0).then(|| format!("skipped {skipped} type-only package{plural}"));
        let lines = written.chain(left).collect();
        let files = copies.into_iter().map(|(_, copy)| copy).collect::<BTreeMap<_, _>>();
        Ok(Report { files, generated_under: vec![out], lines, ..Report::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::{failed, reported, requested, run, sofi_toml_only},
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

        let report = reported(run(vendor(), &answers, Verbosity::Normal)).unwrap();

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

        let error = failed(run(vendor(), &answers, Verbosity::Normal)).unwrap();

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

        let report = reported(run(vendor(), &answers, Verbosity::Normal)).unwrap();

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

        let report = reported(run(vendor(), &answers, Verbosity::Normal)).unwrap();

        let expected = (PathBuf::from("static/kit@1.0.0/a.js"), (b"new".to_vec(), Some(copied)));
        assert_eq!(report.files, BTreeMap::from([expected]));
    }

    #[test]
    fn every_file_to_copy_and_its_target_is_asked_in_one_request() {
        let answers = responses(r#"{"main": "a.js"}"#, &["a.js", "b.js"], &[]);

        let round = requested(run(vendor(), &answers, Verbosity::Normal));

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

        let report = reported(run(vendor(), &answers, Verbosity::Normal)).unwrap();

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

        let report = reported(run(vendor(), &answers, Verbosity::Normal)).unwrap();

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

        let error = failed(run(vendor(), &answers, Verbosity::Normal)).unwrap();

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

        let error = library(&json, Path::new("ui")).unwrap_err();

        assert_eq!(error.to_string(), expected);
    }

    #[test]
    fn a_library_without_name_and_version_has_no_label() {
        let json = found("ui/package.json", "{}", None).1.unwrap();

        assert_eq!(library(&json, Path::new("ui")).unwrap(), None);
    }
}
