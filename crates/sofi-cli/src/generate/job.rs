//! What `sofi gen` is asked to do: command-line flags and `sofi.toml` entries
//! become [`Job`]s, and a job becomes a [`Codegen`]. Pure: reading files,
//! writing and printing are `generate.rs`.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use sofi::{Backend, Codegen, Elements, used::UsedMentions};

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

    /// The path of one placement relative to this output's root.
    fn relative_path(&self, manifest: &Path, module_name: &impl Fn(&Path) -> String) -> PathBuf {
        match self {
            Self::File { name, .. } => name.clone(),
            Self::FilePerManifest { .. } => PathBuf::from(format!("{}.rs", module_name(manifest))),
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
    placements: Vec<ManifestPlacement>,
    settings: CodegenSettings,
    cache: Option<sofi::Cache>,
    pins: Option<sofi::Pins>,
    used_mentions: Option<Arc<UsedMentions>>,
    bundle_url: Option<String>,
    output: JobOutput,
}

/// One manifest and its output file or module directory relative to the job root.
#[derive(Debug, Clone)]
struct ManifestPlacement {
    manifest: PathBuf,
    relative_output: PathBuf,
}

impl Job {
    /// Validate the inputs and resolve each placement once, before checking and generating files.
    pub(crate) fn prepare(
        inputs: JobInputs,
        module_name: impl Fn(&Path) -> String,
    ) -> Result<Self, Vec<Error>> {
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
        let output = output.filter(|_| problems.is_empty()).ok_or(problems)?;
        let placements = inputs
            .manifests
            .into_iter()
            .map(|manifest| ManifestPlacement {
                relative_output: output.relative_path(&manifest, &module_name),
                manifest,
            })
            .collect();
        Ok(Self {
            placements,
            settings: inputs.settings,
            cache: None,
            pins: inputs.pins,
            used_mentions: None,
            bundle_url: None,
            output,
        })
    }

    /// This job reading dependency types from `cache` instead of the default.
    pub(crate) fn cache(self, cache: Option<sofi::Cache>) -> Self {
        Self { cache, ..self }
    }

    /// Restricts generated elements to components mentioned in `used_mentions`.
    pub(crate) fn used_in(self, used_mentions: Option<Arc<UsedMentions>>) -> Self {
        Self { used_mentions, ..self }
    }

    /// Overrides the generated import map so every component specifier maps to `bundle_url`.
    pub(crate) fn bundle_url(self, bundle_url: Option<String>) -> Self {
        Self { bundle_url, ..self }
    }

    /// Where the modules go.
    pub(crate) const fn output(&self) -> &JobOutput {
        &self.output
    }

    /// The paths the job writes, each a file or a module directory.
    pub(crate) fn output_paths(&self) -> impl Iterator<Item = PathBuf> {
        self.placements.iter().map(|placement| self.output.root().join(&placement.relative_output))
    }

    /// The generation plan relative to the job's output directory.
    pub(crate) fn plan(&self) -> Codegen {
        self.plan_at(Path::new(""))
    }

    /// Places the job under `root` relative to the output directory of the plan.
    pub(crate) fn plan_at(&self, root: &Path) -> Codegen {
        self.placements.iter().map(|placement| self.plan_of(root, placement)).collect()
    }

    fn plan_of(&self, root: &Path, placement: &ManifestPlacement) -> Codegen {
        let path = root.join(&placement.relative_output);
        let manifest = &placement.manifest;
        match self.settings.backend {
            codegen::Backend::Html => self.place::<sofi::Html>(path, manifest),
            codegen::Backend::Maud => self.place::<sofi::maud::Maud>(path, manifest),
            codegen::Backend::Askama => self.place::<sofi::askama::Askama>(path, manifest),
            codegen::Backend::Dioxus => self.place::<sofi::dioxus::Dioxus>(path, manifest),
            codegen::Backend::Leptos => self.place::<sofi::leptos::Leptos>(path, manifest),
        }
    }

    /// The elements for editors, using the job's settings on the HTML backend.
    pub(crate) fn custom_data_elements(&self) -> impl Iterator<Item = Elements<sofi::Html>> {
        self.placements
            .iter()
            .map(|placement| sofi::html::Elements::new(&placement.manifest))
            .map(|elements| self.configure_elements(elements))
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
        let elements = settings.tokens.iter().fold(elements, Elements::tokens_from);
        let elements = settings.import_base.iter().cloned().fold(elements, Elements::import_base);
        let elements =
            self.pins.iter().fold(elements, |elements, pins| elements.pins(pins.clone()));
        let elements = self.used_mentions.iter().cloned().fold(elements, Elements::used_in);
        let elements = self.bundle_url.iter().fold(elements, Elements::bundle_url);
        elements
            .meta(settings.meta)
            .serde(settings.serde)
            .rename(settings.rename.iter().cloned())
            .loader(settings.loader)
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
                meta: false,
                serde: false,
                tokens: Vec::new(),
                used: false,
                import_base: None,
            },
            pins: None,
        }
    }

    fn prepare(inputs: JobInputs) -> Result<Job, Vec<JobError>> {
        Job::prepare(inputs, |manifest| super::super::module_name(manifest, None))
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
        assert_eq!(cli, ["html", "maud", "askama", "dioxus", "leptos"]);
        assert_eq!(names, cli);
    }

    /// The module the one-file plan of `backend` writes for the button, or
    /// what stops it.
    fn planned_module(backend: codegen::Backend) -> Result<String, String> {
        let base = inputs(&[BUTTON], "out/button.rs", Layout::File);
        let settings = CodegenSettings { backend, ..base.settings };
        let job = prepare(JobInputs { settings, ..base }).map_err(debug)?;
        let output = job.plan().output();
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
        assert_eq!(modules.len(), 5, "one distinct module per port");
        assert!(modules.iter().all(|module| module.contains("SlButton")));
    }

    /// The output of a job writing the button to `output` with `layout`.
    fn job_output(output: &str, layout: Layout) -> Result<JobOutput, String> {
        prepare(inputs(&[BUTTON], output, layout)).map(|job| job.output).map_err(debug)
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
        let problems = prepare(JobInputs { ..inputs(&[BUTTON, BUTTON], "x.rs", Layout::Modules) })
            .err()
            .unwrap_or_default();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert_eq!(
            prepare(inputs(&[], "x", Layout::File)).err().unwrap_or_default(),
            [JobError::NoManifests]
        );
    }

    #[test]
    fn a_package_rename_preserves_the_output_path_checked_for_collisions() {
        use crate::generate::{changes, read_module_name};

        let project = tempfile::tempdir().unwrap();
        let manifest = project.path().join("custom-elements.json");
        let package = project.path().join("package.json");
        let output = project.path().join("modules");
        std::fs::copy(BUTTON, &manifest).unwrap();
        std::fs::write(&package, r#"{"name":"@acme/first"}"#).unwrap();
        let job = Job::prepare(
            inputs(&[manifest.to_str().unwrap()], output.to_str().unwrap(), Layout::File),
            read_module_name,
        )
        .unwrap();
        let validated: Vec<_> = job.output_paths().collect();
        assert_eq!(validated, [output.join("first.rs")]);

        std::fs::write(&package, r#"{"name":"@acme/second"}"#).unwrap();
        let changes = changes::plan(&job).unwrap();
        assert_eq!(changes.write.into_keys().collect::<Vec<_>>(), validated);
    }

    #[cfg(unix)]
    #[test]
    fn a_manifest_stem_that_is_not_utf8_cannot_name_a_file_of_a_directory() {
        use std::os::unix::ffi::OsStrExt as _;

        let manifest = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"ui-\xffkit.json"));
        let each =
            JobInputs { manifests: vec![manifest.clone()], ..inputs(&[], "src/gen", Layout::File) };
        assert_eq!(prepare(each).err(), Some(vec![JobError::NotUtf8Stem { manifest }]));
    }
}
