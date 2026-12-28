//! What `sofi gen` is asked to do: command-line flags and `sofi.toml` entries
//! become [`Job`]s, and a job becomes a [`Codegen`]. Pure: reading files,
//! writing and printing are `generate.rs`.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use DirectoryLayout::{Features, Modules};
use sofi::{Backend, Codegen, Elements, used::UsedMentions};
use sofi_core::{
    codegen::{self, CodegenSettings, Layout},
    validated::{self, NonEmptyVec, Validated},
};

use crate::error::Error;

/// How a directory of `layout` splits its modules; `None` for one file.
const fn directory_layout(layout: Layout) -> Option<DirectoryLayout> {
    match layout {
        Layout::File => None,
        Layout::Modules => Some(Modules),
        Layout::Features => Some(Features),
    }
}

/// One generation: the `sofi gen` flags, or a dependency of the config file
/// resolved to its manifest.
#[derive(Debug)]
pub(crate) struct Inputs {
    /// Paths to custom-elements.json files.
    pub manifests: NonEmptyVec<PathBuf>,
    /// What to generate and where.
    pub settings: CodegenSettings,
    /// The (name, exact version, integrity) of every pinned package, which
    /// stand in for the library's npm lockfile; none for a manifest given
    /// as a flag.
    pub pins: Option<sofi::Pins>,
}

/// Which module directory layout a [`Destination::ModuleDir`] has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DirectoryLayout {
    /// `Codegen::modules`.
    Modules,
    /// `Codegen::features`.
    Features,
}

/// Where a job's modules go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Destination {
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

impl Destination {
    /// Resolves the output path and layout for `count` manifests.
    fn new(output: &Path, layout: Layout, count: usize) -> Validated<Self, Error> {
        let is_file = output.extension().is_some_and(|ext| ext == "rs");
        let name = output.file_name().map(PathBuf::from);
        let root = output.parent().map(Path::to_path_buf).unwrap_or_default();
        let wants_dir = !is_file && layout != Layout::File;
        let problems = [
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
        ]
        .into_iter()
        .flatten();
        let compatible = match NonEmptyVec::try_from_iter(problems) {
            Some(errors) => Err(errors),
            None => Ok(()),
        };
        let unnamed = || Error::NoDirName { output: output.to_path_buf() };
        let destination = match (is_file, directory_layout(layout), name) {
            (true, _, Some(name)) => Ok(Self::File { root, name }),
            (false, None, _) => Ok(Self::FilePerManifest { root: output.to_path_buf() }),
            (false, Some(layout), Some(dir)) => Ok(Self::ModuleDir { root, dir, layout }),
            (true | false, _, None) => Err(NonEmptyVec::from(unnamed())),
        };
        validated::zip(compatible, destination).map(|((), destination)| destination)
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
    placements: NonEmptyVec<Placement>,
    settings: CodegenSettings,
    cache: Option<sofi::Cache>,
    pins: Option<sofi::Pins>,
    used_mentions: Option<Arc<UsedMentions>>,
    bundle_url: Option<String>,
    stylesheet_urls: Vec<String>,
    output: Destination,
}

/// One manifest and its output file or module directory relative to the job root.
#[derive(Debug, Clone)]
struct Placement {
    manifest: PathBuf,
    relative_output: PathBuf,
}

// Only file-per-manifest outputs derive a file name from the manifest's stem.
fn check_stems(output: &Destination, manifests: &NonEmptyVec<PathBuf>) -> Validated<(), Error> {
    if !matches!(output, Destination::FilePerManifest { .. }) {
        return Ok(());
    }
    let unnamed = manifests
        .iter()
        .filter(|manifest| manifest.file_stem().is_some_and(|stem| stem.to_str().is_none()))
        .map(|manifest| Error::NotUtf8Stem { manifest: manifest.clone() });
    match NonEmptyVec::try_from_iter(unnamed) {
        Some(errors) => Err(errors),
        None => Ok(()),
    }
}

impl Job {
    /// Validate the inputs and resolve each placement once, before checking and generating files.
    pub(crate) fn prepare(
        inputs: Inputs,
        module_name: impl Fn(&Path) -> String,
    ) -> Validated<Self, Error> {
        let output = Destination::new(
            &inputs.settings.output,
            inputs.settings.layout,
            inputs.manifests.iter().count(),
        )?;
        check_stems(&output, &inputs.manifests)?;
        let placements = inputs.manifests.map(|manifest| Placement {
            relative_output: output.relative_path(&manifest, &module_name),
            manifest,
        });
        Ok(Self {
            placements,
            settings: inputs.settings,
            cache: None,
            pins: inputs.pins,
            used_mentions: None,
            bundle_url: None,
            stylesheet_urls: Vec::new(),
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

    /// Sets the ordered stylesheet URLs emitted into generated head helpers.
    pub(crate) fn stylesheet_urls(self, stylesheet_urls: Vec<String>) -> Self {
        Self { stylesheet_urls, ..self }
    }

    /// Where the modules go.
    pub(crate) const fn output(&self) -> &Destination {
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
        self.placements.iter().map(|placement| self.plan_manifest(root, placement)).collect()
    }

    fn plan_manifest(&self, root: &Path, placement: &Placement) -> Codegen {
        let path = root.join(&placement.relative_output);
        let manifest = &placement.manifest;
        match self.settings.backend {
            codegen::Backend::Html => self.place::<sofi::Html>(path, manifest),
            codegen::Backend::Maud => self.place::<sofi::maud::Maud>(path, manifest),
            codegen::Backend::Dioxus => self.place::<sofi::dioxus::Dioxus>(path, manifest),
            codegen::Backend::Leptos => self.place::<sofi::leptos::Leptos>(path, manifest),
        }
    }

    /// Selects script entries for vendoring with the HTML backend.
    pub(crate) fn vendor_elements(&self) -> impl Iterator<Item = Elements<sofi::Html>> {
        self.placements
            .iter()
            .map(|placement| sofi::html::Elements::new(&placement.manifest))
            .map(|elements| self.configure(elements))
    }

    /// `elements` with the selection, rename rules and `.d.ts` directory of
    /// the job.
    fn configure<B: Backend + Default>(&self, elements: Elements<B>) -> Elements<B> {
        sofi::build::configured_elements(elements, &self.settings)
            .cache(self.cache.clone())
            .pins(self.pins.clone())
            .used_in(self.used_mentions.clone())
            .bundle_url(self.bundle_url.clone())
            .stylesheet_urls(self.stylesheet_urls.clone())
    }

    fn place<B: Backend + Default + 'static>(&self, path: PathBuf, manifest: &Path) -> Codegen {
        let elements = self.configure(Elements::<B>::new(manifest));
        self.output.place(path, elements)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::ffi::OsStrExt as _;
    use std::{collections::BTreeSet, fmt::Debug};

    use clap::Parser as _;
    use sofi_core::{
        codegen::{self, CodegenSettings, Layout},
        validated::NonEmptyVec,
    };

    use crate::{
        error::Error,
        generate::{
            changes,
            job::{Destination, DirectoryLayout, Inputs, Job},
            read_module_name,
        },
    };

    /// A failure value that is not an `Error`, as text.
    fn debug(failure: impl Debug) -> String {
        format!("{failure:?}")
    }

    const BUTTON: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/button.json");

    fn inputs(manifests: &[&str], output: &str, layout: Layout) -> Inputs {
        Inputs {
            manifests: NonEmptyVec::try_from_iter(manifests.iter().map(Into::into)).unwrap(),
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

    fn prepare(inputs: Inputs) -> Result<Job, Vec<Error>> {
        Job::prepare(inputs, |manifest| crate::generate::module_name(manifest, None))
            .map_err(NonEmptyVec::into_vec)
    }

    const CHOICES: [codegen::Backend; 4] = [
        codegen::Backend::Html,
        codegen::Backend::Maud,
        codegen::Backend::Dioxus,
        codegen::Backend::Leptos,
    ];
    #[rstest::rstest]
    fn backend_names_are_the_cli_values(
        #[values(
            codegen::Backend::Html,
            codegen::Backend::Maud,
            codegen::Backend::Dioxus,
            codegen::Backend::Leptos
        )]
        choice: codegen::Backend,
    ) {
        let cli = crate::Cli::try_parse_from(["sofi", "gen", "--backend", choice.name()]).unwrap();
        assert!(
            matches!(cli.command, crate::Subcommand::Generate(args) if args.backend == Some(choice))
        );
    }

    /// The module the one-file plan of `backend` writes for the button, or
    /// what stops it.
    fn planned_module(backend: codegen::Backend) -> Result<String, String> {
        let base = inputs(&[BUTTON], "out/button.rs", Layout::File);
        let settings = CodegenSettings { backend, ..base.settings };
        let job = prepare(Inputs { settings, ..base }).map_err(debug)?;
        let output = job.plan().output();
        Ok(output
            .map(|output| output.files.into_values().next().unwrap_or_default())
            .unwrap_or_else(|errors| errors.to_string()))
    }

    #[test]
    fn each_choice_plans_its_own_port() {
        let modules: BTreeSet<String> =
            CHOICES.iter().copied().map(planned_module).collect::<Result<_, _>>().unwrap();
        assert_eq!(modules.len(), CHOICES.len(), "one distinct module per port");
        assert!(modules.iter().all(|module| module.contains("SlButton")));
    }

    /// The output of a job writing the button to `output` with `layout`.
    fn destination(output: &str, layout: Layout) -> Result<Destination, String> {
        prepare(inputs(&[BUTTON], output, layout)).map(|job| job.output).map_err(debug)
    }

    #[test]
    fn layout_and_path_determine_where_modules_go() {
        assert_eq!(
            destination("src/a.rs", Layout::File).unwrap(),
            Destination::File { root: "src".into(), name: "a.rs".into() }
        );
        assert_eq!(
            destination("src/gen", Layout::File).unwrap(),
            Destination::FilePerManifest { root: "src/gen".into() }
        );
        assert_eq!(
            destination("src/gen", Layout::Features).unwrap(),
            Destination::ModuleDir {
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
        let problems = prepare(inputs(&[BUTTON, BUTTON], "x.rs", Layout::Modules)).unwrap_err();
        std::assert_matches!(
            problems.as_slice(),
            [Error::FileForMany { count: 2, .. }, Error::LayoutForFile { .. }]
        );
    }

    #[test]
    fn a_package_rename_preserves_the_output_path_checked_for_collisions() {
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
        let changes = changes::plan(&job, job.plan().output().unwrap()).unwrap();
        assert_eq!(changes.write.into_keys().collect::<Vec<_>>(), validated);
    }

    #[cfg(unix)]
    #[test]
    fn a_manifest_stem_that_is_not_utf8_cannot_name_a_file_of_a_directory() {
        let manifest = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"ui-\xffkit.json"));
        let each = Inputs {
            manifests: NonEmptyVec::from(manifest.clone()),
            ..inputs(&[BUTTON], "src/gen", Layout::File)
        };
        assert_eq!(prepare(each).err(), Some(vec![Error::NotUtf8Stem { manifest }]));
    }
}
