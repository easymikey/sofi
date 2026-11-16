//! What `sofi gen` is asked to do: command-line flags and `sofi.toml` entries
//! become [`Job`]s, and a job becomes a [`Codegen`]. Pure: reading files,
//! writing and printing are `commands/generate.rs`.
use std::path::{Path, PathBuf};

use sofi_codegen::{Backend, Codegen, Elements};

use crate::error::Error;

pub(crate) use sofi_core::config::{self, Layout, RenameRule};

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
    /// A `.rs` file, or a directory.
    pub output: PathBuf,
    /// Directory of the `.d.ts` files the manifests' module paths map onto.
    pub types: Option<PathBuf>,
    /// What the generated code plugs into.
    pub backend: config::Backend,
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
    pub pins: Option<Vec<sofi_codegen::Pin>>,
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
        let root = output.parent().map_or_else(PathBuf::new, Path::to_path_buf);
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

    /// `elements`, generated from `manifest`, at the place of this target;
    /// `module` names the file of a manifest in a directory of files.
    fn place<B: Backend + Default + 'static>(
        &self,
        manifest: &Path,
        elements: Elements<B>,
        module: &impl Fn(&Path) -> String,
    ) -> Codegen {
        match self {
            Self::File { name, .. } => Codegen::file(name, elements),
            Self::Each { .. } => Codegen::file(format!("{}.rs", module(manifest)), elements),
            Self::Dir { dir, split: Split::Modules, .. } => Codegen::modules(dir, elements),
            Self::Dir { dir, split: Split::Features, .. } => Codegen::features(dir, elements),
        }
    }
}

/// One generation: which manifests, how they are selected and renamed, and
/// where the modules go.
#[derive(Debug, Clone)]
pub(crate) struct Job {
    manifests: Vec<PathBuf>,
    backend: config::Backend,
    only: Vec<String>,
    except: Vec<String>,
    rename: Vec<RenameRule>,
    types: Option<PathBuf>,
    cache: Option<sofi_codegen::Cache>,
    pins: Option<Vec<sofi_codegen::Pin>>,
    target: Target,
}

impl TryFrom<Entry> for Job {
    type Error = Vec<Error>;

    /// The job of `entry`, or every problem with it together.
    fn try_from(entry: Entry) -> Result<Self, Vec<Error>> {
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
    pub(crate) fn cache(self, cache: Option<sofi_codegen::Cache>) -> Self {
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
        self.manifests
            .iter()
            .map(|manifest| match self.backend {
                config::Backend::Html => self.place::<sofi_codegen::Html>(manifest, &module),
                config::Backend::Maud => self.place::<sofi_maud::Maud>(manifest, &module),
                config::Backend::Dioxus => self.place::<sofi_dioxus::Dioxus>(manifest, &module),
                config::Backend::Leptos => self.place::<sofi_leptos::Leptos>(manifest, &module),
            })
            .collect()
    }

    /// The elements of `manifest` for editors: the settings of the job on
    /// the HTML backend, which every backend shares.
    pub(crate) fn editor_elements(&self, manifest: &Path) -> Elements<sofi_codegen::Html> {
        self.described(sofi_codegen::html::Elements::new(manifest))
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
    ) -> Codegen {
        let elements = self.described(Elements::<B>::new(manifest));
        self.target.place(manifest, elements, module)
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, error::Error, fmt::Debug};

    use clap::ValueEnum as _;
    use sofi_codegen::Backend;

    use super::{Entry, Error as JobError, Job, Layout, Split, Target, config};

    type Outcome = Result<(), Box<dyn Error>>;

    /// A failure value that is not an `Error`, as text.
    fn debug(failure: impl Debug) -> String {
        format!("{failure:?}")
    }

    const BUTTON: &str =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../sofi-codegen/tests/fixtures/button.json");

    fn entry(manifests: &[&str], output: &str, layout: Layout) -> Entry {
        Entry {
            manifests: manifests.iter().map(Into::into).collect(),
            output: output.into(),
            types: None,
            backend: config::Backend::Html,
            layout,
            only: Vec::new(),
            except: Vec::new(),
            rename: Vec::new(),
            pins: None,
        }
    }

    #[test]
    fn port_names_are_the_backend_values() {
        let ports = [
            (config::Backend::Html, <sofi_codegen::Html as Backend>::NAME),
            (config::Backend::Maud, <sofi_maud::Maud as Backend>::NAME),
            (config::Backend::Dioxus, <sofi_dioxus::Dioxus as Backend>::NAME),
            (config::Backend::Leptos, <sofi_leptos::Leptos as Backend>::NAME),
        ];
        assert_eq!(ports.len(), config::Backend::value_variants().len());
        let cli: Vec<String> = ports
            .iter()
            .filter_map(|(choice, _)| choice.to_possible_value())
            .map(|value| value.get_name().to_owned())
            .collect();
        let names: Vec<&str> = ports.iter().map(|(choice, _)| choice.name()).collect();
        let backends: Vec<&str> = ports.iter().map(|&(_, port)| port).collect();
        assert_eq!(cli, backends);
        assert_eq!(names, backends);
    }

    /// The module the one-file plan of `backend` writes for the button, or
    /// what stops it.
    fn planned_module(backend: config::Backend) -> Result<String, String> {
        let job =
            Job::try_from(Entry { backend, ..entry(&[BUTTON], "out/button.rs", Layout::File) })
                .map_err(debug)?;
        let checked = job.plan(|_| "button".to_owned()).check(job.target().root());
        Ok(checked.map_or_else(|errors| errors.to_string(), |effects| new_text(&effects)))
    }

    /// The first new file text among `effects`, or nothing.
    fn new_text(effects: &[sofi_codegen::Effect]) -> String {
        effects
            .iter()
            .filter_map(|effect| serde_json::to_value(effect).ok())
            .find_map(|effect| Some(effect.pointer("/new")?.as_str()?.to_owned()))
            .unwrap_or_default()
    }

    #[test]
    fn each_choice_plans_its_own_port() -> Outcome {
        let modules: BTreeSet<String> = config::Backend::value_variants()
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
