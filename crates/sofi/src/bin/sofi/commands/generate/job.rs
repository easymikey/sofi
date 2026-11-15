//! What `sofi gen` is asked to do: command-line flags and `sofi.toml` entries
//! become [`Job`]s, and a job becomes a [`Plan`]. Pure: reading files,
//! writing and printing are `commands/generate.rs`.
use std::path::{Path, PathBuf};

use sofi_core::{Backend, Elements, Plan};

use crate::dependencies::config_file::Problem;

/// A rename rule written `FROM=TO`, as a command line or config value.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct RenameRule {
    /// The pattern of the tags to rename.
    pub(crate) from: String,
    /// The pattern of the new tags.
    pub(crate) to: String,
}

/// A rename rule written without `=`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{text} is not FROM=TO")]
pub(crate) struct NotARule {
    /// The rule as written.
    text: String,
}

impl std::str::FromStr for RenameRule {
    type Err = NotARule;

    fn from_str(rule: &str) -> Result<Self, NotARule> {
        rule.split_once('=')
            .map(|(from, to)| Self { from: from.to_owned(), to: to.to_owned() })
            .ok_or_else(|| NotARule { text: rule.to_owned() })
    }
}

impl TryFrom<String> for RenameRule {
    type Error = NotARule;

    fn try_from(rule: String) -> Result<Self, NotARule> {
        rule.parse()
    }
}

/// A `sofi_core::Backend` as a command line or config value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum, serde::Deserialize)]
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum, serde::Deserialize)]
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

    /// How a directory of this layout splits its modules; `None` for one file.
    const fn split(self) -> Option<Split> {
        match self {
            Self::File => None,
            Self::Modules => Some(Split::Modules),
            Self::Features => Some(Split::Features),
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
    /// The (name, exact version, integrity) of every pinned package, which
    /// stand in for the library's package-lock.json; none for a manifest given
    /// as a flag.
    pub pins: Option<Vec<sofi_core::Pin>>,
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
            (is_file && count > 1)
                .then(|| Problem::FileForMany { output: output.to_path_buf(), count }),
            (is_file && layout != Layout::File).then(|| Problem::LayoutForFile {
                layout: layout.name(),
                output: output.to_path_buf(),
            }),
            (wants_dir && count > 1).then(|| Problem::LayoutForMany {
                layout: layout.name(),
                output: output.to_path_buf(),
                count,
            }),
            (wants_dir && name.is_none())
                .then(|| Problem::NoDirName { output: output.to_path_buf() }),
        ]
        .into_iter()
        .flatten()
        .collect();
        let target = match (is_file, layout.split(), name) {
            (true, _, Some(name)) => Some(Self::File { root, name }),
            (false, None, _) => Some(Self::Each { root: output.to_path_buf() }),
            (false, Some(split), Some(dir)) => Some(Self::Dir { root, dir, split }),
            (true | false, _, None) => None,
        };
        target.filter(|_| problems.is_empty()).ok_or(problems)
    }

    /// The directory the plan is written to or checked against.
    pub(crate) fn root(&self) -> &Path {
        match self {
            Self::File { root, .. } | Self::Each { root } | Self::Dir { root, .. } => root,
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
            Self::Each { .. } => Plan::file(format!("{}.rs", module(manifest)), elements),
            Self::Dir { dir, split: Split::Modules, .. } => Plan::modules(dir, elements),
            Self::Dir { dir, split: Split::Features, .. } => Plan::features(dir, elements),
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
    cache: Option<sofi_core::Cache>,
    pins: Option<Vec<sofi_core::Pin>>,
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
        // A file of a directory output is named after its manifest's stem.
        let unnamed = entry
            .manifests
            .iter()
            .filter(|_| matches!(target, Some(Target::Each { .. })))
            .filter(|manifest| manifest.file_stem().is_some_and(|stem| stem.to_str().is_none()))
            .map(|manifest| Problem::NotUtf8Stem { manifest: manifest.clone() });
        let problems: Vec<Problem> = entry
            .manifests
            .is_empty()
            .then_some(Problem::NoManifests)
            .into_iter()
            .chain(target_problems)
            .chain(unnamed)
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
    pub(crate) fn cache(self, cache: Option<sofi_core::Cache>) -> Self {
        Self { cache, ..self }
    }

    /// Where the modules go.
    pub(crate) const fn target(&self) -> &Target {
        &self.target
    }

    /// The paths the job writes, each a file or a module directory; `module`
    /// names the file of a manifest in a directory of files.
    pub(crate) fn outputs(&self, module: impl Fn(&Path) -> String) -> Vec<PathBuf> {
        match &self.target {
            Target::File { root, name } => vec![root.join(name)],
            Target::Each { root } => self
                .manifests
                .iter()
                .map(|manifest| root.join(format!("{}.rs", module(manifest))))
                .collect(),
            Target::Dir { root, dir, .. } => vec![root.join(dir)],
        }
    }

    /// Where every manifest of the job lands, as a plan; `module` names the
    /// file of a manifest in a directory of files.
    pub(crate) fn plan(&self, module: impl Fn(&Path) -> String) -> Plan {
        self.manifests
            .iter()
            .map(|manifest| match self.backend {
                BackendChoice::Html => self.place::<sofi_core::Html>(manifest, &module),
                BackendChoice::Maud => self.place::<sofi_maud::Maud>(manifest, &module),
                BackendChoice::Dioxus => self.place::<sofi_dioxus::Dioxus>(manifest, &module),
                BackendChoice::Leptos => self.place::<sofi_leptos::Leptos>(manifest, &module),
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
        let elements =
            self.types.iter().fold(elements.only(&self.only).except(&self.except), Elements::types);
        let elements = self.cache.iter().cloned().fold(elements, Elements::cache);
        let elements =
            self.pins.iter().fold(elements, |elements, pins| elements.pins(pins.clone()));
        self.rename.iter().fold(elements, |elements, rule| elements.rename(&rule.from, &rule.to))
    }

    fn place<B: Backend + Default + 'static>(
        &self,
        manifest: &Path,
        module: &impl Fn(&Path) -> String,
    ) -> Plan {
        let elements = self.described(Elements::<B>::new(manifest));
        self.target.place(manifest, elements, module)
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, error::Error, fmt::Debug};

    use clap::ValueEnum as _;

    use super::{BackendChoice, Entry, Job, Layout, Problem, Split, Target};

    type Outcome = Result<(), Box<dyn Error>>;

    /// A failure value that is not an `Error`, as text.
    fn debug(failure: impl Debug) -> String {
        format!("{failure:?}")
    }

    const BUTTON: &str =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../sofi-core/tests/fixtures/button.json");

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
            .map(|choice| (choice.to_possible_value(), choice.name()))
            .filter_map(|(value, port)| Some((value?.get_name().to_owned(), port)))
            .collect();
        assert_eq!(names.len(), 4);
        assert!(names.iter().all(|(cli, port)| cli == port), "{names:?}");
    }

    /// The module the one-file plan of `backend` writes for the button, or
    /// what stops it.
    fn planned_module(backend: BackendChoice) -> Result<String, String> {
        let job =
            Job::try_from(Entry { backend, ..entry(&[BUTTON], "out/button.rs", Layout::File) })
                .map_err(debug)?;
        let checked = job.plan(|_| "button".to_owned()).check(job.target().root());
        Ok(checked.map_or_else(|errors| errors.to_string(), |effects| new_text(&effects)))
    }

    /// The first new file text among `effects`, or nothing.
    fn new_text(effects: &[sofi_core::Effect]) -> String {
        effects
            .iter()
            .filter_map(|effect| serde_json::to_value(effect).ok())
            .find_map(|effect| Some(effect.pointer("/new")?.as_str()?.to_owned()))
            .unwrap_or_default()
    }

    #[test]
    fn each_choice_plans_its_own_port() -> Outcome {
        let modules: BTreeSet<String> = BackendChoice::value_variants()
            .iter()
            .copied()
            .map(planned_module)
            .collect::<Result<_, _>>()?;
        assert_eq!(modules.len(), 4, "one distinct module per port");
        assert!(modules.iter().all(|module| module.contains("SlButton")));
        Ok(())
    }

    /// The target of a job writing the button to `output` with `layout`.
    fn target(output: &str, layout: Layout) -> Result<Target, String> {
        Job::try_from(entry(&[BUTTON], output, layout)).map(|job| job.target).map_err(debug)
    }

    #[test]
    fn targets_follow_the_output_and_layout() -> Outcome {
        assert_eq!(
            target("src/a.rs", Layout::File)?,
            Target::File { root: "src".into(), name: "a.rs".into() }
        );
        assert_eq!(target("src/gen", Layout::File)?, Target::Each { root: "src/gen".into() });
        assert_eq!(
            target("src/gen", Layout::Features)?,
            Target::Dir { root: "src".into(), dir: "gen".into(), split: Split::Features }
        );
        Ok(())
    }

    #[test]
    fn a_rule_without_an_equals_sign_is_refused_with_its_text() {
        assert_eq!(
            "sl-x".parse::<super::RenameRule>().map_err(|error| error.to_string()),
            Err("sl-x is not FROM=TO".to_owned())
        );
    }

    #[test]
    fn every_problem_of_an_entry_arrives_together() {
        let problems = Job::try_from(Entry { ..entry(&[BUTTON, BUTTON], "x.rs", Layout::Modules) })
            .err()
            .unwrap_or_default();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert_eq!(
            Job::try_from(entry(&[], "x", Layout::File)).err().unwrap_or_default(),
            [Problem::NoManifests]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_manifest_stem_that_is_not_utf8_cannot_name_a_file_of_a_directory() {
        use std::os::unix::ffi::OsStrExt as _;

        let manifest = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"ui-\xffkit.json"));
        let each =
            Entry { manifests: vec![manifest.clone()], ..entry(&[], "src/gen", Layout::File) };
        assert_eq!(Job::try_from(each).err(), Some(vec![Problem::NotUtf8Stem { manifest }]));
    }
}
