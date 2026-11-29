//! Where generated modules go: a [`Codegen`] says which [`Elements`] land at
//! which path under an output root it does not know, and `run`, `write_to`
//! and `output` interpret it. Everything here is pure except the calls into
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
use sofi_types::{
    codegen::{CodegenOutput, Input},
    paths::{normal, overlap},
};

use super::reconcile::{OutputFilePlan, reconcile};
use crate::{
    Backend, Diagnostic, Elements, Error, Errors, GeneratedModule, PlacementProblem,
    codegen::{self, GENERATED_HEADER, Gating, Link},
    error::{all, both, check},
    files::write,
    model,
};

/// Where the modules of several [`Elements`] go, relative to an output root
/// that the interpreters choose: [`run`](Self::run) takes `OUT_DIR`,
/// [`write_to`](Self::write_to) takes a directory and [`output`](Self::output)
/// none.
///
/// A plan is a value: building it reads nothing, and plans combine with
/// [`FromIterator`] and `From<[Codegen; N]>`, so combining is associative and
/// total. The interpreters check the placements, generate every one, and only
/// when nothing failed compare with the target and write.
///
/// ```no_run
/// use sofi::{Codegen, html::Elements};
///
/// fn main() -> Result<(), sofi::Errors> {
///     Codegen::from([
///         Codegen::file("shoelace.rs", Elements::new("a/custom-elements.json")),
///         Codegen::modules("material", Elements::new("b/custom-elements.json")),
///     ])
///     .run()
/// }
/// ```
#[derive(Debug, Clone, Default)]
#[must_use]
pub struct Codegen {
    placements: Vec<Placement>,
}

/// One description at one relative path.
#[derive(Debug, Clone)]
struct Placement {
    path: PathBuf,
    layout: Layout,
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
    fn produce(&self) -> Result<GeneratedModule, Errors>;
}

impl<B: Backend + Default + 'static> Describe for Elements<B> {
    fn manifest_path(&self) -> &Path {
        &self.manifest
    }

    fn produce(&self) -> Result<GeneratedModule, Errors> {
        self.generate()
    }
}

impl Codegen {
    /// The module of `elements` as one file at `path`.
    pub fn file<B: Backend + Default + 'static>(
        path: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(path, Layout::File, elements)
    }

    /// The module of `elements` as the directory `dir`: `mod.rs` for what
    /// several elements share and a file per element holding its struct and
    /// the types only it uses.
    pub fn modules<B: Backend + Default + 'static>(
        dir: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(dir, Layout::Modules, elements)
    }

    /// As [`modules`](Self::modules), each element module behind the cargo
    /// feature named after its tag; the `[features]` table of a crate that
    /// includes it is [`CodegenOutput::features`].
    pub fn features<B: Backend + Default + 'static>(
        dir: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(dir, Layout::Features, elements)
    }

    fn placed<B: Backend + Default + 'static>(
        path: impl Into<PathBuf>,
        layout: Layout,
        elements: Elements<B>,
    ) -> Self {
        let path: PathBuf = path.into();
        Self {
            placements: vec![Placement {
                path: normal(&path),
                layout,
                elements: Arc::new(elements),
            }],
        }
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

    /// The files, `[features]` table, diagnostics and inputs of every placement
    /// merged, reading no target and writing nothing, and generating each
    /// placement once; a path is relative to the output root. A diagnostic
    /// carries the manifest it is about.
    ///
    /// # Errors
    ///
    /// Every bad placement and every failed generation together.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    /// use sofi::{Codegen, html::Elements};
    ///
    /// # fn main() -> Result<(), sofi::Errors> {
    /// let plan = Codegen::file("shoelace.rs", Elements::new("a/custom-elements.json"));
    /// assert!(plan.output()?.files.contains_key(Path::new("shoelace.rs")));
    /// # Ok(())
    /// # }
    /// ```
    pub fn output(&self) -> Result<CodegenOutput, Errors> {
        let (validation, placements) = self.generate_placements(|_| Link::Mod).partition_results();
        validation.map(|()| merged(placements.iter().map(GeneratedPlacement::output)))
    }

    /// Writes into `root` the files that differ from what is there, removes
    /// the stale files of module directories and returns the output it wrote.
    /// Nothing is written when any placement or generation fails. Files that
    /// do not change are not touched, so their modification times stay.
    ///
    /// # Errors
    ///
    /// Every bad placement and every failed generation together, a file or
    /// directory of `root` that cannot be read, a file that cannot be written
    /// or removed.
    pub fn write_to(&self, root: impl AsRef<Path>) -> Result<CodegenOutput, Errors> {
        let write_plan = self.generate_placements(|_| Link::Mod).plan_writes(Ok(root.as_ref()))?;
        write_plan.apply()?;
        Ok(write_plan.output)
    }

    /// Checks the placements and generates every one, whatever else failed;
    /// `link` says how `mod.rs` reaches the files of a module directory, given
    /// the directory.
    pub(crate) fn generate_placements(&self, link: fn(&str) -> Link<'_>) -> PlacementResults {
        PlacementResults {
            manifests: self
                .placements
                .iter()
                .map(|placement| placement.elements.manifest_path().to_path_buf())
                .collect(),
            placement_errors: placement_errors(&self.placements),
            results: self.placements.iter().map(|placement| placement.place_named(link)).collect(),
        }
    }
}

impl FromIterator<Codegen> for Codegen {
    fn from_iter<I: IntoIterator<Item = Self>>(iter: I) -> Self {
        Self { placements: iter.into_iter().flat_map(|plan| plan.placements).collect() }
    }
}

impl<const N: usize> From<[Codegen; N]> for Codegen {
    fn from(plans: [Codegen; N]) -> Self {
        plans.into_iter().collect()
    }
}

/// Every placement of a plan after checking and generation.
pub(crate) struct PlacementResults {
    /// The manifest of every placement, generated or not.
    pub(crate) manifests: Vec<PathBuf>,
    placement_errors: Vec<Error>,
    results: Vec<Result<GeneratedPlacement, Errors>>,
}

impl PlacementResults {
    /// What brings the target under `root` to what the placements say, or
    /// every error together: of the placements, of generation, of `root`
    /// itself, of reading the target, and a file that exists without the
    /// generated header, which nothing overwrites.
    pub(crate) fn plan_writes(
        self,
        root: Result<impl AsRef<Path>, Error>,
    ) -> Result<WritePlan, Errors> {
        let (validation, placements) = self.partition_results();
        let target =
            root.map_err(Errors::from).and_then(|dir| read_target(dir.as_ref(), &placements));
        both(validation, target).map(|((), (under, disk))| WritePlan::new(under, placements, &disk))
    }

    /// The placements that generated, and the errors of the others and of
    /// the checks.
    fn partition_results(self) -> (Result<(), Errors>, Vec<GeneratedPlacement>) {
        let (placements, failed): (Vec<_>, Vec<_>) =
            self.results.into_iter().partition(Result::is_ok);
        // A bad path is reported above; the target is not read under it.
        let placements: Vec<GeneratedPlacement> = placements
            .into_iter()
            .flatten()
            .filter(|placement| path_problem(&placement.path).is_none())
            .collect();
        let validation = both(check(self.placement_errors), all(failed)).map(|_| ());
        (validation, deduplicate_diagnostics(placements))
    }
}

/// Whether `diagnostic` is not an [`Diagnostic::Unresolved`] that `seen` holds.
fn is_new(seen: &[&Diagnostic], diagnostic: &Diagnostic) -> bool {
    !matches!(diagnostic, Diagnostic::Unresolved { .. }) || !seen.contains(&diagnostic)
}

/// `placements` with each [`Diagnostic::Unresolved`] kept only in the first
/// placement of its manifest that has it, so several backends over one
/// manifest warn once.
fn deduplicate_diagnostics(placements: Vec<GeneratedPlacement>) -> Vec<GeneratedPlacement> {
    placements.into_iter().fold(Vec::new(), |kept: Vec<GeneratedPlacement>, next| {
        let next = next.without_repeats_of(&kept);
        kept.into_iter().chain(once(next)).collect()
    })
}

/// `root` and what the target under it holds at the files of `placements`, or the
/// errors of reading it and of the files that exist without the generated
/// header.
fn read_target(
    root: &Path,
    placements: &[GeneratedPlacement],
) -> Result<(PathBuf, ExistingFiles), Errors> {
    let disk = write::read_target(root, placements)?;
    let foreign = placements.iter().flat_map(|placement| not_generated(root, placement, &disk));
    check(foreign.collect()).map(|()| (root.to_path_buf(), disk))
}

/// `disk` with its paths relative to `root`; a path outside it is dropped.
fn relative(root: &Path, disk: &ExistingFiles) -> ExistingFiles {
    let under = |(path, text): (&PathBuf, &String)| {
        Some((path.strip_prefix(root).ok()?.to_path_buf(), text.clone()))
    };
    disk.iter().filter_map(under).collect()
}

/// A plan against its target: what the placements want and what to write and
/// remove under the root to get there.
pub(crate) struct WritePlan {
    root: PathBuf,
    /// The placements, which know their manifests and directories.
    pub(crate) placements: Vec<GeneratedPlacement>,
    /// What every placement wants, merged.
    pub(crate) output: CodegenOutput,
    write: BTreeMap<PathBuf, String>,
    remove: BTreeSet<PathBuf>,
}

impl WritePlan {
    /// `placements` against `disk`, whose paths are under `root`.
    fn new(root: PathBuf, placements: Vec<GeneratedPlacement>, disk: &ExistingFiles) -> Self {
        let relative = relative(&root, disk);
        let output = merged(placements.iter().map(GeneratedPlacement::output));
        let OutputFilePlan { write, remove, .. } = reconcile(&output, &relative);
        Self { root, placements, output, write, remove }
    }

    /// The module directory of a placement, under the root.
    pub(crate) fn dir_of(&self, placement: &GeneratedPlacement) -> PathBuf {
        self.root.join(&placement.path)
    }

    /// Writes the files that differ and removes the stale ones.
    pub(crate) fn apply(&self) -> Result<(), Error> {
        write::apply(&self.root, &self.write, &self.remove)
    }
}

/// The outputs of several placements as one: a later file or feature of the
/// same name replaces an earlier one.
fn merged(outputs: impl Iterator<Item = CodegenOutput>) -> CodegenOutput {
    outputs.fold(CodegenOutput::default(), |all, one| CodegenOutput {
        files: all.files.into_iter().chain(one.files).collect(),
        features: all.features.into_iter().chain(one.features).collect(),
        diagnostics: all.diagnostics.into_iter().chain(one.diagnostics).collect(),
        inputs: all.inputs.into_iter().chain(one.inputs).collect(),
    })
}

/// One placement after generation: the files it writes, relative to the
/// output root.
pub(crate) struct GeneratedPlacement {
    manifest: PathBuf,
    path: PathBuf,
    files: Files,
    generated: GeneratedModule,
}

/// The files of a placement by its layout: only a feature layout has a table.
enum Files {
    /// The text of the single file at the placement's path.
    One(String),
    /// A module directory and its optional Cargo feature table.
    Modules { files: Vec<(PathBuf, String)>, features: Option<BTreeMap<String, Vec<String>>> },
}

impl Placement {
    /// [`place`](Self::place), each error naming the manifest.
    fn place_named(&self, link: fn(&str) -> Link<'_>) -> Result<GeneratedPlacement, Errors> {
        let manifest = self.elements.manifest_path();
        self.place(link).map_err(|errors| errors.map(|error| in_manifest(error, manifest)))
    }

    fn place(&self, link: fn(&str) -> Link<'_>) -> Result<GeneratedPlacement, Errors> {
        let generated = self.elements.produce()?;
        let dir = slashed(&self.path);
        let link = link(&dir);
        let path = &self.path;
        let files = match self.layout {
            Layout::File => Files::One(generated.to_string()),
            Layout::Modules => generated.modules(path, Gating::Ungated, link)?,
            Layout::Features => generated.modules(path, Gating::PerFeature, link)?,
        };
        Ok(GeneratedPlacement {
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

impl GeneratedPlacement {
    /// The module directory under `root`; none for a single file.
    pub(crate) fn dir(&self, root: &Path) -> Option<PathBuf> {
        match self.files {
            Files::One(_) => None,
            Files::Modules { .. } => Some(root.join(&self.path)),
        }
    }

    /// The manifest as given.
    pub(crate) fn manifest(&self) -> &Path {
        &self.manifest
    }

    /// What went wrong without stopping generation.
    pub(crate) fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.generated.diagnostics()
    }

    /// This placement without the [`Diagnostic::Unresolved`] that `earlier`
    /// placements of the same manifest already have.
    fn without_repeats_of(self, earlier: &[Self]) -> Self {
        let seen: Vec<&Diagnostic> = earlier
            .iter()
            .filter(|other| other.manifest == self.manifest)
            .flat_map(Self::diagnostics)
            .collect();
        let diagnostics: Vec<Diagnostic> = self
            .generated
            .diagnostics
            .iter()
            .filter(|diagnostic| is_new(&seen, diagnostic))
            .cloned()
            .collect();
        Self { generated: GeneratedModule { diagnostics, ..self.generated }, ..self }
    }

    /// Every file this placement writes with its text, relative to the root.
    fn files(&self) -> impl Iterator<Item = (&Path, &str)> {
        let (one, many) = match &self.files {
            Files::One(text) => (Some((self.path.as_path(), text.as_str())), &[][..]),
            Files::Modules { files, .. } => (None, files.as_slice()),
        };
        one.into_iter().chain(many.iter().map(|(path, text)| (path.as_path(), text.as_str())))
    }

    /// The feature table, for a feature layout only.
    pub(crate) const fn feature_table(&self) -> Option<&BTreeMap<String, Vec<String>>> {
        match &self.files {
            Files::Modules { features, .. } => features.as_ref(),
            Files::One(_) => None,
        }
    }

    /// The files this placement writes, under `root`.
    pub(crate) fn paths<'p>(&'p self, root: &'p Path) -> impl Iterator<Item = PathBuf> + 'p {
        self.files().map(|(path, _)| root.join(path))
    }

    /// The files generation read besides the manifest: the package.json, the
    /// `.d.ts` files, the lock and the cached package.json files.
    fn additional_inputs(&self) -> impl Iterator<Item = Input> {
        self.generated
            .parts
            .package_json
            .iter()
            .map(|path| Input::Project { path: path.clone() })
            .chain(self.generated.inputs.iter().cloned())
    }

    /// What this placement wants: its files by path under the root, its
    /// feature table, its diagnostics and the files it read, manifest first.
    pub(crate) fn output(&self) -> CodegenOutput {
        CodegenOutput {
            files: self.files().map(|(path, text)| (path.to_path_buf(), text.to_owned())).collect(),
            features: self.feature_table().cloned().unwrap_or_default(),
            diagnostics: self
                .diagnostics()
                .map(|diagnostic| (self.manifest.clone(), diagnostic.clone()))
                .collect(),
            inputs: once(Input::Project { path: self.manifest.clone() })
                .chain(self.additional_inputs())
                .collect(),
        }
    }
}

/// What the target held before a write: the text of every file a
/// placement writes and of every `.rs` file in a module directory, by path
/// under the output root. A file that is not here did not exist.
pub(crate) type ExistingFiles = BTreeMap<PathBuf, String>;

/// Every bad path of the placements, and every placement that overlaps an
/// earlier one.
fn placement_errors(placements: &[Placement]) -> Vec<Error> {
    let checked: Vec<PlacementPath<'_>> = placements
        .iter()
        .map(|placement| PlacementPath {
            path: &placement.path,
            problem: path_problem(&placement.path),
        })
        .collect();
    checked.iter().enumerate().flat_map(|(at, one)| errors_of(one, &checked, at)).collect()
}

/// A placement's normal path and its problem.
struct PlacementPath<'a> {
    path: &'a Path,
    problem: Option<PlacementProblem>,
}

/// The errors of the placement `checked` lists at `at`: its bad path, and
/// every earlier placement it overlaps.
fn errors_of(one: &PlacementPath<'_>, checked: &[PlacementPath<'_>], at: usize) -> Vec<Error> {
    let own = one
        .problem
        .iter()
        .map(|problem| Error::Placement { path: one.path.to_path_buf(), problem: problem.clone() });
    let overlaps = checked
        .iter()
        .take(at)
        .filter(|other| {
            one.problem.is_none() && other.problem.is_none() && overlap(one.path, other.path)
        })
        .map(|other| Error::Placement {
            path: one.path.to_path_buf(),
            problem: PlacementProblem::Overlaps(other.path.to_path_buf()),
        });
    own.chain(overlaps).collect()
}

/// A placement error for every file of `placed` under `root` that exists
/// without the generated header.
fn not_generated(root: &Path, placed: &GeneratedPlacement, disk: &ExistingFiles) -> Vec<Error> {
    placed
        .paths(root)
        .filter(|path| disk.get(path).is_some_and(|old| !old.starts_with(GENERATED_HEADER)))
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

/// The components of `path` joined by `/`.
fn slashed(path: &Path) -> String {
    path.components()
        // A non-UTF-8 component was already rejected by `path_problem`.
        .filter_map(|component| component.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/")
}

/// The module of a [`GeneratedModule`] and what placing it needs.
#[derive(Debug)]
pub(crate) struct ModuleParts {
    /// The elements the module emits, under their renamed tags.
    pub(crate) elements: Vec<model::Element>,
    /// The struct names of `elements`, in order; text because a `proc_macro2`
    /// identifier is not `Send`.
    structs: Vec<String>,
    /// The module with its macro bodies still placeholders, which a split
    /// formats per file.
    pub(crate) module_source: codegen::ModuleSource,
    /// The package.json next to the manifest, when it was read.
    pub(crate) package_json: Option<PathBuf>,
}

impl ModuleParts {
    pub(crate) fn new(
        module_source: codegen::ModuleSource,
        elements: Vec<model::Element>,
        structs: &[Ident],
    ) -> Self {
        Self {
            module_source,
            elements,
            structs: structs.iter().map(ToString::to_string).collect(),
            package_json: None,
        }
    }
}

impl GeneratedModule {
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
    pub(crate) fn with_diagnostics(self, diagnostics: Vec<Diagnostic>) -> Self {
        Self { diagnostics: self.diagnostics.into_iter().chain(diagnostics).collect(), ..self }
    }

    /// This module, generated from a manifest with the package.json at
    /// `path`, when there is one.
    pub(crate) fn with_package_json(self, path: Option<PathBuf>) -> Self {
        Self { parts: ModuleParts { package_json: path, ..self.parts }, ..self }
    }

    /// `mod.rs` and a file per element in `dir`, with their texts; `mod.rs`
    /// reaches the files as `link` says, gated as `gating` says.
    fn modules(&self, dir: &Path, gating: Gating, link: Link<'_>) -> Result<Files, Errors> {
        let parts = &self.parts;
        let split = codegen::split_with(
            &parts.module_source,
            &parts.elements,
            &parts.structs,
            codegen::ModuleLayout { link, gating },
        )?;
        let files = once(("mod.rs".to_owned(), split.shared))
            .chain(split.files)
            .map(|(name, text)| (dir.join(name), text))
            .collect();
        Ok(Files::Modules { files, features: split.features })
    }
}

/// The closest tag an unused glob was meant to match, for a hint.
fn closest_glob(diagnostic: &Diagnostic) -> Option<String> {
    let Diagnostic::UnusedGlob { closest, .. } = diagnostic else {
        return None;
    };
    closest.as_ref().map(ToString::to_string)
}

#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(test)]
const BUTTON: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/button.json");

#[cfg(test)]
#[derive(Debug)]
struct CountingGenerator {
    inner: Elements<crate::Html>,
    generation_count: Arc<AtomicUsize>,
}

#[cfg(test)]
impl Describe for CountingGenerator {
    fn manifest_path(&self) -> &Path {
        self.inner.manifest_path()
    }

    fn produce(&self) -> Result<GeneratedModule, Errors> {
        self.generation_count.fetch_add(1, Ordering::SeqCst);
        self.inner.produce()
    }
}

#[cfg(test)]
fn counted_placement(path: &str, generation_count: &Arc<AtomicUsize>) -> Codegen {
    let inner = Elements::new(BUTTON);
    let elements =
        Arc::new(CountingGenerator { inner, generation_count: Arc::clone(generation_count) });
    let placement = Placement { path: path.into(), layout: Layout::File, elements };
    Codegen { placements: vec![placement] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_output_generates_each_placement_once() {
        let generation_count = Arc::new(AtomicUsize::new(0));
        let plan: Codegen =
            ["a.rs", "b.rs"].map(|path| counted_placement(path, &generation_count)).into();

        let output = plan.output();

        assert!(output.is_ok(), "{:?}", output.as_ref().err());
        assert_eq!(generation_count.load(Ordering::SeqCst), 2);
    }
}
