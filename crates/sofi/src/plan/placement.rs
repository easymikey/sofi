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
    codegen::{CodegenOutput, Input, Member},
    element::TagName,
    paths::{normal, overlap},
    reconcile::{
        DiskEntry, FeatureConflict, FeatureTable, ModuleGating, OwnedScope, ReconcileConflict,
        ReconcileInput, ReconcilePlan,
    },
};

use crate::{
    Backend, Diagnostic, Elements, Error, Errors, GeneratedModule, PlacementProblem,
    codegen::{self, Gating, Link},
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
            &mut write::stdout().lock(),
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
        let (output, _, feature_check) = build_output(&placements);
        both(validation, feature_check).map(|((), ())| output)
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
            results: self
                .placements
                .iter()
                .filter(|placement| path_problem(&placement.path).is_none())
                .map(|placement| placement.place_named(link))
                .collect(),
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
        let (output, scopes, feature_check) = build_output(&placements);
        let target = root
            .map_err(Errors::from)
            .and_then(|dir| WritePlan::plan(dir.as_ref(), placements, output, scopes));
        both(both(validation, feature_check), target).map(|(((), ()), write_plan)| write_plan)
    }

    /// The placements that generated, and the errors of the others and of
    /// the checks.
    fn partition_results(self) -> (Result<(), Errors>, Vec<GeneratedPlacement>) {
        let (placements, failed): (Vec<_>, Vec<_>) =
            self.results.into_iter().partition(Result::is_ok);
        let placements: Vec<GeneratedPlacement> = placements.into_iter().flatten().collect();
        let validation = both(check(self.placement_errors), all(failed)).map(|_| ());
        (validation, deduplicate_diagnostics(placements))
    }
}

type UnresolvedKey = (PathBuf, TagName, bool, String, String);

fn unresolved_key(manifest: &Path, diagnostic: &Diagnostic) -> Option<UnresolvedKey> {
    let Diagnostic::Unresolved { tag, member, name, ty } = diagnostic else {
        return None;
    };
    Some((
        manifest.to_path_buf(),
        tag.clone(),
        matches!(member, Member::Property),
        name.clone(),
        ty.clone(),
    ))
}

fn is_unseen(manifest: &Path, diagnostic: &Diagnostic, seen: &BTreeSet<UnresolvedKey>) -> bool {
    unresolved_key(manifest, diagnostic).map(|key| !seen.contains(&key)).unwrap_or(true)
}

fn record_unresolved(
    manifest: &Path,
    diagnostics: &[Diagnostic],
    seen: &mut BTreeSet<UnresolvedKey>,
) {
    for key in diagnostics.iter().filter_map(|diagnostic| unresolved_key(manifest, diagnostic)) {
        crate::claim(seen, key);
    }
}

/// `placements` with each [`Diagnostic::Unresolved`] kept only in the first
/// placement of its manifest that has it, so several backends over one
/// manifest warn once.
fn deduplicate_diagnostics(placements: Vec<GeneratedPlacement>) -> Vec<GeneratedPlacement> {
    let mut seen = BTreeSet::new();
    placements.into_iter().map(|placement| placement.without_repeats(&mut seen)).collect()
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
    /// Reads the target under `root` and reconciles `output` against it.
    fn plan(
        root: &Path,
        placements: Vec<GeneratedPlacement>,
        output: CodegenOutput,
        scopes: Vec<OwnedScope>,
    ) -> Result<Self, Errors> {
        let dirs = placements.iter().filter_map(|placement| placement.dir(Path::new("")));
        let disk = write::target_disk_entries(root, dirs, output.files.keys().cloned())?;
        let input = ReconcileInput {
            scopes,
            files: output.files.clone(),
            features: FeatureTable::from_map(output.features.clone()),
        };
        let plan = reconcile_plan(root, &input, &disk)?;
        let write = plan.writes.into_iter().map(|(path, diff)| (path, diff.new)).collect();
        let remove = plan.removes.into_keys().collect();
        Ok(Self { root: root.to_path_buf(), placements, output, write, remove })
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

fn reconcile_plan(
    root: &Path,
    input: &ReconcileInput,
    disk: &BTreeMap<PathBuf, DiskEntry>,
) -> Result<ReconcilePlan, Errors> {
    match sofi_types::reconcile::reconcile(input, disk) {
        Ok(plan) => Ok(plan),
        Err(conflicts) => {
            check(conflicts.into_iter().map(|conflict| reconcile_error(root, conflict)).collect())?;
            Ok(ReconcilePlan::default())
        }
    }
}

fn reconcile_error(root: &Path, conflict: ReconcileConflict) -> Error {
    match conflict {
        ReconcileConflict::ForeignFile { scope, path } => Error::Placement {
            path: scope_path(scope),
            problem: PlacementProblem::NotGenerated(root.join(path)),
        },
        ReconcileConflict::Feature(conflict) => {
            feature_conflict_error(Path::new("Cargo.toml"), conflict)
        }
    }
}

fn scope_path(scope: OwnedScope) -> PathBuf {
    match scope {
        OwnedScope::SingleFile(path) => path,
        OwnedScope::ModuleDir { dir, .. } => dir,
    }
}

fn feature_conflict_error(path: &Path, conflict: FeatureConflict) -> Error {
    Error::Write { path: path.to_path_buf(), source: std::io::Error::other(conflict) }
}

fn merge_one_feature_table(
    (acc, errs): (FeatureTable, Vec<Error>),
    placement: &GeneratedPlacement,
) -> (FeatureTable, Vec<Error>) {
    let Some(incoming) = placement.feature_table().cloned() else {
        return (acc, errs);
    };
    match acc.clone().try_merge(incoming.clone()) {
        Ok(merged) => (merged, errs),
        Err(conflicts) => {
            let next = FeatureTable::from_map(
                incoming.into_map().into_iter().chain(acc.into_map()).collect(),
            );
            let new_errs = conflicts
                .into_iter()
                .map(|conflict| feature_conflict_error(&placement.path, conflict));
            (next, errs.into_iter().chain(new_errs).collect())
        }
    }
}

/// Combines every placement's files, features, diagnostics, inputs, and ownership scopes,
/// rejecting overlapping Cargo feature keys across placements.
fn build_output(
    placements: &[GeneratedPlacement],
) -> (CodegenOutput, Vec<OwnedScope>, Result<(), Errors>) {
    let (features, feature_errors) =
        placements.iter().fold((FeatureTable::new(), Vec::new()), merge_one_feature_table);
    let scopes = placements.iter().map(GeneratedPlacement::scope).collect();
    let files = placements
        .iter()
        .flat_map(|placement| {
            placement.files().map(|(path, text)| (path.to_path_buf(), text.to_owned()))
        })
        .collect();
    let diagnostics = placements
        .iter()
        .flat_map(|placement| {
            placement
                .diagnostics()
                .map(|diagnostic| (placement.manifest.clone(), diagnostic.clone()))
        })
        .collect();
    let inputs = placements
        .iter()
        .flat_map(|placement| {
            once(Input::Project { path: placement.manifest.clone() })
                .chain(placement.additional_inputs())
        })
        .collect();
    let output = CodegenOutput { files, features: features.into_map(), diagnostics, inputs };
    (output, scopes, check(feature_errors))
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
    Modules { files: Vec<(PathBuf, String)>, features: Option<FeatureTable> },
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

    /// This placement without the [`Diagnostic::Unresolved`] that `seen` already
    /// recorded for its manifest.
    fn without_repeats(self, seen: &mut BTreeSet<UnresolvedKey>) -> Self {
        let manifest = &self.manifest;
        let diagnostics: Vec<Diagnostic> = self
            .generated
            .diagnostics
            .into_iter()
            .filter(|diagnostic| is_unseen(manifest, diagnostic, seen))
            .collect();
        record_unresolved(manifest, &diagnostics, seen);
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
    pub(crate) const fn feature_table(&self) -> Option<&FeatureTable> {
        match &self.files {
            Files::Modules { features, .. } => features.as_ref(),
            Files::One(_) => None,
        }
    }

    /// The ownership scope of this placement under the output root.
    fn scope(&self) -> OwnedScope {
        match &self.files {
            Files::One(_) => OwnedScope::SingleFile(self.path.clone()),
            Files::Modules { features, .. } => OwnedScope::ModuleDir {
                dir: self.path.clone(),
                gating: features
                    .as_ref()
                    .map(|_| ModuleGating::Features)
                    .unwrap_or(ModuleGating::Plain),
            },
        }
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
}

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
        Ok(Files::Modules { files, features: split.features.map(FeatureTable::from_map) })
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

    #[test]
    fn bad_path_placements_skip_codegen_but_report_errors_and_keep_manifests() {
        let generation_count = Arc::new(AtomicUsize::new(0));
        let plan: Codegen = ["/abs.rs", "../up.rs", "", "ok.rs"]
            .map(|path| counted_placement(path, &generation_count))
            .into();

        let results = plan.generate_placements(|_| Link::Mod);
        assert_eq!(results.manifests.len(), 4);
        assert_eq!(generation_count.load(Ordering::SeqCst), 1);

        let err = plan.output().unwrap_err().to_string();
        assert!(err.contains(r#"cannot place "/abs.rs""#), "{err}");
        assert!(err.contains(r#"cannot place "../up.rs""#), "{err}");
        assert!(err.contains(r#"cannot place """#), "{err}");
        assert_eq!(generation_count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn conflicting_feature_tables_fail_instead_of_overwriting() {
        let tmp = tempfile::tempdir().unwrap();
        let m1 = tmp.path().join("m1.json");
        let m2 = tmp.path().join("m2.json");
        std::fs::write(
            &m1,
            r#"{"modules":[{"path":"a.js","declarations":[
                {"name":"A","customElement":true,"tagName":"x-a","dependencies":["x-b"]},
                {"name":"B","customElement":true,"tagName":"x-b"}
            ]}]}"#,
        )
        .unwrap();
        std::fs::write(
            &m2,
            r#"{"modules":[{"path":"a.js","declarations":[
                {"name":"A","customElement":true,"tagName":"x-a"}
            ]}]}"#,
        )
        .unwrap();

        let idempotent = Codegen::from([
            Codegen::features("a", Elements::<crate::Html>::new(&m1)),
            Codegen::features("b", Elements::<crate::Html>::new(&m1)),
        ]);
        idempotent.output().unwrap();

        let conflicting = Codegen::from([
            Codegen::features("a", Elements::<crate::Html>::new(&m1)),
            Codegen::features("b", Elements::<crate::Html>::new(&m2)),
        ]);
        let err = conflicting.output().unwrap_err().to_string();
        assert!(err.contains("x-a"), "{err}");
        assert!(err.contains("conflicts"), "{err}");
    }

    fn test_placement(
        manifest: &str,
        path: &str,
        diagnostics: Vec<Diagnostic>,
    ) -> GeneratedPlacement {
        let module = Elements::<crate::Html>::new(BUTTON).generate().unwrap();
        GeneratedPlacement {
            manifest: PathBuf::from(manifest),
            path: PathBuf::from(path),
            files: Files::One(String::new()),
            generated: GeneratedModule { diagnostics, ..module },
        }
    }

    #[test]
    fn deduplicate_diagnostics_keeps_first_per_manifest_and_keeps_other_diagnostics() {
        let unresolved = Elements::<crate::Html>::new(BUTTON).generate().unwrap().diagnostics;
        assert_ne!(unresolved.len(), 0);
        let unused = Diagnostic::UnusedRename { from: "x-*".to_owned() };
        let with_unused: Vec<Diagnostic> =
            unresolved.iter().cloned().chain(once(unused.clone())).collect();

        let placements: Vec<GeneratedPlacement> = (0..20)
            .map(|i| test_placement("a.json", &format!("a_{i}.rs"), with_unused.clone()))
            .chain(once(test_placement("b.json", "b.rs", unresolved.clone())))
            .collect();

        let deduped = deduplicate_diagnostics(placements);
        assert_eq!(deduped[0].generated.diagnostics.len(), unresolved.len() + 1);
        assert!(deduped[1..20].iter().all(|p| p.generated.diagnostics == vec![unused.clone()]));
        assert_eq!(deduped[20].generated.diagnostics, unresolved);
    }
}
