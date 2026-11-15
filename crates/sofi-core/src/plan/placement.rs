//! Where generated modules go: a [`Plan`] says which [`Elements`] land at
//! which path under an output root it does not know, and `run`, `write_to`
//! and `check` interpret it. Everything here is pure except the calls into
//! `files::write` (writes), `files::read` and `packages` (reads) and
//! `build_script` (`run`).
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    iter::once,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use proc_macro2::Ident;
use serde::Serialize;

use crate::{
    Backend, Diagnostic, Elements, Error, Errors, Generated, PlacementProblem,
    codegen::{self, GENERATED_HEADER, Gating, Link},
    error::{all, both},
    files::write,
    model,
};

/// Where the modules of several [`Elements`] go, relative to an output root
/// that the interpreters choose: [`run`](Self::run) takes `OUT_DIR`,
/// [`write_to`](Self::write_to) and [`check`](Self::check) take a directory.
///
/// A plan is a value: building it reads nothing, and plans combine with
/// [`FromIterator`] and `From<[Plan; N]>`, so combining is associative and
/// total. The interpreters check the placements, generate every one, and only
/// when nothing failed compare with the target and write.
///
/// ```no_run
/// use sofi_core::{Plan, html::Elements};
///
/// fn main() -> Result<(), sofi_core::Errors> {
///     Plan::from([
///         Plan::file("shoelace.rs", Elements::new("a/custom-elements.json")),
///         Plan::modules("material", Elements::new("b/custom-elements.json")),
///     ])
///     .run()
/// }
/// ```
///
/// A plan is made of placements; its fields are private:
///
/// ```compile_fail
/// let plan = sofi_core::Plan { placements: Vec::new() };
/// ```
///
/// Only a plan writes or prints; an `Elements` description cannot:
///
/// ```compile_fail
/// sofi_core::html::Elements::new("x.json").run();
/// ```
#[derive(Debug, Clone, Default)]
#[must_use]
pub struct Plan {
    placements: Vec<Placement>,
}

/// One description at one relative path.
#[derive(Debug, Clone)]
struct Placement {
    path: PathBuf,
    shape: Layout,
    elements: Arc<dyn Describe>,
}

/// What the path of a placement names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// One file.
    File,
    /// A directory with `mod.rs` and a file per element.
    Modules,
    /// As `Modules`, each element module behind its feature.
    Features,
}

/// A description of one generation, whatever its backend: what lets a plan
/// mix backends.
trait Describe: fmt::Debug + Send + Sync {
    fn manifest_path(&self) -> &Path;
    fn produce(&self) -> Result<Generated, Errors>;
}

impl<B: Backend + Default + 'static> Describe for Elements<B> {
    fn manifest_path(&self) -> &Path {
        &self.manifest
    }

    fn produce(&self) -> Result<Generated, Errors> {
        self.generate()
    }
}

impl Plan {
    /// The module of `elements` as one file at `path`.
    pub fn file<B: Backend + Default + 'static>(
        path: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(path.into(), Layout::File, elements)
    }

    /// The module of `elements` as the directory `dir`: `mod.rs` for what
    /// several elements share and a file per element holding its struct and
    /// the types only it uses.
    pub fn modules<B: Backend + Default + 'static>(
        dir: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(dir.into(), Layout::Modules, elements)
    }

    /// As [`modules`](Self::modules), each element module behind the cargo
    /// feature named after its tag; the `[features]` table of a crate that
    /// includes it comes back as an [`Effect::Features`].
    pub fn features<B: Backend + Default + 'static>(
        dir: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(dir.into(), Layout::Features, elements)
    }

    fn placed<B: Backend + Default + 'static>(
        path: PathBuf,
        shape: Layout,
        elements: Elements<B>,
    ) -> Self {
        Self { placements: vec![Placement { path, shape, elements: Arc::new(elements) }] }
    }

    /// For a build script: writes the plan into `OUT_DIR` and tells cargo
    /// what to watch. Prints `cargo::rerun-if-changed=` for every manifest,
    /// also of a placement that failed, so cargo runs the script again once
    /// the manifest is fixed, and for the package.json and `.d.ts` files that
    /// were read; then, when nothing failed, `cargo::warning=` for every
    /// diagnostic.
    ///
    /// # Errors
    ///
    /// As [`write_to`](Self::write_to), and [`Error::OutDir`] when `OUT_DIR`
    /// is not set, as outside a build script, together with the rest.
    pub fn run(&self) -> Result<(), Errors> {
        super::build_script::run_in(
            self,
            crate::files::read::out_dir(),
            &mut std::io::stdout().lock(),
        )
    }

    /// Writes into `root` the files that differ from what is there, removes
    /// the stale files of module directories and returns what it did. Nothing
    /// is written when any placement or generation fails. Files that do not
    /// change are not touched, so their modification times stay.
    ///
    /// # Errors
    ///
    /// Every bad placement and every failed generation together, a file or
    /// directory of `root` that cannot be read, a file that cannot be written
    /// or removed.
    pub fn write_to(&self, root: impl AsRef<Path>) -> Result<Vec<Effect>, Errors> {
        let effects = self.effects_at(root.as_ref())?;
        write::apply(&effects)?;
        Ok(effects)
    }

    /// What [`write_to`](Self::write_to) would do, with nothing written: on
    /// an unchanged `root` the same effects, and after `write_to` no
    /// [`Effect::Write`] and no [`Effect::Remove`].
    ///
    /// # Errors
    ///
    /// As [`write_to`](Self::write_to), but for writing.
    pub fn check(&self, root: impl AsRef<Path>) -> Result<Vec<Effect>, Errors> {
        self.effects_at(root.as_ref())
    }

    fn effects_at(&self, root: &Path) -> Result<Vec<Effect>, Errors> {
        self.stage(|_| Link::Mod).resolve(Ok(root))
    }

    /// Checks the placements and generates every one, whatever else failed;
    /// `link` says how `mod.rs` reaches the files of a module directory, given
    /// the directory.
    pub(crate) fn stage(&self, link: fn(&str) -> Link<'_>) -> Staged {
        Staged {
            manifests: self
                .placements
                .iter()
                .map(|placement| placement.elements.manifest_path().to_path_buf())
                .collect(),
            placement: placement_errors(&self.placements),
            placed: self.placements.iter().map(|placement| placement.place_named(link)).collect(),
        }
    }
}

impl FromIterator<Plan> for Plan {
    fn from_iter<I: IntoIterator<Item = Self>>(iter: I) -> Self {
        Self { placements: iter.into_iter().flat_map(|plan| plan.placements).collect() }
    }
}

impl<const N: usize> From<[Plan; N]> for Plan {
    fn from(plans: [Plan; N]) -> Self {
        plans.into_iter().collect()
    }
}

/// A file a run read, named without the paths of the machine it ran on.
///
/// # Examples
///
/// ```
/// let lit = sofi_core::Input::Cached { name: "lit".to_owned(), version: "3.3.1".to_owned() };
/// # let _ = lit;
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "from", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Input {
    /// A file of the project: the manifest as given, any other file relative
    /// to the manifest's directory as the manifest's path was given.
    Project {
        /// The file.
        path: PathBuf,
    },
    /// A file of a package in the [`Cache`](crate::Cache), which does not
    /// change under one name and version.
    Cached {
        /// The package name.
        name: String,
        /// The exact version.
        version: String,
    },
}

/// A record of one effect done or due.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Effect {
    /// A file the run read: a manifest, its package.json, a `.d.ts` file,
    /// the lock or a cached package.json, each once. A watcher reruns when a
    /// file of the project changes. Reported by every successful run; a run
    /// that fails reports only its errors.
    Input {
        /// The file.
        file: Input,
    },
    /// A file that is created or changed; by `check`, that would be.
    Write {
        /// The file, under the output root.
        path: PathBuf,
        /// What it held; `None` when it did not exist.
        old: Option<String>,
        /// What it holds now.
        new: String,
    },
    /// A stale file of a module directory: generated by sofi earlier, no
    /// longer part of the module.
    Remove {
        /// The file.
        path: PathBuf,
        /// What it held.
        old: String,
    },
    /// A `.rs` file in a module directory that sofi did not generate, left
    /// alone.
    Keep {
        /// The file.
        path: PathBuf,
    },
    /// Something the person running sofi should hear about.
    Warn {
        /// The manifest the diagnostic is about, as given.
        manifest: PathBuf,
        /// What happened.
        diagnostic: Diagnostic,
    },
    /// The `[features]` table for the Cargo.toml of a crate that includes a
    /// [`Plan::features`] directory.
    Features {
        /// The module directory under the output root.
        dir: PathBuf,
        /// The table.
        table: FeatureTable,
    },
}

impl Effect {
    /// Whether the effect changes the target: a [`Write`](Self::Write) or a
    /// [`Remove`](Self::Remove). After [`Plan::write_to`], [`Plan::check`]
    /// returns no such effect.
    #[must_use]
    pub const fn changes_disk(&self) -> bool {
        matches!(self, Self::Write { .. } | Self::Remove { .. })
    }
}

/// The `[features]` table for the Cargo.toml of a crate that includes a
/// [`Plan::features`] module: each feature with the features it enables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FeatureTable(pub(crate) Vec<(String, Vec<String>)>);

impl fmt::Display for FeatureTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[features]")?;
        self.0.iter().try_for_each(|(feature, needs)| write_feature(f, feature, needs))
    }
}

/// The line of `feature` with the features it `needs`.
fn write_feature(f: &mut fmt::Formatter<'_>, feature: &str, needs: &[String]) -> fmt::Result {
    let needs = needs.iter().map(|need| format!("{need:?}")).collect::<Vec<_>>().join(", ");
    write!(f, "\n{feature:?} = [{needs}]")
}

/// Every placement of a plan after checking and generation.
pub(crate) struct Staged {
    /// The manifest of every placement, generated or not.
    pub(crate) manifests: Vec<PathBuf>,
    placement: Vec<Error>,
    placed: Vec<Result<Placed, Errors>>,
}

impl Staged {
    /// The effects that bring the target under `root` to what the placements
    /// say, or every error together: of the placements, of generation, of
    /// `root` itself, of reading the target, and a file that exists without
    /// the generated header, which nothing overwrites.
    pub(crate) fn resolve(
        self,
        root: Result<impl AsRef<Path>, Error>,
    ) -> Result<Vec<Effect>, Errors> {
        let (placed, failed): (Vec<_>, Vec<_>) = self.placed.into_iter().partition(Result::is_ok);
        // A bad path is reported above; the target is not read under it.
        let placed: Vec<Placed> = placed
            .into_iter()
            .flatten()
            .filter(|placed| path_problem(&placed.path).is_none())
            .collect();
        let earlier = both(Errors::check(self.placement), all(failed));
        let target =
            root.map_err(Errors::from).and_then(|root| target_effects(root.as_ref(), &placed));
        both(earlier, target).map(|(_, effects)| effects)
    }
}

/// One placement after generation: the files it writes, relative to the
/// output root.
pub(crate) struct Placed {
    manifest: PathBuf,
    path: PathBuf,
    files: Files,
    generated: Generated,
}

/// The files of a placement by its layout: only a feature layout has a table.
enum Files {
    /// The text of the single file at the placement's path.
    One(String),
    /// A module directory.
    Modules(Vec<(PathBuf, String)>),
    /// A module directory behind features, with the table that names them.
    Featured { files: Vec<(PathBuf, String)>, table: FeatureTable },
}

impl Placement {
    /// [`place`](Self::place), each error naming the manifest.
    fn place_named(&self, link: fn(&str) -> Link<'_>) -> Result<Placed, Errors> {
        let manifest = self.elements.manifest_path();
        self.place(link).map_err(|errors| errors.map(|error| in_manifest(error, manifest)))
    }

    fn place(&self, link: fn(&str) -> Link<'_>) -> Result<Placed, Errors> {
        let generated = self.elements.produce()?;
        let dir = slashed(&self.path);
        let link = link(&dir);
        let path = &self.path;
        let files = match self.shape {
            Layout::File => Files::One(generated.to_string()),
            Layout::Modules => Files::Modules(generated.modules(path, Gating::Ungated, link)?),
            Layout::Features => Files::Featured {
                files: generated.modules(path, Gating::PerFeature, link)?,
                table: generated.feature_table()?,
            },
        };
        Ok(Placed {
            manifest: self.elements.manifest_path().to_path_buf(),
            path: self.path.clone(),
            files,
            generated,
        })
    }
}

/// `error` naming `manifest`; a read or JSON error names its file already.
fn in_manifest(error: Error, manifest: &Path) -> Error {
    if matches!(error, Error::Json { .. } | Error::Read { .. }) {
        error
    } else {
        Error::In { manifest: manifest.to_path_buf(), error: Box::new(error) }
    }
}

impl Placed {
    /// The module directory under `root`; none for a single file.
    pub(crate) fn dir(&self, root: &Path) -> Option<PathBuf> {
        match self.files {
            Files::One(_) => None,
            Files::Modules(_) | Files::Featured { .. } => Some(root.join(&self.path)),
        }
    }

    /// Every file this placement writes with its text, relative to the root.
    fn files(&self) -> impl Iterator<Item = (&Path, &str)> {
        let (one, many) = match &self.files {
            Files::One(text) => (Some((self.path.as_path(), text.as_str())), &[][..]),
            Files::Modules(files) | Files::Featured { files, .. } => (None, files.as_slice()),
        };
        one.into_iter().chain(many.iter().map(|(path, text)| (path.as_path(), text.as_str())))
    }

    /// The feature table, for a feature layout only.
    const fn table(&self) -> Option<&FeatureTable> {
        match &self.files {
            Files::Featured { table, .. } => Some(table),
            Files::One(_) | Files::Modules(_) => None,
        }
    }

    /// The files this placement writes, under `root`.
    pub(crate) fn paths<'p>(&'p self, root: &'p Path) -> impl Iterator<Item = PathBuf> + 'p {
        self.files().map(|(path, _)| root.join(path))
    }

    /// The files generation read besides the manifest: the package.json, the
    /// `.d.ts` files, the lock and the cached package.json files.
    fn read(&self) -> impl Iterator<Item = Input> {
        self.generated
            .parts
            .package_json
            .iter()
            .map(|path| Input::Project { path: path.clone() })
            .chain(self.generated.read_files.iter().cloned())
    }

    fn effects(&self, root: &Path, disk: &OnDisk) -> Vec<Effect> {
        let warnings = self.generated.diagnostics().map(|diagnostic| Effect::Warn {
            manifest: self.manifest.clone(),
            diagnostic: diagnostic.clone(),
        });
        let writes = self.files().filter_map(|(path, new)| write_of(root.join(path), new, disk));
        let features = self
            .table()
            .map(|table| Effect::Features { dir: root.join(&self.path), table: table.clone() });
        warnings.chain(writes).chain(self.leftovers(root, disk)).chain(features).collect()
    }

    /// The `.rs` files in the module directory that no file of the placement
    /// replaces: removed when sofi generated them, else kept.
    fn leftovers(&self, root: &Path, disk: &OnDisk) -> Vec<Effect> {
        let written: BTreeSet<PathBuf> = self.paths(root).collect();
        self.dir(root).map_or_else(Vec::new, |dir| leftovers_in(&dir, &written, disk))
    }
}

/// The write of `new` to `path`, unless the file holds it already.
fn write_of(path: PathBuf, new: &str, disk: &OnDisk) -> Option<Effect> {
    let old = disk.0.get(&path);
    (old.map(String::as_str) != Some(new)).then(|| Effect::Write {
        old: old.cloned(),
        new: new.to_owned(),
        path,
    })
}

/// The `.rs` files in `dir` that are not `written`.
fn leftovers_in(dir: &Path, written: &BTreeSet<PathBuf>, disk: &OnDisk) -> Vec<Effect> {
    disk.0
        .iter()
        .filter(|(path, _)| {
            path.parent() == Some(dir)
                && path.extension().is_some_and(|ext| ext == "rs")
                && !written.contains(*path)
        })
        .map(leftover)
        .collect()
}

/// A leftover file removed when sofi generated it, else kept.
fn leftover((path, old): (&PathBuf, &String)) -> Effect {
    if old.starts_with(GENERATED_HEADER) {
        Effect::Remove { path: path.clone(), old: old.clone() }
    } else {
        Effect::Keep { path: path.clone() }
    }
}

/// What the target held before any effect: the text of every file a
/// placement writes and of every `.rs` file in a module directory, by path
/// under the output root. A file that is not here did not exist.
pub(crate) struct OnDisk(pub(crate) BTreeMap<PathBuf, String>);

impl FromIterator<(PathBuf, String)> for OnDisk {
    fn from_iter<I: IntoIterator<Item = (PathBuf, String)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

/// The effects that bring the target `disk` to the state `placed` describes:
/// first the files read, each once, then placement by placement warnings,
/// writes of the files that differ, stale and kept files of module
/// directories, the feature table.
pub(crate) fn effects(root: &Path, placed: &[Placed], disk: &OnDisk) -> Vec<Effect> {
    let inputs: BTreeSet<Input> = placed
        .iter()
        .flat_map(|placed| {
            once(Input::Project { path: placed.manifest.clone() }).chain(placed.read())
        })
        .collect();
    inputs
        .into_iter()
        .map(|file| Effect::Input { file })
        .chain(placed.iter().flat_map(|placed| placed.effects(root, disk)))
        .collect()
}

/// [`effects`] against the target as it is now.
///
/// A file a placement writes that exists without the generated header is an
/// error, so nothing overwrites a hand-written file.
fn target_effects(root: &Path, placed: &[Placed]) -> Result<Vec<Effect>, Errors> {
    let disk = write::read_target(root, placed)?;
    let foreign = placed.iter().flat_map(|placed| not_generated(root, placed, &disk)).collect();
    Errors::check(foreign).map(|()| effects(root, placed, &disk))
}

/// Every bad path of the placements, and every placement that overlaps an
/// earlier one.
fn placement_errors(placements: &[Placement]) -> Vec<Error> {
    let checked: Vec<Checked<'_>> = placements
        .iter()
        .map(|placement| Checked {
            path: &placement.path,
            key: normal(&placement.path),
            problem: path_problem(&placement.path),
        })
        .collect();
    checked.iter().enumerate().flat_map(|(at, one)| errors_of(one, &checked, at)).collect()
}

/// A placement's path as given, its normal form and its problem.
struct Checked<'a> {
    path: &'a Path,
    key: PathBuf,
    problem: Option<PlacementProblem>,
}

/// The errors of the placement `checked` lists at `at`: its bad path, and
/// every earlier placement it overlaps.
fn errors_of(one: &Checked<'_>, checked: &[Checked<'_>], at: usize) -> Vec<Error> {
    let own = one
        .problem
        .iter()
        .map(|problem| Error::Placement { path: one.path.to_path_buf(), problem: problem.clone() });
    let overlaps = checked
        .iter()
        .take(at)
        .filter(|other| {
            one.problem.is_none()
                && other.problem.is_none()
                && (one.key.starts_with(&other.key) || other.key.starts_with(&one.key))
        })
        .map(|other| Error::Placement {
            path: one.path.to_path_buf(),
            problem: PlacementProblem::Overlaps(other.path.to_path_buf()),
        });
    own.chain(overlaps).collect()
}

/// A placement error for every file of `placed` under `root` that exists
/// without the generated header.
fn not_generated(root: &Path, placed: &Placed, disk: &OnDisk) -> Vec<Error> {
    placed
        .paths(root)
        .filter(|path| disk.0.get(path).is_some_and(|old| !old.starts_with(GENERATED_HEADER)))
        .map(|path| Error::Placement {
            path: placed.path.clone(),
            problem: PlacementProblem::NotGenerated(path),
        })
        .collect()
}

/// What keeps `path` from being relative to an output root with only normal
/// components.
fn path_problem(path: &Path) -> Option<PlacementProblem> {
    path.components()
        .find_map(|component| match component {
            Component::RootDir | Component::Prefix(_) => Some(PlacementProblem::Absolute),
            Component::ParentDir => Some(PlacementProblem::Parent),
            Component::Normal(name) => name.to_str().is_none().then_some(PlacementProblem::NotUtf8),
            Component::CurDir => None,
        })
        .or_else(|| {
            path.components()
                .all(|component| component == Component::CurDir)
                .then_some(PlacementProblem::Empty)
        })
}

/// The components of `path` joined by `/`, without its `.` components.
fn slashed(path: &Path) -> String {
    normal(path)
        .components()
        // A non-UTF-8 component was already rejected by `path_problem`.
        .filter_map(|component| component.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/")
}

/// `path` without its `.` components.
fn normal(path: &Path) -> PathBuf {
    path.components().filter(|component| matches!(component, Component::Normal(_))).collect()
}

/// The module of a [`Generated`] and what placing it needs.
#[derive(Debug)]
pub(crate) struct Parts {
    /// The elements the module emits, under their renamed tags.
    pub(crate) elements: Vec<model::Element>,
    /// The struct names of `elements`, in order; text because a `proc_macro2`
    /// identifier is not `Send`.
    structs: Vec<String>,
    /// The module with its macro bodies still placeholders, which a split
    /// formats per file.
    pub(crate) printed: codegen::Printed,
    /// The package.json next to the manifest, when it was read.
    pub(crate) package_json: Option<PathBuf>,
}

impl Parts {
    pub(crate) fn new(
        printed: codegen::Printed,
        elements: Vec<model::Element>,
        structs: &[Ident],
    ) -> Self {
        Self {
            printed,
            elements,
            structs: structs.iter().map(ToString::to_string).collect(),
            package_json: None,
        }
    }
}

impl Generated {
    /// `self`, or [`Error::NothingSelected`] when the module emits no
    /// element; `manifest` is the manifest as given.
    pub(crate) fn nonempty(self, manifest: &str) -> Result<Self, Errors> {
        let hint = self.diagnostics.iter().find_map(closest_glob);
        let selected = !self.elements().is_empty();
        let nothing = Error::NothingSelected { manifest: PathBuf::from(manifest), hint };
        selected.then_some(self).ok_or_else(|| nothing.into())
    }

    /// The elements the module emits, under their renamed tags.
    pub(crate) fn elements(&self) -> &[model::Element] {
        &self.parts.elements
    }

    /// What went wrong without stopping generation.
    pub fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter()
    }

    /// This module with `diagnostics` after its own.
    pub(crate) fn also(self, diagnostics: Vec<Diagnostic>) -> Self {
        Self { diagnostics: self.diagnostics.into_iter().chain(diagnostics).collect(), ..self }
    }

    /// This module, generated from a manifest with the package.json at
    /// `path`, when there is one.
    pub(crate) fn watching(self, path: Option<PathBuf>) -> Self {
        Self { parts: Parts { package_json: path, ..self.parts }, ..self }
    }

    /// `mod.rs` and a file per element in `dir`, with their texts; `mod.rs`
    /// reaches the files as `link` says, gated as `gating` says.
    fn modules(
        &self,
        dir: &Path,
        gating: Gating,
        link: Link<'_>,
    ) -> Result<Vec<(PathBuf, String)>, Errors> {
        let parts = &self.parts;
        let split = codegen::split_with(
            &parts.printed,
            &parts.elements,
            &parts.structs,
            codegen::Wiring { link, gating },
        )?;
        Ok(once(("mod.rs".to_owned(), split.shared))
            .chain(split.files)
            .map(|(name, text)| (dir.join(name), text))
            .collect())
    }

    /// The cargo features that guard each element module of a
    /// [`Plan::features`] directory.
    fn feature_table(&self) -> Result<FeatureTable, Errors> {
        let parts = &self.parts;
        Ok(FeatureTable(codegen::features(&parts.printed, &parts.elements, &parts.structs)?))
    }
}

/// The closest tag an unused glob was meant to match, for a hint.
fn closest_glob(diagnostic: &Diagnostic) -> Option<String> {
    let Diagnostic::UnusedGlob { closest, .. } = diagnostic else {
        return None;
    };
    closest.as_ref().map(ToString::to_string)
}
