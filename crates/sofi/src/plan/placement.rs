//! Where generated modules go: a [`Codegen`] says which [`Elements`] land at
//! which path under an output root it does not know, and `run`, `write_to`
//! and `output` interpret it. Everything here is pure except the calls into
//! `files::write` (writes), `files::read` and `packages` (reads) and
//! `build_script` (`run`).
use std::{
    collections::BTreeSet,
    fmt,
    iter::once,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

#[cfg(feature = "pretty")]
use sofi_types::reconcile::ModuleGating;
use sofi_types::{
    codegen::{CodegenOutput, Input, Member},
    element::TagName,
    paths::{normal, overlap},
    reconcile::{FeatureConflict, FeatureTable, ManagedOutput, scope_for},
};

#[cfg(feature = "pretty")]
use crate::codegen::{Gating, Link};
#[cfg(feature = "tooling")]
use crate::model;
use crate::{
    Backend, Diagnostic, Elements, Error, Errors, GeneratedModule, PlacementProblem, codegen,
    error::{all, both, check},
    files::write,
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

/// A validated relative placement path under an output root with only
/// normal UTF-8 components and at least one component.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PlacementPath(PathBuf);

impl PlacementPath {
    fn as_path(&self) -> &Path {
        &self.0
    }

    #[cfg(feature = "pretty")]
    fn slashed(&self) -> String {
        self.0
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .collect::<Vec<_>>()
            .join("/")
    }
}

fn parse_placement_path(raw: &Path) -> Result<PlacementPath, PlacementProblem> {
    let normal_path = normal(raw);
    if let Some(problem) = normal_path.components().find_map(component_problem) {
        return Err(problem);
    }
    if normal_path.components().all(|component| component == Component::CurDir) {
        return Err(PlacementProblem::Empty);
    }
    Ok(PlacementPath(normal_path))
}

fn component_problem(component: Component<'_>) -> Option<PlacementProblem> {
    match component {
        Component::RootDir | Component::Prefix(_) => Some(PlacementProblem::Absolute),
        Component::ParentDir => Some(PlacementProblem::Parent),
        Component::Normal(name) => name.to_str().is_none().then_some(PlacementProblem::NotUtf8),
        Component::CurDir => None,
    }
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
    #[cfg(feature = "pretty")]
    Modules,
    /// As `Modules`, each element module behind its feature.
    #[cfg(feature = "pretty")]
    Features,
}

/// A description of one generation, whatever its backend: what lets a plan
/// mix backends.
trait Describe: fmt::Debug + Send + Sync {
    fn manifest_path(&self) -> &Path;
    fn produce_placed(
        &self,
        #[cfg(feature = "pretty")] path: &Path,
        target: (Layout, codegen::HeaderFormat),
        #[cfg(feature = "pretty")] link: Link<'_>,
    ) -> Result<(Files, GeneratedModule), Errors>;
}

impl<B: Backend + Default + 'static> Describe for Elements<B> {
    fn manifest_path(&self) -> &Path {
        &self.manifest
    }

    fn produce_placed(
        &self,
        #[cfg(feature = "pretty")] path: &Path,
        target: (Layout, codegen::HeaderFormat),
        #[cfg(feature = "pretty")] link: Link<'_>,
    ) -> Result<(Files, GeneratedModule), Errors> {
        place_source(
            self.generate_source()?,
            #[cfg(feature = "pretty")]
            path,
            target,
            #[cfg(feature = "pretty")]
            link,
        )
    }
}

fn place_source(
    source: crate::plan::elements::GeneratedSource,
    #[cfg(feature = "pretty")] path: &Path,
    (layout, format): (Layout, codegen::HeaderFormat),
    #[cfg(feature = "pretty")] link: Link<'_>,
) -> Result<(Files, GeneratedModule), Errors> {
    match layout {
        Layout::File => {
            let text = format.apply(source.module_source.code())?;
            let module = source.into_module(codegen::RenderedSource(text.clone()));
            Ok((Files::One(text), module))
        }
        #[cfg(feature = "pretty")]
        Layout::Modules => place_split(
            source,
            path,
            codegen::ModuleLayout { link, gating: Gating::Ungated },
            format,
        ),
        #[cfg(feature = "pretty")]
        Layout::Features => place_split(
            source,
            path,
            codegen::ModuleLayout { link, gating: Gating::PerFeature },
            format,
        ),
    }
}

#[cfg(feature = "pretty")]
fn place_split(
    source: crate::plan::elements::GeneratedSource,
    path: &Path,
    layout: codegen::ModuleLayout<'_>,
    format: codegen::HeaderFormat,
) -> Result<(Files, GeneratedModule), Errors> {
    let module_source = source.module_source;
    let elements = source.elements;
    let structs = source.structs;
    let diagnostics = source.diagnostics;
    let inputs = source.inputs;
    let package_json = source.package_json;
    let split = codegen::split_with(module_source, &elements, &structs, layout)?;
    let files = once(("mod.rs".to_owned(), split.shared))
        .chain(split.files)
        .map(|(name, text)| format.apply(text).map(|formatted| (path.join(name), formatted)))
        .collect::<Result<_, _>>()?;
    let features = split.features.map(FeatureTable::from_map);
    let module = GeneratedModule {
        diagnostics,
        inputs,
        parts: ModuleParts::new(
            codegen::RenderedSource(String::new()),
            #[cfg(feature = "tooling")]
            elements,
            package_json,
        ),
    };
    Ok((Files::Modules { files, features }, module))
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
    #[cfg(feature = "pretty")]
    pub fn modules<B: Backend + Default + 'static>(
        dir: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(dir, Layout::Modules, elements)
    }

    /// As [`modules`](Self::modules), each element module behind the cargo
    /// feature named after its tag; the `[features]` table of a crate that
    /// includes it is [`CodegenOutput::features`].
    #[cfg(feature = "pretty")]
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
        self.output_for(codegen::HeaderFormat::Standalone).map(|(output, _)| output)
    }

    /// Returns the same files as [`Self::output`] and editor data from the same
    /// generation, in placement order and under the emitted tags.
    ///
    /// # Errors
    ///
    /// Reports every bad placement and failed generation together, as [`Self::output`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// let plan = sofi::Codegen::file("ui.rs", sofi::html::Elements::new("custom-elements.json"));
    /// let (output, data) = plan.output_with_custom_data()?;
    /// println!("{} tags in {} files", data.0.len(), output.files.len());
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "tooling")]
    pub fn output_with_custom_data(
        &self,
    ) -> Result<(CodegenOutput, crate::custom_data::CustomDataElements), Errors> {
        use crate::custom_data::CustomDataElements;

        let (output, placements) = self.output_for(codegen::HeaderFormat::Standalone)?;
        let elements = placements
            .into_iter()
            .flat_map(|placement| CustomDataElements::from(&placement.generated).0)
            .collect();
        Ok((output, CustomDataElements(elements)))
    }

    fn output_for(
        &self,
        format: codegen::HeaderFormat,
    ) -> Result<(CodegenOutput, Vec<GeneratedPlacement>), Errors> {
        #[cfg(feature = "pretty")]
        let results = self.generate_placements(format, |_| Link::Mod);
        #[cfg(not(feature = "pretty"))]
        let results = self.generate_placements(format);
        let (validation, placements) = results.partition_results();
        let (output, _, feature_check) = build_output(&placements);
        both(validation, feature_check).map(|((), ())| (output, placements))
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
        #[cfg(feature = "pretty")]
        let results = self.generate_placements(codegen::HeaderFormat::Standalone, |_| Link::Mod);
        #[cfg(not(feature = "pretty"))]
        let results = self.generate_placements(codegen::HeaderFormat::Standalone);
        let write_plan = results.plan_writes(Ok(root.as_ref()))?;
        write_plan.apply()?;
        Ok(write_plan.output)
    }

    /// Checks the placements and generates every one, whatever else failed;
    /// `link` says how `mod.rs` reaches the files of a module directory, given
    /// the directory.
    pub(crate) fn generate_placements(
        &self,
        format: codegen::HeaderFormat,
        #[cfg(feature = "pretty")] link: fn(&str) -> Link<'_>,
    ) -> PlacementResults {
        let checked: Vec<(&Placement, Result<PlacementPath, PlacementProblem>)> = self
            .placements
            .iter()
            .map(|placement| (placement, parse_placement_path(&placement.path)))
            .collect();
        let placement_errors = placement_errors(&checked);
        let results = place_checked(
            checked,
            format,
            #[cfg(feature = "pretty")]
            link,
        );
        PlacementResults {
            manifests: self
                .placements
                .iter()
                .map(|placement| placement.elements.manifest_path().to_path_buf())
                .collect(),
            placement_errors,
            results,
        }
    }
}

fn place_checked(
    checked: Vec<(&Placement, Result<PlacementPath, PlacementProblem>)>,
    format: codegen::HeaderFormat,
    #[cfg(feature = "pretty")] link: fn(&str) -> Link<'_>,
) -> Vec<Result<GeneratedPlacement, Errors>> {
    checked
        .into_iter()
        .filter_map(|(placement, path)| Some((placement, path.ok()?)))
        .map(|(placement, path)| {
            placement.place_named(
                &path,
                format,
                #[cfg(feature = "pretty")]
                link,
            )
        })
        .collect()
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
            .and_then(|dir| WritePlan::plan(dir.as_ref(), placements, output, &scopes));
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

fn is_unseen(manifest: &Path, diagnostic: &Diagnostic, seen: &crate::Seen<UnresolvedKey>) -> bool {
    !unresolved_key(manifest, diagnostic).is_some_and(|key| seen.contains(&key))
}

fn record_unresolved(
    manifest: &Path,
    diagnostics: &[Diagnostic],
    seen: &mut crate::Seen<UnresolvedKey>,
) {
    diagnostics.iter().filter_map(|diagnostic| unresolved_key(manifest, diagnostic)).for_each(
        |key| {
            seen.record(key);
        },
    );
}

/// `placements` with each [`Diagnostic::Unresolved`] kept only in the first
/// placement of its manifest that has it, so several backends over one
/// manifest warn once.
fn deduplicate_diagnostics(placements: Vec<GeneratedPlacement>) -> Vec<GeneratedPlacement> {
    placements
        .into_iter()
        .scan(crate::Seen::default(), |seen, placement| Some(placement.without_repeats(seen)))
        .collect()
}

/// A plan against its target: what the placements want and what to write and
/// remove under the root to get there.
pub(crate) struct WritePlan {
    root: PathBuf,
    /// The placements, which know their manifests and directories.
    pub(crate) placements: Vec<GeneratedPlacement>,
    /// What every placement wants, merged.
    pub(crate) output: CodegenOutput,
    write: BTreeSet<PathBuf>,
    remove: BTreeSet<PathBuf>,
}

impl WritePlan {
    /// Reads the target under `root` and reconciles `output` against it.
    fn plan(
        root: &Path,
        placements: Vec<GeneratedPlacement>,
        output: CodegenOutput,
        scopes: &[ManagedOutput],
    ) -> Result<Self, Errors> {
        let dirs = placements.iter().filter_map(GeneratedPlacement::dir);
        let disk = write::target_disk_entries(root, dirs, &output.files)?;
        let conflicts = output
            .files
            .keys()
            .filter(|path| disk.get(*path) == Some(&write::Target::Foreign))
            .map(|path| Error::Placement {
                path: scope_path(scope_for(scopes, path)),
                problem: PlacementProblem::NotGenerated(root.join(path)),
            });
        check(conflicts.collect())?;
        let write = output
            .files
            .keys()
            .filter(|path| disk.get(*path) != Some(&write::Target::Unchanged))
            .cloned()
            .collect();
        // Discovery includes only planned paths and immediate Rust siblings.
        let remove = disk
            .into_iter()
            .filter(|(_, status)| *status == write::Target::Changed(()))
            .map(|(path, _)| path)
            .filter(|path| !output.files.contains_key(path))
            .collect();
        Ok(Self { root: root.to_path_buf(), placements, output, write, remove })
    }

    /// The module directory of a placement, under the root.
    pub(crate) fn dir_of(&self, placement: &GeneratedPlacement) -> PathBuf {
        self.root.join(placement.path.as_path())
    }

    /// Writes the files that differ and removes the stale ones.
    pub(crate) fn apply(&self) -> Result<(), Error> {
        let files = self.output.files.iter().filter(|(path, _)| self.write.contains(*path));
        write::apply(&self.root, files, &self.remove)
    }
}

fn scope_path(scope: ManagedOutput) -> PathBuf {
    match scope {
        ManagedOutput::SingleFile(path) => path,
        ManagedOutput::ModuleDir { dir, .. } => dir,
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
                .map(|conflict| feature_conflict_error(placement.path.as_path(), conflict));
            (next, errs.into_iter().chain(new_errs).collect())
        }
    }
}

/// Combines every placement's files, features, diagnostics, inputs, and ownership scopes,
/// rejecting overlapping Cargo feature keys across placements.
fn build_output(
    placements: &[GeneratedPlacement],
) -> (CodegenOutput, Vec<ManagedOutput>, Result<(), Errors>) {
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
    path: PlacementPath,
    files: Files,
    generated: GeneratedModule,
}

/// The files of a placement by its layout: only a feature layout has a table.
enum Files {
    /// The text of the single file at the placement's path.
    One(String),
    /// A module directory and its optional Cargo feature table.
    #[cfg(feature = "pretty")]
    Modules { files: Vec<(PathBuf, String)>, features: Option<FeatureTable> },
}

impl Placement {
    /// [`place`](Self::place), each error naming the manifest.
    fn place_named(
        &self,
        path: &PlacementPath,
        format: codegen::HeaderFormat,
        #[cfg(feature = "pretty")] link: fn(&str) -> Link<'_>,
    ) -> Result<GeneratedPlacement, Errors> {
        let manifest = self.elements.manifest_path();
        self.place(
            path,
            format,
            #[cfg(feature = "pretty")]
            link,
        )
        .map_err(|errors| errors.map(|error| in_manifest(error, manifest)))
    }

    fn place(
        &self,
        path: &PlacementPath,
        format: codegen::HeaderFormat,
        #[cfg(feature = "pretty")] link: fn(&str) -> Link<'_>,
    ) -> Result<GeneratedPlacement, Errors> {
        #[cfg(feature = "pretty")]
        let dir = path.slashed();
        let (files, generated) = self.elements.produce_placed(
            #[cfg(feature = "pretty")]
            path.as_path(),
            (self.layout, format),
            #[cfg(feature = "pretty")]
            link(&dir),
        )?;
        Ok(GeneratedPlacement {
            manifest: self.elements.manifest_path().to_path_buf(),
            path: path.clone(),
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
    /// The relative module directory; none for a single file.
    pub(crate) fn dir(&self) -> Option<PathBuf> {
        match self.files {
            Files::One(_) => None,
            #[cfg(feature = "pretty")]
            Files::Modules { .. } => Some(self.path.as_path().to_path_buf()),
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
    fn without_repeats(self, seen: &mut crate::Seen<UnresolvedKey>) -> Self {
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
        let empty: &[(PathBuf, String)] = &[];
        let (one, many) = match &self.files {
            Files::One(text) => (Some((self.path.as_path(), text.as_str())), empty),
            #[cfg(feature = "pretty")]
            Files::Modules { files, .. } => (None, files.as_slice()),
        };
        one.into_iter().chain(many.iter().map(|(path, text)| (path.as_path(), text.as_str())))
    }

    /// The feature table, for a feature layout only.
    pub(crate) const fn feature_table(&self) -> Option<&FeatureTable> {
        match &self.files {
            #[cfg(feature = "pretty")]
            Files::Modules { features, .. } => features.as_ref(),
            Files::One(_) => None,
        }
    }

    /// The managed output of this placement under the output root.
    fn scope(&self) -> ManagedOutput {
        match &self.files {
            Files::One(_) => ManagedOutput::SingleFile(self.path.as_path().to_path_buf()),
            #[cfg(feature = "pretty")]
            Files::Modules { features, .. } => ManagedOutput::ModuleDir {
                dir: self.path.as_path().to_path_buf(),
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
fn placement_errors(
    checked: &[(&Placement, Result<PlacementPath, PlacementProblem>)],
) -> Vec<Error> {
    checked
        .iter()
        .enumerate()
        .flat_map(|(at, (placement, parsed))| match parsed {
            Err(problem) => {
                vec![Error::Placement { path: placement.path.clone(), problem: problem.clone() }]
            }
            Ok(path) => checked
                .iter()
                .take(at)
                .filter_map(|(_, other)| other.as_ref().ok())
                .filter(|other| overlap(path.as_path(), other.as_path()))
                .map(|other| Error::Placement {
                    path: path.as_path().to_path_buf(),
                    problem: PlacementProblem::Overlaps(other.as_path().to_path_buf()),
                })
                .collect(),
        })
        .collect()
}

/// The module of a [`GeneratedModule`] and what placing it needs.
#[derive(Debug)]
pub(crate) struct ModuleParts {
    /// The elements the module emits, under their renamed tags.
    #[cfg(feature = "tooling")]
    pub(crate) elements: Vec<model::Element>,
    /// The rendered single-file source (`Send + Sync`).
    pub(crate) module_source: codegen::RenderedSource,
    /// The package.json next to the manifest, when it was read.
    pub(crate) package_json: Option<PathBuf>,
}

impl ModuleParts {
    pub(crate) fn new(
        module_source: codegen::RenderedSource,
        #[cfg(feature = "tooling")] elements: Vec<model::Element>,
        package_json: Option<PathBuf>,
    ) -> Self {
        Self {
            #[cfg(feature = "tooling")]
            elements,
            module_source,
            package_json,
        }
    }
}

impl GeneratedModule {
    /// The elements the module emits, under their renamed tags.
    #[cfg(feature = "tooling")]
    pub(crate) fn elements(&self) -> &[model::Element] {
        &self.parts.elements
    }

    /// What went wrong without stopping generation.
    pub fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter()
    }
}

#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(test)]
const BUTTON: &str = include_str!("../../../../tests/fixtures/button.json");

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

    fn produce_placed(
        &self,
        #[cfg(feature = "pretty")] path: &Path,
        target: (Layout, codegen::HeaderFormat),
        #[cfg(feature = "pretty")] link: Link<'_>,
    ) -> Result<(Files, GeneratedModule), Errors> {
        self.generation_count.fetch_add(1, Ordering::SeqCst);
        self.inner.produce_placed(
            #[cfg(feature = "pretty")]
            path,
            target,
            #[cfg(feature = "pretty")]
            link,
        )
    }
}

#[cfg(test)]
fn counted_placement(path: &str, generation_count: &Arc<AtomicUsize>) -> Codegen {
    let inner = Elements::from_manifest_json(BUTTON);
    let elements =
        Arc::new(CountingGenerator { inner, generation_count: Arc::clone(generation_count) });
    let placement = Placement { path: path.into(), layout: Layout::File, elements };
    Codegen { placements: vec![placement] }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    // Exercise placement and validation without starting a rustfmt process.
    fn generated(plan: &Codegen) -> Result<CodegenOutput, Errors> {
        plan.output_for(codegen::HeaderFormat::Included).map(|(output, _)| output)
    }

    #[cfg(feature = "pretty")]
    #[rstest::rstest]
    #[case::unchanged(None)]
    #[case::changed(Some("// Generated by sofi\n// stale"))]
    fn a_differently_cased_sibling_cannot_remove_a_planned_module(#[case] old: Option<&str>) {
        let dir = tempfile::tempdir().unwrap();
        let plan = Codegen::modules("ui", Elements::<crate::Html>::from_manifest_json(BUTTON));
        let generated = plan.write_to(dir.path()).unwrap();
        let path = dir.path().join("ui/mod.rs");
        let alias = dir.path().join("ui/MOD.rs");
        let expected = &generated.files[Path::new("ui/mod.rs")];
        sofi_io::remove_file(&path).unwrap();
        sofi_io::fixtures::write(alias, old.unwrap_or(expected)).unwrap();
        plan.write_to(dir.path()).unwrap();
        assert_eq!(sofi_io::fixtures::read_to_string(path).unwrap(), *expected);
        assert_eq!(
            sofi_io::read_dir(dir.path().join("ui")).unwrap().count(),
            generated.files.len()
        );
    }

    #[test]
    fn repeated_writes_at_and_above_the_input_limit_leave_identical_outputs_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = PathBuf::from("large.rs");
        let header = sofi_types::reconcile::GENERATED_HEADER;
        let limit = 64 * 1024 * 1024;
        let text = [header, &" ".repeat(limit - header.len())].concat();
        let at_limit = CodegenOutput {
            files: BTreeMap::from([(path.clone(), text)]),
            ..CodegenOutput::default()
        };
        let scopes = [ManagedOutput::SingleFile(path.clone())];
        let plan = |output| WritePlan::plan(dir.path(), vec![], output, &scopes).unwrap();
        let initial = plan(at_limit);
        initial.apply().unwrap();
        let same = plan(initial.output);
        assert!(same.write.is_empty());
        let larger = CodegenOutput {
            files: BTreeMap::from([(path.clone(), format!("{}x", same.output.files[&path]))]),
            ..CodegenOutput::default()
        };
        let changed = plan(larger);
        changed.apply().unwrap();
        assert_eq!(
            sofi_io::read_text_bytes(&dir.path().join(&path)).unwrap_err().kind(),
            std::io::ErrorKind::FileTooLarge
        );
        let file = dir.path().join(&path);
        sofi_io::fixtures::set_modified(&file, std::time::Duration::from_secs(60)).unwrap();
        let before = sofi_io::metadata(&file).unwrap().modified().unwrap();
        let repeated = plan(changed.output);
        repeated.apply().unwrap();
        assert_eq!(sofi_io::metadata(&file).unwrap().modified().unwrap(), before);

        let smaller = Codegen::file(&path, Elements::<crate::Html>::from_manifest_json(BUTTON));
        let output = smaller.write_to(dir.path()).unwrap();
        assert!(sofi_io::unchanged(&file, output.files[&path].as_bytes()).unwrap());
    }

    #[test]
    fn the_output_generates_each_placement_once() {
        let generation_count = Arc::new(AtomicUsize::new(0));
        let plan: Codegen =
            ["a.rs", "b.rs"].map(|path| counted_placement(path, &generation_count)).into();

        let output = generated(&plan);

        assert!(output.is_ok(), "{:?}", output.as_ref().err());
        assert_eq!(generation_count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn bad_path_placements_skip_codegen_but_report_errors_and_keep_manifests() {
        let generation_count = Arc::new(AtomicUsize::new(0));
        let plan: Codegen = ["/abs.rs", "../up.rs", "", "ok.rs"]
            .map(|path| counted_placement(path, &generation_count))
            .into();

        #[cfg(feature = "pretty")]
        let results = plan.generate_placements(codegen::HeaderFormat::Included, |_| Link::Mod);
        #[cfg(not(feature = "pretty"))]
        let results = plan.generate_placements(codegen::HeaderFormat::Included);
        assert_eq!(results.manifests.len(), 4);
        assert_eq!(generation_count.load(Ordering::SeqCst), 1);

        let err = generated(&plan).unwrap_err().to_string();
        assert!(err.contains(r#"cannot place "/abs.rs""#), "{err}");
        assert!(err.contains(r#"cannot place "../up.rs""#), "{err}");
        assert!(err.contains(r#"cannot place """#), "{err}");
        assert_eq!(generation_count.load(Ordering::SeqCst), 2);
    }

    #[cfg(feature = "pretty")]
    #[test]
    fn conflicting_feature_tables_fail_instead_of_overwriting() {
        let m1 = Elements::<crate::Html>::from_manifest_json(
            r#"{"modules":[{"path":"a.js","declarations":[
                {"name":"A","customElement":true,"tagName":"x-a","dependencies":["x-b"]},
                {"name":"B","customElement":true,"tagName":"x-b"}
            ]}]}"#,
        );
        let m2 = Elements::<crate::Html>::from_manifest_json(
            r#"{"modules":[{"path":"a.js","declarations":[
                {"name":"A","customElement":true,"tagName":"x-a"}
            ]}]}"#,
        );

        let idempotent =
            Codegen::from([Codegen::features("a", m1.clone()), Codegen::features("b", m1.clone())]);
        generated(&idempotent).unwrap();

        let conflicting = Codegen::from([Codegen::features("a", m1), Codegen::features("b", m2)]);
        let err = generated(&conflicting).unwrap_err().to_string();
        assert!(err.contains("x-a"), "{err}");
        assert!(err.contains("conflicts"), "{err}");
    }

    fn test_placement(
        manifest: &str,
        path: &str,
        diagnostics: Vec<Diagnostic>,
    ) -> GeneratedPlacement {
        let module = Elements::<crate::Html>::from_manifest_json(BUTTON).generate().unwrap();
        GeneratedPlacement {
            manifest: PathBuf::from(manifest),
            path: PlacementPath(PathBuf::from(path)),
            files: Files::One(String::new()),
            generated: GeneratedModule { diagnostics, ..module },
        }
    }

    #[test]
    fn deduplicate_diagnostics_keeps_first_per_manifest_and_keeps_other_diagnostics() {
        let unresolved =
            Elements::<crate::Html>::from_manifest_json(BUTTON).generate().unwrap().diagnostics;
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
