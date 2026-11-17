//! The `[dependencies]` of the config file as [`Library`]s: a registry
//! dependency's library is read from the cache, a path dependency's from its
//! folder. Every step is pure; what the world knows (the config file, the
//! package.json of each library, what the cache holds) comes back as answers.

use alloc::collections::BTreeMap;
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use super::Generate;
use crate::{
    config::{Backend, Layout, RenameRule, Source, read_file, together},
    error,
    exchange::{CacheKeys, InCache},
    file::{self, Cause, File, Paths},
    package::{Integrity, PackageId, Pins, Range, Version},
    plan::{
        Plan, Project,
        answer::{Cached, Read},
        stage,
    },
};

/// One library to generate from, as the config file and the libraries'
/// package.json files give it: what the generator is built from.
///
/// The library's `customElements` field is kept as written: whether it stays
/// inside the library is for the generator (`sofi::package_file`) to say.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Library {
    /// The key of the entry: the package name.
    pub name: String,
    /// The library folder: the path of a path dependency, or the cached package.
    pub dir: PathBuf,
    /// The `customElements` field of the library's package.json.
    pub custom_elements: String,
    /// A `.rs` file, or a directory, relative to the working directory.
    pub output: PathBuf,
    /// Directory of the `.d.ts` files, relative to the working directory.
    pub types: Option<PathBuf>,
    /// What the generated code plugs into.
    pub backend: Backend,
    /// How the module is laid out.
    pub layout: Layout,
    /// Globs of the tags to keep.
    pub only: Vec<String>,
    /// Globs of the tags to drop.
    pub except: Vec<String>,
    /// Rules that rename tags.
    pub rename: Vec<RenameRule>,
    /// Every pin of the config file.
    pub pins: Pins,
}

/// Why an entry of the config file gives no job.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Problem {
    /// A registry dependency, or a dependency of a path library, has no entry
    /// in `[pins]`.
    #[error("{name} has no pin in [pins]")]
    #[diagnostic(help("run sofi update"))]
    NotPinned {
        /// The package.
        name: String,
    },
    /// The pinned version is not in the dependency's range.
    #[error("the pin {version} does not satisfy {range}")]
    #[diagnostic(help("run sofi update"))]
    PinOutsideRange {
        /// The pinned version.
        version: Version,
        /// The range of the dependency.
        range: Range,
    },
    /// A registry dependency needs the cache, which has no place to be.
    #[error("there is no cache directory")]
    #[diagnostic(help("set XDG_CACHE_HOME or HOME"))]
    NoCache,
    /// The pinned package is not in the cache.
    #[error("{0} is not in the cache")]
    #[diagnostic(help("run sofi fetch"))]
    NotCached(PackageId),
    /// The library's package.json cannot be read.
    #[error(transparent)]
    #[diagnostic(transparent)]
    File(#[from] file::Error),
    /// The dependency key is not the package.json `name`.
    #[error("{} names {found}, not {name}", path.display())]
    NameMismatch {
        /// The dependency key.
        name: String,
        /// The package.json.
        path: PathBuf,
        /// Its `name`, empty when it has none.
        found: String,
    },
    /// The package.json has no `customElements` field.
    #[error("{} has no customElements field inside the package", path.display())]
    NoCustomElements {
        /// The package.json.
        path: PathBuf,
    },
    /// Printing the features table needs the `features` layout.
    #[error("print-features needs the features layout, not {layout}")]
    PrintFeatures {
        /// The layout.
        layout: &'static str,
    },
    /// A module layout needs a directory, not a `.rs` file.
    #[error("the layout {layout} writes a directory, not the file {}", output.display())]
    LayoutForFile {
        /// The layout.
        layout: &'static str,
        /// The output.
        output: PathBuf,
    },
    /// The output has no last component to name the module directory.
    #[error("{} has no directory name", output.display())]
    NoDirName {
        /// The output.
        output: PathBuf,
    },
}

/// A [`Problem`] of one `[dependencies]` entry of the config file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
#[error("cannot use the entry {name} of {}", path.display())]
pub struct Entry {
    /// The config file.
    pub path: PathBuf,
    /// The dependency key.
    pub name: String,
    /// What is wrong with it.
    #[source]
    #[diagnostic_source]
    pub problem: Problem,
}

/// Why the entries of the config file give no jobs. The shell draws the
/// problems one after the other, each as a report of its own.
#[derive(Debug, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The config file cannot be read as one.
    #[error("cannot use the config file")]
    Config {
        /// Everything wrong with the text.
        #[related]
        problems: Vec<crate::config::Problem>,
    },
    /// Every entry that cannot be used.
    #[error("some entries of the config file cannot be used")]
    Entries {
        /// One per problem.
        #[related]
        problems: Vec<Entry>,
    },
}

impl Error {
    /// Each problem as a report of its own.
    pub(crate) fn separately(self) -> Vec<Box<dyn miette::Diagnostic + Send + Sync>> {
        match self {
            Self::Config { problems } => problems.into_iter().map(Into::into).collect(),
            Self::Entries { problems } => problems.into_iter().map(Into::into).collect(),
        }
    }
}

impl Paths for Generate {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.config.clone()]
    }
}

impl Generate {
    /// Whether the run is every entry of the config file, with no flag that
    /// describes a job of its own: the plan of this module runs it; the rest
    /// is the binary's.
    ///
    /// # Examples
    ///
    /// ```
    /// # use clap::Parser;
    /// # use sofi_core::{Cli, Subcommand};
    /// # fn main() -> Result<(), clap::Error> {
    /// let alone = Cli::try_parse_from(["sofi", "gen", "--check"])?;
    /// let flagged = Cli::try_parse_from(["sofi", "gen", "--backend", "maud"])?;
    /// assert!(matches!(alone.command, Subcommand::Generate(ref args) if args.runs_in_core()));
    /// assert!(matches!(flagged.command, Subcommand::Generate(ref args) if !args.runs_in_core()));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn runs_in_core(&self) -> bool {
        self.manifests.is_empty()
            && self.output.is_none()
            && self.types.is_none()
            && self.only.is_empty()
            && self.except.is_empty()
            && self.rename.is_empty()
            && self.layout.is_none()
            && self.backend.is_none()
    }

    /// The plan of the jobs of the config file: its `[dependencies]` with the
    /// libraries' package.json files read, and each pin checked against the
    /// cache.
    pub fn libraries(self, project: Project<'_>) -> Plan<'_, Vec<Library>, stage::Loaded> {
        project
            .ready(self) //                      pure:   the flags
            .read() //                           effect: sofi.toml
            .try_map(Pending::parsed) //         pure:   the entries; each pin and range is checked
            .cached() //                         effect: the pins of the registry dependencies
            .map(Pending::located) //            pure:   the library folder of every entry
            .read() //                           effect: the package.json of every library
            .map(Pending::described) //          pure:   names and manifests; a path library's dependencies
            .cached() //                         effect: the dependencies of the path libraries
            .try_map(Pending::finished) //       pure:   the jobs, or every problem
    }
}

/// What every entry shares.
#[derive(Debug)]
struct Shared {
    config: PathBuf,
    dir: PathBuf,
    pins: Pins,
}

/// The entries of the config file, each at the same step `P`.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Pending<P> {
    shared: Shared,
    slots: Vec<Slot<P>>,
}

/// An entry at step `P`, or the problem that stopped it.
#[derive(Debug)]
struct Slot<P> {
    name: String,
    library: crate::config::Library,
    /// A problem of the entry that does not stop its other checks.
    misfit: Option<Problem>,
    state: Result<P, Problem>,
}

impl<P> Slot<P> {
    /// The entry after `step`, unless it was stopped before.
    fn then<Q>(self, step: impl FnOnce(&str, P) -> Result<Q, Problem>) -> Slot<Q> {
        let Self { name, library, misfit, state } = self;
        let state = state.and_then(|reached| step(&name, reached));
        Slot { name, library, misfit, state }
    }
}

/// A release of a package and the digest its cache directory is named by.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Release {
    id: PackageId,
    integrity: Integrity,
}

/// Where the library of an entry is to be found.
#[derive(Debug)]
enum Seed {
    /// A registry dependency: the cache holds it with its pin's digest.
    Registry(Release),
    /// A path dependency: its folder.
    Folder(PathBuf),
}

/// Where the library of an entry came from.
#[derive(Debug)]
enum Origin {
    /// A path dependency, whose own dependencies must be pinned.
    Path,
    /// This release of the cache.
    Cache(Release),
}

/// A library folder, whose package.json is next.
#[derive(Debug)]
struct Folder {
    dir: PathBuf,
    origin: Origin,
}

/// A library folder and its manifest field.
#[derive(Debug)]
struct Located {
    library: PathBuf,
    custom_elements: String,
}

/// A library whose package.json is read, and the dependencies that must be
/// pinned and, where the cache is known, fetched.
#[derive(Debug)]
struct Depends {
    located: Located,
    dependencies: Vec<Result<Release, Problem>>,
}

/// What is wrong with writing `layout` to `output`: a module layout needs a
/// directory with a name, and a `.rs` output is one file.
fn misplaced(output: &Path, layout: Layout) -> Option<Problem> {
    let is_file = output.extension().is_some_and(|ext| ext == "rs");
    let named = output.file_name().is_some();
    let (layout_name, output) = (layout.name(), output.to_path_buf());
    match (is_file, layout, named) {
        (true, Layout::Modules | Layout::Features, _) => {
            Some(Problem::LayoutForFile { layout: layout_name, output })
        }
        (false, Layout::Modules | Layout::Features, false) => Some(Problem::NoDirName { output }),
        (true, Layout::File, _) | (false, _, true) | (false, Layout::File, false) => None,
    }
}

/// The release the pin of `name` names.
fn pinned(name: &str, pins: &Pins) -> Result<Release, Problem> {
    pins.get_key_value(name)
        .map(|(name, pin)| Release {
            id: PackageId::from((name, pin)),
            integrity: pin.integrity.clone(),
        })
        .ok_or_else(|| Problem::NotPinned { name: name.to_owned() })
}

/// The pinned release of the registry dependency `name`, which must satisfy
/// `range`.
fn within(name: &str, range: &Range, pins: &Pins) -> Result<Release, Problem> {
    let key = pinned(name, pins)?;
    range
        .allows(&key.id.version)
        .then_some(key.clone())
        .ok_or(Problem::PinOutsideRange { version: key.id.version, range: range.clone() })
}

/// `key` is not in the cache.
fn uncached(key: &Release) -> Problem {
    Problem::NotCached(key.id.clone())
}

impl Seed {
    /// Where the entry's library is, once the cache has answered.
    fn located(self, held: &BTreeMap<Integrity, InCache>) -> Result<Folder, Problem> {
        match self {
            Self::Folder(dir) => Ok(Folder { dir, origin: Origin::Path }),
            Self::Registry(key) => in_cache(held.get(&key.integrity), key),
        }
    }
}

/// The cached folder of `key`, as the cache `found` says.
fn in_cache(found: Option<&InCache>, key: Release) -> Result<Folder, Problem> {
    match found {
        Some(InCache::Dir(dir)) => Ok(Folder { dir: dir.clone(), origin: Origin::Cache(key) }),
        Some(InCache::NoCache) => Err(Problem::NoCache),
        Some(InCache::Absent) | None => Err(uncached(&key)),
    }
}

impl Folder {
    /// The library's package.json read: its name is the entry's, it has a
    /// manifest, and a path library says what it depends on.
    fn described(
        self,
        name: &str,
        files: &BTreeMap<PathBuf, File>,
        pins: &Pins,
    ) -> Result<Depends, Problem> {
        let path = self.dir.join("package.json");
        let file =
            files.get(&path).cloned().unwrap_or_else(|| File::Missing { path: path.clone() });
        let json = package_json(&path, &self.origin, file)?;
        let field =
            |key: &str| json.get(key).and_then(serde_json::Value::as_str).map(str::to_owned);
        let found = field("name");
        let mismatch = || Problem::NameMismatch {
            name: name.to_owned(),
            path: path.clone(),
            found: found.clone().unwrap_or_default(),
        };
        (found.as_deref() == Some(name)).then_some(()).ok_or_else(mismatch)?;
        let custom_elements = field("customElements")
            .ok_or_else(|| Problem::NoCustomElements { path: path.clone() })?;
        let dependencies = match self.origin {
            Origin::Cache(_) => Vec::new(),
            Origin::Path => dependencies(&json, pins),
        };
        Ok(Depends { located: Located { library: self.dir, custom_elements }, dependencies })
    }
}

/// The package.json of a library, as the JSON it is, or `null` for text that
/// is not JSON (its name is then none, which the caller reports).
fn package_json(path: &Path, origin: &Origin, file: File) -> Result<serde_json::Value, Problem> {
    let unreadable =
        |kind| Problem::File(file::Error::Read { path: path.to_owned(), cause: Cause(kind) });
    match (file, origin) {
        (File::Found { bytes, .. }, _) => String::from_utf8(bytes)
            .map(|text| serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
            .map_err(|_| unreadable(ErrorKind::InvalidData)),
        (File::Missing { .. }, Origin::Cache(key)) => Err(uncached(key)),
        (File::Missing { .. }, Origin::Path) => Err(unreadable(ErrorKind::NotFound)),
    }
}

/// The packages the library needs at run time, `dependencies` and
/// `peerDependencies`, each as its pinned release.
fn dependencies(json: &serde_json::Value, pins: &Pins) -> Vec<Result<Release, Problem>> {
    ["dependencies", "peerDependencies"]
        .iter()
        .filter_map(|field| json.get(field)?.as_object())
        .flatten()
        .filter(|(_, range)| range.is_string())
        .map(|(name, _)| pinned(name, pins))
        .collect()
}

impl Depends {
    /// The dependencies fetched, when the cache is known; the first one that
    /// is not is the problem.
    fn checked(self, held: &BTreeMap<Integrity, InCache>) -> Result<Located, Problem> {
        self.dependencies
            .into_iter()
            .try_for_each(|dependency| dependency.and_then(|key| fetched(&key, held)))?;
        Ok(self.located)
    }

    /// The pinned dependencies that are to be looked up in the cache.
    fn needed(&self) -> impl Iterator<Item = &Release> {
        self.dependencies.iter().filter_map(|key| key.as_ref().ok())
    }
}

/// `release` is in the cache, as far as `held` knows: no cache at all is no
/// reason to refuse a path library.
fn fetched(key: &Release, held: &BTreeMap<Integrity, InCache>) -> Result<(), Problem> {
    match held.get(&key.integrity) {
        Some(InCache::Absent) => Err(uncached(key)),
        Some(InCache::Dir(_) | InCache::NoCache) | None => Ok(()),
    }
}

impl Pending<Seed> {
    /// The config file read: each entry's library, and the pin of a
    /// registry dependency within its range.
    fn parsed(read: Read<Generate>) -> Result<Self, error::Error> {
        let (Generate { config, print_features, .. }, files) = read.into_parts();
        let missing = || file::Error::Missing { path: config.clone() };
        let (path, text) = files.into_iter().next().ok_or_else(missing)?.found()?;
        let (dir, file) = read_file(&path, &text)
            .map_err(|problems| error::Error::from(Error::Config { problems }))?;
        let shared = Shared { config: path, dir, pins: file.pins };
        let slots = file
            .dependencies
            .into_iter()
            .filter_map(|(name, dependency)| Some((name, dependency.into_library()?)))
            .map(|(name, library)| Slot::of(name.to_string(), library, &shared, print_features))
            .collect();
        Ok(Self { shared, slots })
    }

    /// The library folders of the entries, once the cache has answered.
    fn located(cached: Cached<Self>) -> Pending<Folder> {
        let (pending, found) = cached.into_parts();
        let held: BTreeMap<Integrity, InCache> =
            pending.cache_keys().into_iter().zip(found).collect();
        let slots = pending
            .slots
            .into_iter()
            .map(|slot| slot.then(|_, seed| seed.located(&held)))
            .collect();
        Pending { shared: pending.shared, slots }
    }
}

impl Slot<Seed> {
    /// The entry `name`: a path dependency's folder, or a registry
    /// dependency's pin; `print_features` asks for the `features` layout.
    fn of(
        name: String,
        library: crate::config::Library,
        shared: &Shared,
        print_features: bool,
    ) -> Self {
        let misfit = (print_features && library.layout != Layout::Features)
            .then(|| Problem::PrintFeatures { layout: library.layout.name() });
        let state = match &library.source {
            Source::Path(path) => Ok(Seed::Folder(shared.dir.join(path))),
            Source::Registry(range) => within(&name, range, &shared.pins).map(Seed::Registry),
        };
        Self { name, library, misfit, state }
    }
}

impl CacheKeys for Pending<Seed> {
    fn cache_keys(&self) -> Vec<Integrity> {
        self.slots
            .iter()
            .filter_map(|slot| match slot.state.as_ref() {
                Ok(Seed::Registry(release)) => Some(release.integrity.clone()),
                Ok(Seed::Folder(_)) | Err(_) => None,
            })
            .collect()
    }
}

impl Paths for Pending<Folder> {
    fn paths(&self) -> Vec<PathBuf> {
        self.slots
            .iter()
            .filter_map(|slot| slot.state.as_ref().ok())
            .map(|folder| folder.dir.join("package.json"))
            .collect()
    }
}

impl Pending<Folder> {
    /// The package.json files read: what each library says it is.
    fn described(read: Read<Self>) -> Pending<Depends> {
        let (pending, files) = read.into_parts();
        let found: BTreeMap<PathBuf, File> = pending.paths().into_iter().zip(files).collect();
        let pins = &pending.shared.pins;
        let slots = pending
            .slots
            .into_iter()
            .map(|slot| slot.then(|name, folder| folder.described(name, &found, pins)))
            .collect();
        Pending { shared: pending.shared, slots }
    }
}

impl CacheKeys for Pending<Depends> {
    fn cache_keys(&self) -> Vec<Integrity> {
        self.slots
            .iter()
            .filter_map(|slot| slot.state.as_ref().ok())
            .flat_map(Depends::needed)
            .map(|release| release.integrity.clone())
            .collect()
    }
}

impl Pending<Depends> {
    /// The jobs, or every problem of every entry.
    fn finished(cached: Cached<Self>) -> Result<Vec<Library>, Error> {
        let (pending, found) = cached.into_parts();
        let held: BTreeMap<Integrity, InCache> =
            pending.cache_keys().into_iter().zip(found).collect();
        let Pending { shared, slots } = pending;
        together(slots.into_iter().map(|slot| slot.job(&shared, &held)))
            .map_err(|problems| Error::Entries { problems })
    }
}

impl Slot<Depends> {
    /// The job of the entry, or its problems: the misfit first.
    fn job(
        self,
        shared: &Shared,
        held: &BTreeMap<Integrity, InCache>,
    ) -> Result<Library, Vec<Entry>> {
        let Self { name, library, misfit, state } = self;
        let output = shared.dir.join(&library.output);
        let placed = |located| match misplaced(&output, library.layout) {
            Some(misplaced) => Err(misplaced),
            None => Ok(located),
        };
        let located = state.and_then(|depends| depends.checked(held)).and_then(placed);
        match (misfit, located) {
            (None, Ok(located)) => Ok(Library {
                name,
                dir: located.library,
                custom_elements: located.custom_elements,
                output,
                types: library.types.map(|types| shared.dir.join(types)),
                backend: library.backend,
                layout: library.layout,
                only: library.only,
                except: library.except,
                rename: library.rename,
                pins: shared.pins.clone(),
            }),
            (misfit, located) => Err(misfit
                .into_iter()
                .chain(located.err())
                .map(|problem| Entry { path: shared.config.clone(), name: name.clone(), problem })
                .collect()),
        }
    }
}

#[cfg(test)]
mod peek;

#[cfg(test)]
mod tests {
    use super::{peek::Peek, *};
    use crate::{
        app::{failed, reported, requested, run},
        event::Verbosity,
        exchange::{Answer, Asked, Editor, Effect, Kind, Request, Responses},
        package::{PackageName, Pin},
        report::{ExitStatus, Format, Report},
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const LIT_DIR: &str = "/cache/lit/3.3.1";

    /// The flags of `sofi gen` for the config file `app/sofi.toml`.
    fn flags(print_features: bool) -> Generate {
        Generate {
            manifests: Vec::new(),
            output: None,
            backend: None,
            layout: None,
            print_features,
            types: None,
            only: Vec::new(),
            except: Vec::new(),
            rename: Vec::new(),
            config: "app/sofi.toml".into(),
            check: false,
            format: Format::Text,
            vscode_data: None,
            css_data: None,
            cache: None,
            quiet: false,
        }
    }

    /// What an entry that cannot be used says: the lines of its cause chain,
    /// and the help of the last cause.
    type Said = (Vec<String>, Option<String>);

    /// The job of the entry `name` whose library is `library`, with the pin of lit.
    fn job(
        name: &str,
        library: &str,
        manifest: &str,
        output: &str,
    ) -> Result<Library, Box<dyn core::error::Error>> {
        let pin = Pin {
            version: Version::parse("3.3.1")?,
            integrity: "sha512-bGl0".parse::<Integrity>()?,
        };
        Ok(Library {
            name: name.into(),
            dir: library.into(),
            custom_elements: manifest.into(),
            output: output.into(),
            types: None,
            backend: Backend::Html,
            layout: Layout::File,
            only: Vec::new(),
            except: Vec::new(),
            rename: Vec::new(),
            pins: Pins::from_iter([("lit".parse::<PackageName>()?, pin)]),
        })
    }

    fn lit() -> Result<Integrity, Box<dyn core::error::Error>> {
        Ok("sha512-bGl0".parse::<Integrity>()?)
    }

    fn found(path: &str, text: &str) -> (PathBuf, Result<File, file::Error>) {
        let file = File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode: None };
        (path.into(), Ok(file))
    }

    /// The answers of a project whose config file is `config` and which holds
    /// the other `files`.
    fn responses(config: &str, files: &[(&str, &str)]) -> Responses {
        let read = [("app/sofi.toml", config)]
            .iter()
            .chain(files)
            .map(|(path, text)| found(path, text))
            .collect();
        Responses { read, ..Responses::default() }
    }

    fn cache_holds(
        responses: Responses,
        held: InCache,
    ) -> Result<Responses, Box<dyn core::error::Error>> {
        Ok(Responses { cached: [(lit()?, held)].into(), ..responses })
    }

    const REGISTRY: &str = "[dependencies]
lit = { version = \"^3\", output = \"lit.rs\", backend = \"maud\" }

[pins]
lit = { version = \"3.3.1\", integrity = \"sha512-bGl0\" }
";
    const PATH: &str = "[dependencies]
a = { path = \"a\", output = \"out\", types = \"t\" }

[pins]
lit = { version = \"3.3.1\", integrity = \"sha512-bGl0\" }
";
    const LIT_JSON: &str = r#"{ "name": "lit", "customElements": "./cem.json" }"#;
    const A_JSON: &str =
        r#"{ "name": "a", "customElements": "./dist/cem.json", "dependencies": { "lit": "^3" } }"#;

    /// The jobs of the run, one `Debug` text each.
    fn jobs(responses: &Responses) -> Result<Vec<String>, Box<dyn core::error::Error>> {
        let round = run(Peek(flags(false)), responses, Verbosity::Normal);
        Ok(reported(round).ok_or("not done")?.lines)
    }

    /// What the run says of each entry that cannot be used.
    fn problems(
        responses: &Responses,
        print_features: bool,
    ) -> Result<Vec<Said>, Box<dyn core::error::Error>> {
        let round = run(Peek(flags(print_features)), responses, Verbosity::Normal);
        let error = failed(round).ok_or("did not fail")?;
        let top: &dyn miette::Diagnostic = &error;
        let related = core::iter::successors(Some(top), |d| d.diagnostic_source())
            .filter_map(miette::Diagnostic::related)
            .flatten();
        Ok(related.map(told).collect())
    }

    /// What `entry` says: the lines of its cause chain, and the help of the last cause.
    fn told(entry: &dyn miette::Diagnostic) -> Said {
        let head: &dyn core::error::Error = entry;
        let lines =
            core::iter::successors(Some(head), |e| e.source()).map(ToString::to_string).collect();
        let causes = core::iter::successors(Some(entry), |d| d.diagnostic_source());
        let help = causes.last().and_then(miette::Diagnostic::help);
        (lines, help.map(|help| help.to_string()))
    }

    /// An entry that cannot be used, for the cause `lines`.
    fn said(entry: &str, causes: &[&str], help: Option<&str>) -> Said {
        let head = format!("cannot use the entry {entry} of app/sofi.toml");
        let lines = [head].into_iter().chain(causes.iter().map(|&cause| cause.to_owned()));
        (lines.collect(), help.map(str::to_owned))
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(Peek(flags(false)), &Responses::default(), Verbosity::Normal);
        assert_eq!(requested(round), Some((Request::Read("app/sofi.toml".into()), 0)));
    }

    #[test]
    fn a_registry_dependency_asks_the_cache_for_its_pin_next() -> Fallible {
        let round = run(Peek(flags(false)), &responses(REGISTRY, &[]), Verbosity::Normal);
        assert_eq!(requested(round), Some((Request::Cached(lit()?), 0)));
        Ok(())
    }

    #[test]
    fn a_registry_dependency_is_read_from_the_cache_by_its_pin() -> Fallible {
        let answers = responses(REGISTRY, &[("/cache/lit/3.3.1/package.json", LIT_JSON)]);
        let answers = cache_holds(answers, InCache::Dir(LIT_DIR.into()))?;

        let expected =
            Library { backend: Backend::Maud, ..job("lit", LIT_DIR, "./cem.json", "app/lit.rs")? };
        assert_eq!(jobs(&answers)?, [format!("{expected:?}")]);
        Ok(())
    }

    #[test]
    fn a_path_library_is_its_folder_and_its_dependencies_must_be_fetched() -> Fallible {
        let answers = responses(PATH, &[("app/a/package.json", A_JSON)]);
        let answers = cache_holds(answers, InCache::Dir(LIT_DIR.into()))?;

        let expected = Library {
            types: Some("app/t".into()),
            ..job("a", "app/a", "./dist/cem.json", "app/out")?
        };
        assert_eq!(jobs(&answers)?, [format!("{expected:?}")]);
        Ok(())
    }

    #[test]
    fn a_path_library_with_an_unfetched_dependency_is_a_problem_with_its_help() -> Fallible {
        let answers = responses(PATH, &[("app/a/package.json", A_JSON)]);
        let answers = cache_holds(answers, InCache::Absent)?;

        let unfetched = said("a", &["lit@3.3.1 is not in the cache"], Some("run sofi fetch"));
        assert_eq!(problems(&answers, false)?, [unfetched]);
        Ok(())
    }

    #[test]
    fn an_unfetched_pin_is_a_problem_with_its_help() -> Fallible {
        let answers = cache_holds(responses(REGISTRY, &[]), InCache::Absent)?;

        let unfetched = said("lit", &["lit@3.3.1 is not in the cache"], Some("run sofi fetch"));
        assert_eq!(problems(&answers, false)?, [unfetched]);
        Ok(())
    }

    #[test]
    fn a_cache_that_is_nowhere_is_a_problem_for_a_registry_dependency() -> Fallible {
        let answers = cache_holds(responses(REGISTRY, &[]), InCache::NoCache)?;

        let nowhere =
            said("lit", &["there is no cache directory"], Some("set XDG_CACHE_HOME or HOME"));
        assert_eq!(problems(&answers, false)?, [nowhere]);
        Ok(())
    }

    #[test]
    fn a_cache_that_is_nowhere_does_not_stop_a_path_library() -> Fallible {
        let answers = responses(PATH, &[("app/a/package.json", A_JSON)]);

        assert_eq!(jobs(&cache_holds(answers, InCache::NoCache)?)?.len(), 1);
        Ok(())
    }

    #[test]
    fn a_missing_package_json_names_the_file_then_the_kind() -> Fallible {
        let answers = Responses {
            read: [
                found("app/sofi.toml", PATH),
                (
                    "app/a/package.json".into(),
                    Ok(File::Missing { path: "app/a/package.json".into() }),
                ),
            ]
            .into(),
            ..Responses::default()
        };

        let missing = said("a", &["cannot read app/a/package.json", "entity not found"], None);
        assert_eq!(problems(&answers, false)?, [missing]);
        Ok(())
    }

    #[test]
    fn a_library_that_is_another_package_is_a_problem() -> Fallible {
        let answers = responses(
            PATH,
            &[("app/a/package.json", r#"{ "name": "b", "customElements": "./c.json" }"#)],
        );

        let other = said("a", &["app/a/package.json names b, not a"], None);
        assert_eq!(problems(&answers, false)?, [other]);
        Ok(())
    }

    #[test]
    fn a_pin_outside_the_range_and_a_missing_pin_stop_the_entry_before_the_cache() -> Fallible {
        let outside = REGISTRY.replace("^3", "^4");
        let unpinned =
            REGISTRY.replace("lit = { version = \"3.3.1\", integrity = \"sha512-bGl0\" }\n", "");
        let help = Some("run sofi update");

        assert_eq!(
            problems(&responses(&outside, &[]), false)?,
            [said("lit", &["the pin 3.3.1 does not satisfy ^4"], help)]
        );
        assert_eq!(
            problems(&responses(&unpinned, &[]), false)?,
            [said("lit", &["lit has no pin in [pins]"], help)]
        );
        Ok(())
    }

    #[test]
    fn print_features_needs_every_entry_in_the_features_layout() -> Fallible {
        let answers = responses(PATH, &[("app/a/package.json", A_JSON)]);
        let answers = cache_holds(answers, InCache::Dir(LIT_DIR.into()))?;

        let misfit = said("a", &["print-features needs the features layout, not file"], None);
        assert_eq!(problems(&answers, true)?, [misfit]);
        Ok(())
    }

    /// The one job of `PATH`.
    fn path_job() -> Result<Library, Box<dyn core::error::Error>> {
        Ok(Library {
            types: Some("app/t".into()),
            ..job("a", "app/a", "./dist/cem.json", "app/out")?
        })
    }

    /// The generator asked for the job of `PATH`.
    fn asked() -> Result<Asked, Box<dyn core::error::Error>> {
        let (config, editor, format) = ("app/sofi.toml".into(), Editor::default(), Format::Text);
        Ok(Asked { config, jobs: vec![path_job()?], editor, format })
    }

    /// The answers of a project of `PATH` whose generator says `answer` to `asked`.
    fn generated(asked: Asked, answer: Answer) -> Result<Responses, Box<dyn core::error::Error>> {
        let answers = responses(PATH, &[("app/a/package.json", A_JSON)]);
        let answers = cache_holds(answers, InCache::Dir(LIT_DIR.into()))?;
        Ok(Responses { generate: [(asked, answer)].into(), ..answers })
    }

    /// The report of `sofi gen` with `flags` once the generator says `effects` of the one job.
    fn ran_with(
        flags: Generate,
        effects: Vec<Effect>,
    ) -> Result<Report, Box<dyn core::error::Error>> {
        let answer = Answer::Ran { jobs: vec![Ok(effects)], editor: Ok(Vec::new()) };
        let asked = Asked { format: flags.format, ..asked()? };
        let answers = generated(asked, answer)?;
        Ok(reported(run(flags, &answers, Verbosity::Normal)).ok_or("not done")?)
    }

    fn a_write() -> Effect {
        Effect::Write {
            path: "app/out/a.rs".into(),
            old: Some("old\n".into()),
            new: "new\n".into(),
        }
    }

    fn a_remove() -> Effect {
        Effect::Remove { path: "app/out/b.rs".into(), old: "gone\n".into() }
    }

    fn a_note(kind: Kind) -> Effect {
        Effect::Note { kind, lines: vec!["  ! kept".into()] }
    }

    #[test]
    fn the_jobs_are_asked_of_the_generator_once_planned() -> Fallible {
        let answers = responses(PATH, &[("app/a/package.json", A_JSON)]);
        let answers = cache_holds(answers, InCache::Dir(LIT_DIR.into()))?;

        let round = run(flags(false), &answers, Verbosity::Normal);
        assert_eq!(requested(round), Some((Request::Generate(Box::new(asked()?)), 0)));
        Ok(())
    }

    #[test]
    fn a_run_writes_the_files_removes_the_stale_ones_and_tells_the_notes() -> Fallible {
        let report = ran_with(flags(false), vec![a_write(), a_remove(), a_note(Kind::Kept)])?;

        assert_eq!(report.files.keys().collect::<Vec<_>>(), [&PathBuf::from("app/out/a.rs")]);
        assert_eq!(report.removed, [PathBuf::from("app/out/b.rs")]);
        assert_eq!(report.stderr, ["  ! kept"]);
        assert_eq!(report.verdict, ExitStatus::Success);
        Ok(())
    }

    #[test]
    fn a_check_writes_nothing_and_diffs_every_change_as_drift() -> Fallible {
        let report = ran_with(
            Generate { check: true, ..flags(false) },
            vec![a_write(), a_remove(), a_note(Kind::Kept)],
        )?;

        assert!(report.files.is_empty() && report.removed.is_empty());
        assert_eq!(
            report.stderr,
            [
                "--- app/out/a.rs",
                "+++ generated",
                "@@ -1 +1 @@",
                "-old",
                "+new",
                "--- app/out/b.rs",
                "+++ generated",
                "@@ -1 +0,0 @@",
                "-gone",
            ]
        );
        assert_eq!(report.verdict, ExitStatus::Failure);
        Ok(())
    }

    #[test]
    fn a_check_of_a_job_with_nothing_to_change_is_clean() -> Fallible {
        let report =
            ran_with(Generate { check: true, ..flags(false) }, vec![a_note(Kind::Warned)])?;

        assert_eq!(
            (report.stderr, report.verdict),
            (vec!["  ! kept".to_owned()], ExitStatus::Success)
        );
        Ok(())
    }

    #[test]
    fn quiet_hides_the_notes_but_not_the_changes() -> Fallible {
        let quiet = Generate { quiet: true, check: true, ..flags(false) };
        let report = ran_with(quiet, vec![a_note(Kind::Warned), a_write()])?;

        assert_eq!(report.stderr.first().map(String::as_str), Some("--- app/out/a.rs"));
        assert!(!report.stderr.iter().any(|line| line == "  ! kept"));
        Ok(())
    }

    #[test]
    fn a_json_check_is_a_line_per_change() -> Fallible {
        let json = Generate { check: true, format: Format::Json, ..flags(false) };
        let report = ran_with(json, vec![a_remove()])?;

        assert_eq!(report.stderr, [r#"{"kind":"remove","path":"app/out/b.rs"}"#]);
        Ok(())
    }

    #[test]
    fn jobs_that_cannot_run_are_the_lines_of_their_problems() -> Fallible {
        let answer = Answer::Refused(vec!["the entries a and b both write x".into()]);
        let answers = generated(asked()?, answer)?;
        let report = reported(run(flags(false), &answers, Verbosity::Normal)).ok_or("not done")?;

        assert_eq!(report.stderr, ["the entries a and b both write x"]);
        assert_eq!((report.files.len(), report.verdict), (0, ExitStatus::Error));
        Ok(())
    }

    #[test]
    fn editor_files_are_written_with_the_files_of_the_jobs() -> Fallible {
        let editor = Editor { vscode: Some("app/html.json".into()), css: None };
        let answer = Answer::Ran {
            jobs: vec![Ok(Vec::new())],
            editor: Ok(vec![("app/html.json".into(), "{}\n".into())]),
        };
        let answers = generated(Asked { editor, ..asked()? }, answer)?;
        let flags = Generate { vscode_data: Some("app/html.json".into()), ..flags(false) };
        let report = reported(run(flags, &answers, Verbosity::Normal)).ok_or("not done")?;

        let written = report.files.get(&PathBuf::from("app/html.json"));
        assert_eq!(written, Some(&(b"{}\n".to_vec(), None)));
        Ok(())
    }
}
