//! What `sofi gen` is asked to do: command-line flags and `sofi.toml` entries
//! become [`Job`]s, and a job becomes a [`Codegen`]. Pure: reading files,
//! writing and printing are `generate.rs`.
use std::path::{Path, PathBuf};

use sofi::{Backend, Codegen, Elements};

use crate::error::Error;

pub(crate) use sofi_core::codegen::{self, CodegenSettings, Layout};

/// How a directory of `layout` splits its modules; `None` for one file.
const fn split_of(layout: Layout) -> Option<Split> {
    match layout {
        Layout::File => None,
        Layout::Modules => Some(Split::Modules),
        Layout::Features => Some(Split::Features),
    }
}

/// One generation: the `sofi gen` flags, or a dependency of the config file
/// resolved to its manifest.
#[derive(Debug)]
pub(crate) struct Entry {
    /// Paths to custom-elements.json files.
    pub manifests: Vec<PathBuf>,
    /// What to generate and where.
    pub settings: CodegenSettings,
    /// The (name, exact version, integrity) of every pinned package, which
    /// stand in for the library's npm lockfile; none for a manifest given
    /// as a flag.
    pub pins: Option<sofi::Pins>,
}

/// Which module directory layout a [`Target::Dir`] has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Split {
    /// `Codegen::modules`.
    Modules,
    /// `Codegen::features`.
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
    fn new(output: &Path, layout: Layout, count: usize) -> Result<Self, Vec<Error>> {
        let is_file = output.extension().is_some_and(|ext| ext == "rs");
        let name = output.file_name().map(PathBuf::from);
        let root = output.parent().map(Path::to_path_buf).unwrap_or_default();
        let wants_dir = !is_file && layout != Layout::File;
        let problems: Vec<Error> = [
            (is_file && count > 1)
                .then(|| Error::FileForMany { output: output.to_path_buf(), count }),
            (is_file && layout != Layout::File).then(|| Error::LayoutForFile {
                layout: layout.name(),
                output: output.to_path_buf(),
            }),
            (wants_dir && count > 1).then(|| Error::LayoutForMany {
                layout: layout.name(),
                output: output.to_path_buf(),
                count,
            }),
            (wants_dir && name.is_none())
                .then(|| Error::NoDirName { output: output.to_path_buf() }),
        ]
        .into_iter()
        .flatten()
        .collect();
        let target = match (is_file, split_of(layout), name) {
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

    /// The module path of the placement that writes `file`, which is a path
    /// under [`root`](Self::root): the module directory, or the file itself.
    pub(crate) fn placement_of(&self, file: &Path) -> PathBuf {
        match self {
            Self::Dir { dir, .. } => dir.clone(),
            Self::File { .. } | Self::Each { .. } => file.to_path_buf(),
        }
    }

    /// The path of one placement relative to this target's root.
    fn path(&self, manifest: &Path, module: &impl Fn(&Path) -> String) -> PathBuf {
        match self {
            Self::File { name, .. } => name.clone(),
            Self::Each { .. } => PathBuf::from(format!("{}.rs", module(manifest))),
            Self::Dir { dir, .. } => dir.clone(),
        }
    }

    fn place<B: Backend + Default + 'static>(
        &self,
        path: PathBuf,
        elements: Elements<B>,
    ) -> Codegen {
        match self {
            Self::File { .. } | Self::Each { .. } => Codegen::file(path, elements),
            Self::Dir { split: Split::Modules, .. } => Codegen::modules(path, elements),
            Self::Dir { split: Split::Features, .. } => Codegen::features(path, elements),
        }
    }
}

/// One generation: which manifests, how they are selected and renamed, and
/// where the modules go.
#[derive(Debug, Clone)]
pub(crate) struct Job {
    manifests: Vec<PathBuf>,
    settings: CodegenSettings,
    cache: Option<sofi::Cache>,
    pins: Option<sofi::Pins>,
    target: Target,
}

impl TryFrom<Entry> for Job {
    type Error = Vec<Error>;

    /// The job of `entry`, or every problem with it together.
    fn try_from(entry: Entry) -> Result<Self, Vec<Error>> {
        let (target, target_problems) =
            match Target::new(&entry.settings.output, entry.settings.layout, entry.manifests.len())
            {
                Ok(target) => (Some(target), Vec::new()),
                Err(problems) => (None, problems),
            };
        // A file of a directory output is named after its manifest's stem.
        let unnamed = entry
            .manifests
            .iter()
            .filter(|_| matches!(target, Some(Target::Each { .. })))
            .filter(|manifest| manifest.file_stem().is_some_and(|stem| stem.to_str().is_none()))
            .map(|manifest| Error::NotUtf8Stem { manifest: manifest.clone() });
        let problems: Vec<Error> = entry
            .manifests
            .is_empty()
            .then_some(Error::NoManifests)
            .into_iter()
            .chain(target_problems)
            .chain(unnamed)
            .collect();
        target
            .filter(|_| problems.is_empty())
            .map(|target| Self {
                manifests: entry.manifests,
                settings: entry.settings,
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
    pub(crate) fn cache(self, cache: Option<sofi::Cache>) -> Self {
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
    pub(crate) fn plan(&self, module: impl Fn(&Path) -> String) -> Codegen {
        self.plan_at(Path::new(""), module)
    }

    /// Places the job under `root` relative to the output directory of the plan.
    pub(crate) fn plan_at(&self, root: &Path, module: impl Fn(&Path) -> String) -> Codegen {
        self.manifests
            .iter()
            .map(|manifest| self.plan_of(root.join(self.target.path(manifest, &module)), manifest))
            .collect()
    }

    fn plan_of(&self, path: PathBuf, manifest: &Path) -> Codegen {
        match self.settings.backend {
            codegen::Backend::Html => self.place::<sofi::Html>(path, manifest),
            codegen::Backend::Maud => self.place::<sofi::maud::Maud>(path, manifest),
            codegen::Backend::Dioxus => self.place::<sofi::dioxus::Dioxus>(path, manifest),
            codegen::Backend::Leptos => self.place::<sofi::leptos::Leptos>(path, manifest),
        }
    }

    /// The elements of `manifest` for editors: the settings of the job on
    /// the HTML backend, which every backend shares.
    pub(crate) fn editor_elements(&self, manifest: &Path) -> Elements<sofi::Html> {
        self.described(sofi::html::Elements::new(manifest))
    }

    /// `elements` with the selection, rename rules and `.d.ts` directory of
    /// the job.
    fn described<B: Backend + Default>(&self, elements: Elements<B>) -> Elements<B> {
        let settings = &self.settings;
        let elements = settings.types.iter().fold(
            elements.only(settings.only.iter().cloned()).except(settings.except.iter().cloned()),
            Elements::types,
        );
        let elements = self.cache.iter().cloned().fold(elements, Elements::cache);
        let elements = settings.strip_prefix.iter().fold(elements, Elements::strip_prefix);
        let elements =
            self.pins.iter().fold(elements, |elements, pins| elements.pins(pins.clone()));
        elements.rename(settings.rename.iter().cloned()).loader(settings.loader)
    }

    fn place<B: Backend + Default + 'static>(&self, path: PathBuf, manifest: &Path) -> Codegen {
        let elements = self.described(Elements::<B>::new(manifest));
        self.target.place(path, elements)
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, fmt::Debug};

    use clap::ValueEnum as _;

    use super::{CodegenSettings, Entry, Error as JobError, Job, Layout, Split, Target, codegen};

    /// A failure value that is not an `Error`, as text.
    fn debug(failure: impl Debug) -> String {
        format!("{failure:?}")
    }

    const BUTTON: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/button.json");

    fn entry(manifests: &[&str], output: &str, layout: Layout) -> Entry {
        Entry {
            manifests: manifests.iter().map(Into::into).collect(),
            settings: CodegenSettings {
                output: output.into(),
                types: None,
                backend: codegen::Backend::Html,
                loader: codegen::Loader::ImportMap,
                layout,
                only: Vec::new(),
                except: Vec::new(),
                rename: Vec::new(),
                strip_prefix: None,
            },
            pins: None,
        }
    }

    #[test]
    fn backend_names_are_the_cli_values() {
        let choices = codegen::Backend::value_variants();
        let cli: Vec<String> = choices
            .iter()
            .filter_map(clap::ValueEnum::to_possible_value)
            .map(|value| value.get_name().to_owned())
            .collect();
        let names: Vec<&str> = choices.iter().map(|choice| choice.name()).collect();
        assert_eq!(cli, ["html", "maud", "dioxus", "leptos"]);
        assert_eq!(names, cli);
    }

    /// The module the one-file plan of `backend` writes for the button, or
    /// what stops it.
    fn planned_module(backend: codegen::Backend) -> Result<String, String> {
        let base = entry(&[BUTTON], "out/button.rs", Layout::File);
        let settings = CodegenSettings { backend, ..base.settings };
        let job = Job::try_from(Entry { settings, ..base }).map_err(debug)?;
        let output = job.plan(|_| "button".to_owned()).output();
        Ok(output
            .map(|output| output.files.into_values().next().unwrap_or_default())
            .unwrap_or_else(|errors| errors.to_string()))
    }

    #[test]
    fn each_choice_plans_its_own_port() {
        let modules: BTreeSet<String> = codegen::Backend::value_variants()
            .iter()
            .copied()
            .map(planned_module)
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(modules.len(), 4, "one distinct module per port");
        assert!(modules.iter().all(|module| module.contains("SlButton")));
    }

    /// The target of a job writing the button to `output` with `layout`.
    fn target(output: &str, layout: Layout) -> Result<Target, String> {
        Job::try_from(entry(&[BUTTON], output, layout)).map(|job| job.target).map_err(debug)
    }

    #[test]
    fn targets_follow_the_output_and_layout() {
        assert_eq!(
            target("src/a.rs", Layout::File).unwrap(),
            Target::File { root: "src".into(), name: "a.rs".into() }
        );
        assert_eq!(
            target("src/gen", Layout::File).unwrap(),
            Target::Each { root: "src/gen".into() }
        );
        assert_eq!(
            target("src/gen", Layout::Features).unwrap(),
            Target::Dir { root: "src".into(), dir: "gen".into(), split: Split::Features }
        );
    }

    #[test]
    fn a_rule_without_an_equals_sign_is_refused_with_its_text() {
        assert_eq!(
            "sl-x".parse::<codegen::RenameRule>().map_err(|error| error.to_string()),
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
            [JobError::NoManifests]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_manifest_stem_that_is_not_utf8_cannot_name_a_file_of_a_directory() {
        use std::os::unix::ffi::OsStrExt as _;

        let manifest = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"ui-\xffkit.json"));
        let each =
            Entry { manifests: vec![manifest.clone()], ..entry(&[], "src/gen", Layout::File) };
        assert_eq!(Job::try_from(each).err(), Some(vec![JobError::NotUtf8Stem { manifest }]));
    }
}
