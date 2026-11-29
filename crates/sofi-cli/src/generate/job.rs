//! What `sofi gen` is asked to do: command-line flags and `sofi.toml` entries
//! become [`Job`]s, and a job becomes a [`Codegen`]. Pure: reading files,
//! writing and printing are `generate.rs`.
use std::path::{Path, PathBuf};

use sofi::{Backend, Codegen, Elements};

use crate::error::Error;

pub(crate) use sofi_core::codegen::{self, CodegenSettings, Layout};

/// How a directory of `layout` splits its modules; `None` for one file.
const fn directory_layout(layout: Layout) -> Option<DirectoryLayout> {
    match layout {
        Layout::File => None,
        Layout::Modules => Some(DirectoryLayout::Modules),
        Layout::Features => Some(DirectoryLayout::Features),
    }
}

/// One generation: the `sofi gen` flags, or a dependency of the config file
/// resolved to its manifest.
#[derive(Debug)]
pub(crate) struct JobInputs {
    /// Paths to custom-elements.json files.
    pub manifests: Vec<PathBuf>,
    /// What to generate and where.
    pub settings: CodegenSettings,
    /// The (name, exact version, integrity) of every pinned package, which
    /// stand in for the library's npm lockfile; none for a manifest given
    /// as a flag.
    pub pins: Option<sofi::Pins>,
}

/// Which module directory layout a [`JobOutput::ModuleDir`] has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DirectoryLayout {
    /// `Codegen::modules`.
    Modules,
    /// `Codegen::features`.
    Features,
}

/// Where a job's modules go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JobOutput {
    /// One file `name` under `root`.
    File {
        /// The directory of the file.
        root: PathBuf,
        /// The file name.
        name: PathBuf,
    },
    /// A file per manifest in the directory `root`, named after its package.
    FilePerManifest {
        /// The output directory.
        root: PathBuf,
    },
    /// The module directory `dir` under `root`.
    ModuleDir {
        /// The parent of the module directory.
        root: PathBuf,
        /// The module directory's name.
        dir: PathBuf,
        /// What it holds.
        layout: DirectoryLayout,
    },
}

impl JobOutput {
    /// Resolves the output path and layout for `count` manifests.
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
        let output = match (is_file, directory_layout(layout), name) {
            (true, _, Some(name)) => Some(Self::File { root, name }),
            (false, None, _) => Some(Self::FilePerManifest { root: output.to_path_buf() }),
            (false, Some(layout), Some(dir)) => Some(Self::ModuleDir { root, dir, layout }),
            (true | false, _, None) => None,
        };
        output.filter(|_| problems.is_empty()).ok_or(problems)
    }

    /// The directory the plan is written to or checked against.
    pub(crate) fn root(&self) -> &Path {
        match self {
            Self::File { root, .. }
            | Self::FilePerManifest { root }
            | Self::ModuleDir { root, .. } => root,
        }
    }

    /// The module path of the placement that writes `file`, which is a path
    /// under [`root`](Self::root): the module directory, or the file itself.
    pub(crate) fn placement_of(&self, file: &Path) -> PathBuf {
        match self {
            Self::ModuleDir { dir, .. } => dir.clone(),
            Self::File { .. } | Self::FilePerManifest { .. } => file.to_path_buf(),
        }
    }

    /// The path of one placement relative to this output's root.
    fn path(&self, manifest: &Path, module: &impl Fn(&Path) -> String) -> PathBuf {
        match self {
            Self::File { name, .. } => name.clone(),
            Self::FilePerManifest { .. } => PathBuf::from(format!("{}.rs", module(manifest))),
            Self::ModuleDir { dir, .. } => dir.clone(),
        }
    }

    fn place<B: Backend + Default + 'static>(
        &self,
        path: PathBuf,
        elements: Elements<B>,
    ) -> Codegen {
        use DirectoryLayout::{Features, Modules};
        match self {
            Self::File { .. } | Self::FilePerManifest { .. } => Codegen::file(path, elements),
            Self::ModuleDir { layout: Modules, .. } => Codegen::modules(path, elements),
            Self::ModuleDir { layout: Features, .. } => Codegen::features(path, elements),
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
    output: JobOutput,
}

impl TryFrom<JobInputs> for Job {
    type Error = Vec<Error>;

    /// The job for `inputs`, or every problem with it together.
    fn try_from(inputs: JobInputs) -> Result<Self, Vec<Error>> {
        let (output, output_problems) = match JobOutput::new(
            &inputs.settings.output,
            inputs.settings.layout,
            inputs.manifests.len(),
        ) {
            Ok(output) => (Some(output), Vec::new()),
            Err(problems) => (None, problems),
        };
        // A file of a directory output is named after its manifest's stem.
        let unnamed = inputs
            .manifests
            .iter()
            .filter(|_| matches!(output, Some(JobOutput::FilePerManifest { .. })))
            .filter(|manifest| manifest.file_stem().is_some_and(|stem| stem.to_str().is_none()))
            .map(|manifest| Error::NotUtf8Stem { manifest: manifest.clone() });
        let problems: Vec<Error> = inputs
            .manifests
            .is_empty()
            .then_some(Error::NoManifests)
            .into_iter()
            .chain(output_problems)
            .chain(unnamed)
            .collect();
        output
            .filter(|_| problems.is_empty())
            .map(|output| Self {
                manifests: inputs.manifests,
                settings: inputs.settings,
                cache: None,
                pins: inputs.pins,
                output,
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
    pub(crate) const fn output(&self) -> &JobOutput {
        &self.output
    }

    /// The paths the job writes, each a file or a module directory; `module`
    /// names the file of a manifest in a directory of files.
    pub(crate) fn output_paths(&self, module: impl Fn(&Path) -> String) -> Vec<PathBuf> {
        match &self.output {
            JobOutput::File { root, name } => vec![root.join(name)],
            JobOutput::FilePerManifest { root } => self
                .manifests
                .iter()
                .map(|manifest| root.join(format!("{}.rs", module(manifest))))
                .collect(),
            JobOutput::ModuleDir { root, dir, .. } => vec![root.join(dir)],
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
            .map(|manifest| self.plan_of(root.join(self.output.path(manifest, &module)), manifest))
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
    pub(crate) fn custom_data_elements(&self, manifest: &Path) -> Elements<sofi::Html> {
        self.configure_elements(sofi::html::Elements::new(manifest))
    }

    /// `elements` with the selection, rename rules and `.d.ts` directory of
    /// the job.
    fn configure_elements<B: Backend + Default>(&self, elements: Elements<B>) -> Elements<B> {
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
        let elements = self.configure_elements(Elements::<B>::new(manifest));
        self.output.place(path, elements)
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, fmt::Debug};

    use clap::ValueEnum as _;

    use super::{
        CodegenSettings, DirectoryLayout, Error as JobError, Job, JobInputs, JobOutput, Layout,
        codegen,
    };

    /// A failure value that is not an `Error`, as text.
    fn debug(failure: impl Debug) -> String {
        format!("{failure:?}")
    }

    const BUTTON: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/button.json");

    fn inputs(manifests: &[&str], output: &str, layout: Layout) -> JobInputs {
        JobInputs {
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
        let base = inputs(&[BUTTON], "out/button.rs", Layout::File);
        let settings = CodegenSettings { backend, ..base.settings };
        let job = Job::try_from(JobInputs { settings, ..base }).map_err(debug)?;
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

    /// The output of a job writing the button to `output` with `layout`.
    fn job_output(output: &str, layout: Layout) -> Result<JobOutput, String> {
        Job::try_from(inputs(&[BUTTON], output, layout)).map(|job| job.output).map_err(debug)
    }

    #[test]
    fn layout_and_path_determine_where_modules_go() {
        assert_eq!(
            job_output("src/a.rs", Layout::File).unwrap(),
            JobOutput::File { root: "src".into(), name: "a.rs".into() }
        );
        assert_eq!(
            job_output("src/gen", Layout::File).unwrap(),
            JobOutput::FilePerManifest { root: "src/gen".into() }
        );
        assert_eq!(
            job_output("src/gen", Layout::Features).unwrap(),
            JobOutput::ModuleDir {
                root: "src".into(),
                dir: "gen".into(),
                layout: DirectoryLayout::Features
            }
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
    fn every_problem_in_the_job_inputs_arrives_together() {
        let problems =
            Job::try_from(JobInputs { ..inputs(&[BUTTON, BUTTON], "x.rs", Layout::Modules) })
                .err()
                .unwrap_or_default();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert_eq!(
            Job::try_from(inputs(&[], "x", Layout::File)).err().unwrap_or_default(),
            [JobError::NoManifests]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_manifest_stem_that_is_not_utf8_cannot_name_a_file_of_a_directory() {
        use std::os::unix::ffi::OsStrExt as _;

        let manifest = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"ui-\xffkit.json"));
        let each =
            JobInputs { manifests: vec![manifest.clone()], ..inputs(&[], "src/gen", Layout::File) };
        assert_eq!(Job::try_from(each).err(), Some(vec![JobError::NotUtf8Stem { manifest }]));
    }
}
