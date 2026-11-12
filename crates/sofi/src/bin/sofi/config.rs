//! What `sofi gen` is asked to do: command-line flags and `sofi.toml` entries
//! become [`Job`]s, and a job becomes a [`Plan`]. Pure: reading files,
//! writing and printing are `main.rs`.
use std::path::{Path, PathBuf};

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

/// One generation as written: the `sofi gen` flags, or a `[[gen]]` table of
/// the config file.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    /// Paths to custom-elements.json files.
    pub manifests: Vec<PathBuf>,
    /// A `.rs` file, or a directory.
    pub output: PathBuf,
    /// Directory of the `.d.ts` files the manifests' module paths map onto.
    #[serde(default)]
    pub types: Option<PathBuf>,
    /// What the generated code plugs into.
    #[serde(default)]
    pub backend: BackendChoice,
    /// How the module is laid out.
    #[serde(default)]
    pub layout: Layout,
    /// Globs of the tags to keep.
    #[serde(default)]
    pub only: Vec<String>,
    /// Globs of the tags to drop.
    #[serde(default)]
    pub except: Vec<String>,
    /// Rename rules written `FROM=TO`, the first match wins.
    #[serde(default)]
    pub rename: Vec<RenameRule>,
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
    /// A problem of one `[[gen]]` entry of the config file.
    #[error("{} [[gen]] #{index}: {problem}", path.display())]
    Entry {
        /// The config file.
        path: PathBuf,
        /// The entry's position, from 1.
        index: usize,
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

/// The `[[gen]]` tables of the config file `path` with `text`, as jobs whose
/// paths are relative to the file's directory, or every problem.
///
/// With `print_features`, an entry without the `features` layout is a problem.
pub(crate) fn parse_config(
    path: &Path,
    text: &str,
    print_features: bool,
) -> Result<Vec<Job>, Vec<Problem>> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        #[serde(rename = "gen")]
        entries: Vec<Entry>,
    }
    let dir = path.parent().map_or_else(PathBuf::new, Path::to_path_buf);
    let file: File = toml::from_str(text).map_err(|error| {
        vec![Problem::Config {
            path: path.to_path_buf(),
            message: error.message().to_owned(),
        }]
    })?;
    let (jobs, failed): (Vec<_>, Vec<_>) = file
        .entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let misfit =
                (print_features && entry.layout != Layout::Features).then(|| {
                    Problem::PrintFeatures {
                        layout: entry.layout.name(),
                    }
                });
            let job = Job::try_from(Entry {
                manifests: entry
                    .manifests
                    .iter()
                    .map(|manifest| dir.join(manifest))
                    .collect(),
                output: dir.join(&entry.output),
                types: entry.types.map(|types| dir.join(types)),
                ..entry
            });
            match (job, misfit) {
                (Ok(job), None) => Ok(job),
                (job, misfit) => Err(misfit
                    .into_iter()
                    .chain(job.err().into_iter().flatten())
                    .collect::<Vec<_>>()),
            }
            .map_err(|problems| {
                problems
                    .into_iter()
                    .map(|problem| Problem::Entry {
                        path: path.to_path_buf(),
                        index: index + 1,
                        problem: Box::new(problem),
                    })
                    .collect::<Vec<_>>()
            })
        })
        .partition(Result::is_ok);
    let problems: Vec<Problem> = failed
        .into_iter()
        .filter_map(Result::err)
        .flatten()
        .collect();
    if problems.is_empty() {
        Ok(jobs.into_iter().filter_map(Result::ok).collect())
    } else {
        Err(problems)
    }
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

    #[test]
    fn config_entries_are_relative_to_the_config_file() {
        let text = "[[gen]]\nmanifests = [\"a.json\"]\noutput = \"out\"\nonly = [\"x-*\"]\nlayout = \"modules\"\n";
        let jobs = parse_config(Path::new("app/sofi.toml"), text, false).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs.first().unwrap().manifests(), [Path::new("app/a.json")]);
        assert_eq!(jobs.first().unwrap().target().root(), Path::new("app"));
        let unknown =
            parse_config(Path::new("sofi.toml"), "[[gen]]\ncolour = 1\n", false);
        assert!(matches!(
            unknown.unwrap_err().as_slice(),
            [Problem::Config { .. }]
        ));
    }

    #[test]
    fn print_features_needs_every_entry_in_the_features_layout() {
        let text = "[[gen]]\nmanifests = [\"a.json\"]\noutput = \"a\"\nlayout = \"features\"\n\n[[gen]]\nmanifests = [\"b.json\"]\noutput = \"b.rs\"\n";
        assert_eq!(
            parse_config(Path::new("sofi.toml"), text, false)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            parse_config(Path::new("sofi.toml"), text, true).unwrap_err(),
            [Problem::Entry {
                path: "sofi.toml".into(),
                index: 2,
                problem: Box::new(Problem::PrintFeatures { layout: "file" }),
            }]
        );
    }
}
