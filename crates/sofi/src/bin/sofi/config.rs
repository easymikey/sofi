//! What `sofi gen` is asked to do: command-line flags and `sofi.toml` entries
//! become [`Job`]s, and a job becomes a [`Plan`]. Pure: reading files,
//! writing and printing are `main.rs`.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use nodejs_semver::{Range, Version};
use sofi_core::{Backend, Elements, Plan};

/// A rename rule written `FROM=TO`, as a command line or config value.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct RenameRule {
    /// The pattern of the tags to rename.
    pub(crate) from: String,
    /// The pattern of the new tags.
    pub(crate) to: String,
}

impl std::str::FromStr for RenameRule {
    type Err = String;

    fn from_str(rule: &str) -> Result<Self, String> {
        rule.split_once('=')
            .map(|(from, to)| Self {
                from: from.to_owned(),
                to: to.to_owned(),
            })
            .ok_or_else(|| format!("rename {rule:?} is not FROM=TO"))
    }
}

impl TryFrom<String> for RenameRule {
    type Error = String;

    fn try_from(rule: String) -> Result<Self, String> {
        rule.parse()
    }
}

/// A `sofi_core::Backend` as a command line or config value.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum BackendChoice {
    /// Plain markup strings.
    #[default]
    Html,
    /// `maud::Render` impls.
    Maud,
    /// A component per element.
    Dioxus,
    /// A module of leptos components.
    Leptos,
}

impl BackendChoice {
    /// The name of the port of this choice, which is also its `--backend`
    /// value.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Html => <sofi_core::Html as Backend>::NAME,
            Self::Maud => <sofi_maud::Maud as Backend>::NAME,
            Self::Dioxus => <sofi_dioxus::Dioxus as Backend>::NAME,
            Self::Leptos => <sofi_leptos::Leptos as Backend>::NAME,
        }
    }
}

/// How the generated module is laid out: the `--layout` value.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Layout {
    /// A file per manifest.
    #[default]
    File,
    /// A directory with `mod.rs` and a file per element.
    Modules,
    /// As `modules`, each element module behind the cargo feature named after
    /// its tag.
    Features,
}

impl Layout {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Modules => "modules",
            Self::Features => "features",
        }
    }
}

/// One generation: the `sofi gen` flags, or a dependency of the config file
/// resolved to its manifest.
#[derive(Debug)]
pub(crate) struct Entry {
    /// Paths to custom-elements.json files.
    pub manifests: Vec<PathBuf>,
    /// A `.rs` file, or a directory.
    pub output: PathBuf,
    /// Directory of the `.d.ts` files the manifests' module paths map onto.
    pub types: Option<PathBuf>,
    /// What the generated code plugs into.
    pub backend: BackendChoice,
    /// How the module is laid out.
    pub layout: Layout,
    /// Globs of the tags to keep.
    pub only: Vec<String>,
    /// Globs of the tags to drop.
    pub except: Vec<String>,
    /// Rename rules written `FROM=TO`, the first match wins.
    pub rename: Vec<RenameRule>,
    /// The exact version of every pinned package, by name, which stand in for
    /// the library's package-lock.json; none for a manifest given as a flag.
    pub pins: Option<BTreeMap<String, String>>,
}

/// One `[pins]` entry of the config file: the exact version of a package of
/// the resolved tree and the digest its tarball must have.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pin {
    /// The exact version.
    pub(crate) version: String,
    /// The `sha512-<base64>` of the tarball.
    pub(crate) integrity: String,
}

/// One `[dependencies]` entry of the config file as written.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Dependency {
    /// The library directory of a path dependency.
    #[serde(default)]
    path: Option<PathBuf>,
    /// The npm range of a registry dependency.
    #[serde(default)]
    version: Option<String>,
    /// A `.rs` file, or a directory.
    output: PathBuf,
    #[serde(default)]
    types: Option<PathBuf>,
    #[serde(default)]
    backend: BackendChoice,
    #[serde(default)]
    layout: Layout,
    #[serde(default)]
    only: Vec<String>,
    #[serde(default)]
    except: Vec<String>,
    #[serde(default)]
    rename: Vec<RenameRule>,
}

impl Dependency {
    /// The entry of the dependency `name`, its paths relative to `dir`: the
    /// manifest is the `customElements` of the library's package.json. A
    /// registry dependency's library is the package its pin names in `cache`;
    /// the dependencies of a path dependency's library must be pinned, and
    /// cached when `cache` is known.
    fn entry(
        self,
        name: &str,
        dir: &Path,
        pins: &BTreeMap<String, Pin>,
        cache: Option<&Path>,
    ) -> Result<Entry, Problem> {
        let (library, is_path) = match (self.path, self.version) {
            (Some(path), None) => Ok((dir.join(path), true)),
            (None, Some(range)) => pinned_library(name, &range, pins, cache)
                .map(|library| (library, false)),
            (None, None) => Err(Problem::NoSource),
            (Some(_), Some(_)) => Err(Problem::TwoSources),
        }?;
        let (package_json, text) = read_package_json(&library)?;
        let found = crate::package_field(Some(&text), &["name"]);
        if found.as_deref() != Some(name) {
            return Err(Problem::NameMismatch {
                name: name.to_owned(),
                path: package_json,
                found: found.unwrap_or_default(),
            });
        }
        let manifest = crate::package_field(Some(&text), &["customElements"])
            .map(|field| library.join(field.trim_start_matches("./")))
            .ok_or(Problem::NoCustomElements { path: package_json })?;
        if is_path {
            pinned_dependencies(&text, pins, cache)?;
        }
        Ok(Entry {
            manifests: vec![manifest],
            output: dir.join(self.output),
            types: self.types.map(|types| dir.join(types)),
            backend: self.backend,
            layout: self.layout,
            only: self.only,
            except: self.except,
            rename: self.rename,
            pins: Some(
                pins.iter()
                    .map(|(package, pin)| (package.clone(), pin.version.clone()))
                    .collect(),
            ),
        })
    }
}

/// The path and the text of the package.json of the library `library`.
fn read_package_json(library: &Path) -> Result<(PathBuf, String), Problem> {
    let path = library.join("package.json");
    std::fs::read_to_string(&path)
        .map(|text| (path.clone(), text))
        .map_err(|error| Problem::PackageJson {
            path,
            message: error.to_string(),
        })
}

/// The `name` of the library in the directory `library`, which must have one
/// and a `customElements` field.
pub(crate) fn library_name(library: &Path) -> Result<String, Problem> {
    let (path, text) = read_package_json(library)?;
    crate::package_field(Some(&text), &["customElements"])
        .ok_or_else(|| Problem::NoCustomElements { path: path.clone() })?;
    crate::package_field(Some(&text), &["name"]).ok_or(Problem::NoName { path })
}

/// The (name, range) of the packages the package.json `text` needs at run
/// time: its `dependencies` and `peerDependencies`.
pub(crate) fn library_dependencies(text: &str) -> Vec<(String, String)> {
    let package: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    ["dependencies", "peerDependencies"]
        .iter()
        .filter_map(|field| package.get(field)?.as_object())
        .flatten()
        .filter_map(|(name, range)| Some((name.clone(), range.as_str()?.to_owned())))
        .collect()
}

/// Whether every runtime dependency of the library whose package.json is
/// `text` is in `pins` and, when `cache` is known, fetched.
fn pinned_dependencies(
    text: &str,
    pins: &BTreeMap<String, Pin>,
    cache: Option<&Path>,
) -> Result<(), Problem> {
    library_dependencies(text).iter().try_for_each(|(name, _)| {
        let pin = pins
            .get(name)
            .ok_or_else(|| Problem::NotPinned { name: name.clone() })?;
        cache.map_or(Ok(()), |root| {
            sofi_core::package_dir(root, name, &pin.version)
                .filter(|package| package.is_dir())
                .map(drop)
                .ok_or_else(|| Problem::NotCached {
                    name: name.clone(),
                    version: pin.version.clone(),
                })
        })
    })
}

/// The directory in `cache` of the package `name` as `pins` hold it, which
/// must satisfy `range` and be fetched.
fn pinned_library(
    name: &str,
    range: &str,
    pins: &BTreeMap<String, Pin>,
    cache: Option<&Path>,
) -> Result<PathBuf, Problem> {
    let pin = pins.get(name).ok_or_else(|| Problem::NotPinned {
        name: name.to_owned(),
    })?;
    let wanted = Range::parse(range).map_err(|error| Problem::BadRange {
        range: range.to_owned(),
        message: error.to_string(),
    })?;
    Version::parse(&pin.version)
        .ok()
        .filter(|version| version.satisfies(&wanted))
        .ok_or_else(|| Problem::PinOutsideRange {
            version: pin.version.clone(),
            range: range.to_owned(),
        })?;
    let root = cache.ok_or(Problem::NoCache)?;
    sofi_core::package_dir(root, name, &pin.version)
        .filter(|library| library.join("package.json").is_file())
        .ok_or_else(|| Problem::NotCached {
            name: name.to_owned(),
            version: pin.version.clone(),
        })
}

/// Something wrong with a [`Job`] or the config file.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Problem {
    /// The config file cannot be read or parsed.
    #[error("{}: {message}", path.display())]
    Config {
        /// The config file.
        path: PathBuf,
        /// What is wrong with it.
        message: String,
    },
    /// An entry lists no manifest.
    #[error("manifests is empty")]
    NoManifests,
    /// A `.rs` output takes one manifest.
    #[error("output {} is a file but {count} manifests were given", output.display())]
    FileForMany {
        /// The output.
        output: PathBuf,
        /// How many manifests.
        count: usize,
    },
    /// A module directory takes one manifest.
    #[error("layout {layout} writes one directory, not {count} manifests to {}", output.display())]
    LayoutForMany {
        /// The layout.
        layout: &'static str,
        /// The output.
        output: PathBuf,
        /// How many manifests.
        count: usize,
    },
    /// A module layout needs a directory, not a `.rs` file.
    #[error("layout {layout} writes a directory, not {}", output.display())]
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
    /// Printing the features table needs the `features` layout.
    #[error("print-features needs layout features, not {layout}")]
    PrintFeatures {
        /// The layout.
        layout: &'static str,
    },
    /// A registry dependency, or a dependency of a path library, has no entry
    /// in `[pins]`.
    #[error("{name} has no pin in [pins]; run `sofi add` or `sofi update` to write it")]
    NotPinned {
        /// The package.
        name: String,
    },
    /// The `version` of a registry dependency is not an npm range.
    #[error("cannot read the range {range}: {message}")]
    BadRange {
        /// The range as written.
        range: String,
        /// What is wrong with it.
        message: String,
    },
    /// The pinned version is not in the dependency's range.
    #[error("the pin {version} does not satisfy {range}; run `sofi update`")]
    PinOutsideRange {
        /// The pinned version.
        version: String,
        /// The range of the dependency.
        range: String,
    },
    /// A registry dependency needs the cache, which has no place to be.
    #[error("no cache directory: set XDG_CACHE_HOME or HOME")]
    NoCache,
    /// The pinned package is not in the cache.
    #[error("{name}@{version} is not in the cache; run `sofi fetch`")]
    NotCached {
        /// The package.
        name: String,
        /// The pinned version.
        version: String,
    },
    /// A dependency has neither `path` nor `version`.
    #[error("needs a path")]
    NoSource,
    /// A dependency has both `path` and `version`.
    #[error("path and version are exclusive")]
    TwoSources,
    /// The library's package.json cannot be read.
    #[error("{}: {message}", path.display())]
    PackageJson {
        /// The package.json.
        path: PathBuf,
        /// What is wrong with it.
        message: String,
    },
    /// The package.json has no `name`.
    #[error("{} has no name field", path.display())]
    NoName {
        /// The package.json.
        path: PathBuf,
    },
    /// The dependency key is not the package.json `name`.
    #[error("{} names {found:?}, not {name:?}", path.display())]
    NameMismatch {
        /// The dependency key.
        name: String,
        /// The package.json.
        path: PathBuf,
        /// Its `name`, empty when it has none.
        found: String,
    },
    /// The package.json has no `customElements` field.
    #[error("{} has no customElements field", path.display())]
    NoCustomElements {
        /// The package.json.
        path: PathBuf,
    },
    /// A problem of one `[dependencies]` entry of the config file.
    #[error("{} [dependencies] {name:?}: {problem}", path.display())]
    Entry {
        /// The config file.
        path: PathBuf,
        /// The dependency key.
        name: String,
        /// What is wrong with it.
        problem: Box<Problem>,
    },
}

/// Which module directory layout a [`Target::Dir`] has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Split {
    /// `Plan::modules`.
    Modules,
    /// `Plan::features`.
    Features,
}

/// Where a job's modules go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// One file `name` under `root`.
    File {
        /// The directory of the file.
        root: PathBuf,
        /// The file name.
        name: PathBuf,
    },
    /// A file per manifest in the directory `root`, named after its package.
    Each {
        /// The output directory.
        root: PathBuf,
    },
    /// The module directory `dir` under `root`.
    Dir {
        /// The parent of the module directory.
        root: PathBuf,
        /// The module directory's name.
        dir: PathBuf,
        /// What it holds.
        split: Split,
    },
}

impl Target {
    /// The target of `output` with `layout` for `count` manifests, or every
    /// problem with the combination.
    fn new(output: &Path, layout: Layout, count: usize) -> Result<Self, Vec<Problem>> {
        let is_file = output.extension().is_some_and(|ext| ext == "rs");
        let name = output.file_name().map(PathBuf::from);
        let root = output.parent().map_or_else(PathBuf::new, Path::to_path_buf);
        let wants_dir = !is_file && layout != Layout::File;
        let problems: Vec<Problem> = [
            (is_file && count > 1).then(|| Problem::FileForMany {
                output: output.to_path_buf(),
                count,
            }),
            (is_file && layout != Layout::File).then(|| Problem::LayoutForFile {
                layout: layout.name(),
                output: output.to_path_buf(),
            }),
            (wants_dir && count > 1).then(|| Problem::LayoutForMany {
                layout: layout.name(),
                output: output.to_path_buf(),
                count,
            }),
            (wants_dir && name.is_none()).then(|| Problem::NoDirName {
                output: output.to_path_buf(),
            }),
        ]
        .into_iter()
        .flatten()
        .collect();
        let target = match (is_file, layout, name) {
            (true, _, Some(name)) => Some(Self::File { root, name }),
            (false, Layout::File, _) => Some(Self::Each {
                root: output.to_path_buf(),
            }),
            (false, Layout::Modules, Some(dir)) => Some(Self::Dir {
                root,
                dir,
                split: Split::Modules,
            }),
            (false, Layout::Features, Some(dir)) => Some(Self::Dir {
                root,
                dir,
                split: Split::Features,
            }),
            (true | false, _, None) => None,
        };
        target.filter(|_| problems.is_empty()).ok_or(problems)
    }

    /// The directory the plan is written to or checked against.
    pub(crate) fn root(&self) -> &Path {
        match self {
            Self::File { root, .. } | Self::Each { root } | Self::Dir { root, .. } => {
                root
            }
        }
    }

    /// `elements`, generated from `manifest`, at the place of this target;
    /// `module` names the file of a manifest in a directory of files.
    fn place<B: Backend + Default + 'static>(
        &self,
        manifest: &Path,
        elements: Elements<B>,
        module: &impl Fn(&Path) -> String,
    ) -> Plan {
        match self {
            Self::File { name, .. } => Plan::file(name, elements),
            Self::Each { .. } => {
                Plan::file(format!("{}.rs", module(manifest)), elements)
            }
            Self::Dir {
                dir,
                split: Split::Modules,
                ..
            } => Plan::modules(dir, elements),
            Self::Dir {
                dir,
                split: Split::Features,
                ..
            } => Plan::features(dir, elements),
        }
    }
}

/// One generation: which manifests, how they are selected and renamed, and
/// where the modules go.
#[derive(Debug, Clone)]
pub(crate) struct Job {
    manifests: Vec<PathBuf>,
    backend: BackendChoice,
    only: Vec<String>,
    except: Vec<String>,
    rename: Vec<RenameRule>,
    types: Option<PathBuf>,
    cache: Option<PathBuf>,
    pins: Option<BTreeMap<String, String>>,
    target: Target,
}

impl TryFrom<Entry> for Job {
    type Error = Vec<Problem>;

    /// The job of `entry`, or every problem with it together.
    fn try_from(entry: Entry) -> Result<Self, Vec<Problem>> {
        let (target, target_problems) =
            match Target::new(&entry.output, entry.layout, entry.manifests.len()) {
                Ok(target) => (Some(target), Vec::new()),
                Err(problems) => (None, problems),
            };
        let problems: Vec<Problem> = entry
            .manifests
            .is_empty()
            .then_some(Problem::NoManifests)
            .into_iter()
            .chain(target_problems)
            .collect();
        target
            .filter(|_| problems.is_empty())
            .map(|target| Self {
                manifests: entry.manifests,
                backend: entry.backend,
                only: entry.only,
                except: entry.except,
                rename: entry.rename,
                types: entry.types,
                cache: None,
                pins: entry.pins,
                target,
            })
            .ok_or(problems)
    }
}

impl Job {
    /// The manifests to generate.
    pub(crate) fn manifests(&self) -> &[PathBuf] {
        &self.manifests
    }

    /// This job reading dependency types from `cache` instead of the default.
    pub(crate) fn cache(self, cache: Option<PathBuf>) -> Self {
        Self { cache, ..self }
    }

    /// Where the modules go.
    pub(crate) const fn target(&self) -> &Target {
        &self.target
    }

    /// Where every manifest of the job lands, as a plan; `module` names the
    /// file of a manifest in a directory of files.
    pub(crate) fn plan(&self, module: impl Fn(&Path) -> String) -> Plan {
        self.manifests
            .iter()
            .map(|manifest| match self.backend {
                BackendChoice::Html => self.place(
                    manifest,
                    sofi_core::html::Elements::new(manifest),
                    &module,
                ),
                BackendChoice::Maud => {
                    self.place(manifest, sofi_maud::Elements::new(manifest), &module)
                }
                BackendChoice::Dioxus => {
                    self.place(manifest, sofi_dioxus::Elements::new(manifest), &module)
                }
                BackendChoice::Leptos => {
                    self.place(manifest, sofi_leptos::Elements::new(manifest), &module)
                }
            })
            .collect()
    }

    /// The elements of `manifest` for editors: the settings of the job on
    /// the HTML backend, which every backend shares.
    pub(crate) fn editor_elements(&self, manifest: &Path) -> Elements<sofi_core::Html> {
        self.described(sofi_core::html::Elements::new(manifest))
    }

    /// `elements` with the selection, rename rules and `.d.ts` directory of
    /// the job.
    fn described<B: Backend + Default>(&self, elements: Elements<B>) -> Elements<B> {
        let elements = self.types.iter().fold(
            elements.only(&self.only).except(&self.except),
            Elements::types,
        );
        let elements = self.cache.iter().fold(elements, Elements::cache);
        let elements = self
            .pins
            .iter()
            .fold(elements, |elements, pins| elements.pins(pins.clone()));
        self.rename.iter().fold(elements, |elements, rule| {
            elements.rename(&rule.from, &rule.to)
        })
    }

    fn place<B: Backend + Default + 'static>(
        &self,
        manifest: &Path,
        elements: Elements<B>,
        module: &impl Fn(&Path) -> String,
    ) -> Plan {
        let elements = self.described(elements);
        self.target.place(manifest, elements, module)
    }
}

/// The config file as written.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    dependencies: BTreeMap<String, Dependency>,
    #[serde(default)]
    pins: BTreeMap<String, Pin>,
}

/// The config file `path` with `text`, and the directory its paths are
/// relative to.
fn read_file(path: &Path, text: &str) -> Result<(PathBuf, File), Vec<Problem>> {
    toml::from_str(text)
        .map(|file| {
            (
                path.parent().map_or_else(PathBuf::new, Path::to_path_buf),
                file,
            )
        })
        .map_err(|error| {
            vec![Problem::Config {
                path: path.to_path_buf(),
                message: error.message().to_owned(),
            }]
        })
}

/// `problems` of the dependency `name` of the config file `path`.
fn of_entry(path: &Path, name: &str, problems: Vec<Problem>) -> Vec<Problem> {
    problems
        .into_iter()
        .map(|problem| Problem::Entry {
            path: path.to_path_buf(),
            name: name.to_owned(),
            problem: Box::new(problem),
        })
        .collect()
}

/// The values of `results`, or every problem of the failed ones.
fn together<T>(
    results: impl Iterator<Item = Result<T, Vec<Problem>>>,
) -> Result<Vec<T>, Vec<Problem>> {
    let (found, failed): (Vec<_>, Vec<_>) = results.partition(Result::is_ok);
    let problems: Vec<Problem> = failed
        .into_iter()
        .filter_map(Result::err)
        .flatten()
        .collect();
    if problems.is_empty() {
        Ok(found.into_iter().filter_map(Result::ok).collect())
    } else {
        Err(problems)
    }
}

/// The `[dependencies]` of the config file `path` with `text`, as jobs whose
/// paths are relative to the file's directory, or every problem. A registry
/// dependency reads its pinned package from `cache`.
///
/// With `print_features`, an entry without the `features` layout is a problem.
pub(crate) fn parse_config(
    path: &Path,
    text: &str,
    print_features: bool,
    cache: Option<&Path>,
) -> Result<Vec<Job>, Vec<Problem>> {
    let (dir, file) = read_file(path, text)?;
    together(file.dependencies.into_iter().map(|(name, dependency)| {
        let layout = dependency.layout;
        let misfit = (print_features && layout != Layout::Features).then(|| {
            Problem::PrintFeatures {
                layout: layout.name(),
            }
        });
        let job = dependency
            .entry(&name, &dir, &file.pins, cache)
            .map_err(|problem| vec![problem])
            .and_then(Job::try_from);
        match (job, misfit) {
            (Ok(job), None) => Ok(job),
            (job, misfit) => Err(misfit
                .into_iter()
                .chain(job.err().into_iter().flatten())
                .collect::<Vec<_>>()),
        }
        .map_err(|problems| of_entry(path, &name, problems))
    }))
}

/// The library directories of the path dependencies and the pins of a config
/// file.
pub(crate) type FetchInputs = (Vec<PathBuf>, BTreeMap<String, Pin>);

/// What `sofi fetch` reads of the config file `path` with `text`: the library
/// directories of the path dependencies, each named as its key says, and the
/// `[pins]`.
pub(crate) fn fetch_inputs(
    path: &Path,
    text: &str,
) -> Result<FetchInputs, Vec<Problem>> {
    let (dir, file) = read_file(path, text)?;
    together(
        file.dependencies
            .into_iter()
            .filter_map(|(name, dependency)| {
                dependency.path.map(|library| (name, dir.join(library)))
            })
            .map(|(name, library)| {
                library_name(&library)
                    .and_then(|found| {
                        if found == name {
                            Ok(library.clone())
                        } else {
                            Err(Problem::NameMismatch {
                                name: name.clone(),
                                path: library.join("package.json"),
                                found,
                            })
                        }
                    })
                    .map_err(|problem| of_entry(path, &name, vec![problem]))
            }),
    )
    .map(|libraries| (libraries, file.pins))
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "a failed setup step should fail the test"
)]
mod tests {
    use std::{collections::HashSet, path::Path};

    use clap::ValueEnum as _;
    use sofi_core::Effect;

    use super::{BackendChoice, Entry, Job, Layout, Problem, Target, parse_config};

    const BUTTON: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sofi-core/tests/fixtures/button.json"
    );

    fn entry(manifests: &[&str], output: &str, layout: Layout) -> Entry {
        Entry {
            manifests: manifests.iter().map(Into::into).collect(),
            output: output.into(),
            types: None,
            backend: BackendChoice::Html,
            layout,
            only: Vec::new(),
            except: Vec::new(),
            rename: Vec::new(),
            pins: None,
        }
    }

    #[test]
    fn port_names_are_the_backend_values() {
        let names: Vec<(String, &str)> = BackendChoice::value_variants()
            .iter()
            .filter_map(|choice| {
                choice
                    .to_possible_value()
                    .map(|value| (value.get_name().to_owned(), choice.name()))
            })
            .collect();
        assert_eq!(names.len(), 4);
        assert!(names.iter().all(|(cli, port)| cli == port), "{names:?}");
    }

    #[test]
    fn each_choice_plans_its_own_port() {
        let modules: HashSet<String> = BackendChoice::value_variants()
            .iter()
            .map(|backend| {
                let job = Job::try_from(Entry {
                    backend: *backend,
                    ..entry(&[BUTTON], "out/button.rs", Layout::File)
                })
                .unwrap();
                match job.plan(|_| "button".to_owned()).check(job.target().root()) {
                    Ok(effects) => effects
                        .into_iter()
                        .find_map(|effect| {
                            if let Effect::Write { new, .. } = effect {
                                Some(new)
                            } else {
                                None
                            }
                        })
                        .unwrap_or_default(),
                    Err(errors) => errors.to_string(),
                }
            })
            .collect();
        assert_eq!(modules.len(), 4, "one distinct module per port");
        assert!(modules.iter().all(|module| module.contains("SlButton")));
    }

    #[test]
    fn targets_follow_the_output_and_layout() {
        let target = |output, layout| {
            Job::try_from(entry(&[BUTTON], output, layout)).map(|job| job.target)
        };
        assert_eq!(
            target("src/a.rs", Layout::File).unwrap(),
            Target::File {
                root: "src".into(),
                name: "a.rs".into()
            }
        );
        assert_eq!(
            target("src/gen", Layout::File).unwrap(),
            Target::Each {
                root: "src/gen".into()
            }
        );
        assert!(matches!(
            target("src/gen", Layout::Features).unwrap(),
            Target::Dir { root, dir, .. } if root == Path::new("src") && dir == Path::new("gen")
        ));
    }

    #[test]
    fn every_problem_of_an_entry_arrives_together() {
        let problems = Job::try_from(Entry {
            ..entry(&[BUTTON, BUTTON], "x.rs", Layout::Modules)
        })
        .unwrap_err();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert_eq!(
            Job::try_from(entry(&[], "x", Layout::File)).unwrap_err(),
            [Problem::NoManifests]
        );
    }

    /// A directory holding the libraries `a` and `b` (manifest
    /// `dist/cem.json`).
    fn libraries() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        ["a", "b"]
            .into_iter()
            .try_for_each(|name| {
                std::fs::create_dir(tmp.path().join(name))?;
                std::fs::write(
                    tmp.path().join(name).join("package.json"),
                    format!(
                        r#"{{ "name": "{name}", "customElements": "./dist/cem.json" }}"#
                    ),
                )
            })
            .unwrap();
        tmp
    }

    #[test]
    fn config_entries_are_relative_to_the_config_file() {
        let tmp = libraries();
        let config = tmp.path().join("sofi.toml");
        let text = "[dependencies]\na = { path = \"a\", output = \"out\", only = [\"x-*\"], layout = \"modules\" }\n";
        let jobs = parse_config(&config, text, false, None).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(
            jobs.first().unwrap().manifests(),
            [tmp.path().join("a/dist/cem.json")]
        );
        assert_eq!(jobs.first().unwrap().target().root(), tmp.path());
        let unknown = parse_config(
            Path::new("sofi.toml"),
            "[dependencies]\na = { colour = 1 }\n",
            false,
            None,
        );
        assert!(matches!(
            unknown.unwrap_err().as_slice(),
            [Problem::Config { .. }]
        ));
    }

    #[test]
    fn print_features_needs_every_entry_in_the_features_layout() {
        let tmp = libraries();
        let config = tmp.path().join("sofi.toml");
        let text = "[dependencies]\na = { path = \"a\", output = \"a\", layout = \"features\" }\nb = { path = \"b\", output = \"b.rs\" }\n";
        assert_eq!(parse_config(&config, text, false, None).unwrap().len(), 2);
        assert_eq!(
            parse_config(&config, text, true, None).unwrap_err(),
            [Problem::Entry {
                path: config,
                name: "b".into(),
                problem: Box::new(Problem::PrintFeatures { layout: "file" }),
            }]
        );
    }
}
