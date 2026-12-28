//! Places generated [`Elements`] modules under an output root via [`Codegen`].
use std::{
    collections::{BTreeMap, BTreeSet},
    iter::once,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

#[cfg(feature = "pretty")]
use sofi_codegen::engine::{Gating, Link, ModuleLayout};
#[cfg(feature = "tooling")]
use sofi_codegen::ir::Element;
use sofi_codegen::{Backend, engine::RustFile};
use sofi_types::{
    codegen::{CodegenOutput, Diagnostic, Error, Errors, Input, Member, PlacementProblem},
    element::TagName,
    paths::{normal, overlap},
    reconcile::{FeatureConflict, FeatureTable, ForeignFileConflict, ManagedOutput},
};

use crate::{
    GeneratedModule, build_host,
    error::{GenerationError, all, both, check},
    files::{stage::OutputSnapshot, write},
    plan::{
        elements::{Elements, GeneratedSource},
        reconcile::{OutputFilePlan, compare},
    },
};

/// Maps one or more [`Elements`] plans to relative output paths and executes them atomically.
///
/// Plans combine via [`FromIterator`] or `From<[Codegen; N]>` and run via [`Self::run`],
/// [`Self::write_to`], [`Self::reconcile`], or [`Self::output`].
///
/// # Examples
///
/// ```no_run
/// use sofi::{Codegen, html::Elements};
/// # fn main() -> Result<(), sofi::Errors> {
/// Codegen::from([
///     Codegen::file("a.rs", Elements::new("a.json")),
///     Codegen::file("b.rs", Elements::new("b.json")),
/// ]).run()
/// # }
/// ```
#[derive(Debug, Clone, Default)]
#[must_use]
pub struct Codegen {
    placements: Vec<Placement>,
    pub(in crate::plan) warnings: Warnings,
}

/// Whether a generated file is written as a standalone Rust module (`mod x;`)
/// or an `OUT_DIR` fragment loaded via `include!()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderFormat {
    /// Formats checked-in modules with rustfmt when available.
    Standalone,
    /// Omits inner attributes so `include!()` accepts the file even after other items.
    Included,
}

/// Suppression wins when plans combine; the default is the identity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::plan) enum Warnings {
    #[default]
    Emit,
    Suppress,
}

/// A validated relative placement path under an output root with only
/// normal UTF-8 components and at least one component.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RelativePath(PathBuf);

impl RelativePath {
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

fn checked_path(raw: &Path) -> Result<RelativePath, PlacementProblem> {
    let normal_path = normal(raw);
    if let Some(problem) = normal_path.components().find_map(component_problem) {
        return Err(problem);
    }
    if normal_path.components().all(|component| component == Component::CurDir) {
        return Err(PlacementProblem::Empty);
    }
    Ok(RelativePath(normal_path))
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
    elements: PlacementElements,
}

/// What the path of a placement names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// One file.
    File,
    /// A directory with `mod.rs` and a file per element.
    #[cfg(feature = "pretty")]
    Modules(Gating),
}

/// A description of one generation, whatever its backend: what lets a plan
/// mix backends.
#[derive(Debug, Clone)]
enum PlacementElements {
    Html(Elements<sofi_codegen::Html>),
    #[cfg(feature = "maud")]
    Maud(Elements<sofi_codegen::Maud>),
    #[cfg(feature = "maud")]
    TypedMaud(Elements<sofi_codegen::TypedMaud>),
    #[cfg(feature = "leptos")]
    Leptos(Elements<sofi_codegen::Leptos>),
    #[cfg(feature = "dioxus")]
    Dioxus(Elements<sofi_codegen::Dioxus>),
    #[cfg(test)]
    Counting(CountingGenerator),
}

struct ElementsMapper;

impl sofi_codegen::engine::BackendFamily for ElementsMapper {
    type Item<B> = Elements<B>;
    type Out = PlacementElements;

    fn html(item: Elements<sofi_codegen::Html>) -> PlacementElements {
        PlacementElements::Html(item)
    }

    #[cfg(feature = "maud")]
    fn maud(item: Elements<sofi_codegen::Maud>) -> PlacementElements {
        PlacementElements::Maud(item)
    }

    #[cfg(feature = "maud")]
    fn typed_maud(item: Elements<sofi_codegen::TypedMaud>) -> PlacementElements {
        PlacementElements::TypedMaud(item)
    }

    #[cfg(feature = "leptos")]
    fn leptos(item: Elements<sofi_codegen::Leptos>) -> PlacementElements {
        PlacementElements::Leptos(item)
    }

    #[cfg(feature = "dioxus")]
    fn dioxus(item: Elements<sofi_codegen::Dioxus>) -> PlacementElements {
        PlacementElements::Dioxus(item)
    }
}

impl PlacementElements {
    fn from_elements<B: Backend + Default + 'static>(elements: Elements<B>) -> Self {
        sofi_codegen::engine::map_backend::<B, ElementsMapper>(elements)
    }

    fn manifest_path(&self) -> &Path {
        match self {
            Self::Html(elements) => &elements.manifest,
            #[cfg(feature = "maud")]
            Self::Maud(elements) => &elements.manifest,
            #[cfg(feature = "maud")]
            Self::TypedMaud(elements) => &elements.manifest,
            #[cfg(feature = "leptos")]
            Self::Leptos(elements) => &elements.manifest,
            #[cfg(feature = "dioxus")]
            Self::Dioxus(elements) => &elements.manifest,
            #[cfg(test)]
            Self::Counting(counter) => counter.manifest_path(),
        }
    }

    fn generate_files(
        &self,
        #[cfg(feature = "pretty")] split: Option<ModuleLayout<'_>>,
    ) -> Result<GeneratedSource, Errors> {
        match self {
            Self::Html(elements) => elements.generate_source(
                #[cfg(feature = "pretty")]
                split,
            ),
            #[cfg(feature = "maud")]
            Self::Maud(elements) => elements.generate_source(
                #[cfg(feature = "pretty")]
                split,
            ),
            #[cfg(feature = "maud")]
            Self::TypedMaud(elements) => elements.generate_source(
                #[cfg(feature = "pretty")]
                split,
            ),
            #[cfg(feature = "leptos")]
            Self::Leptos(elements) => elements.generate_source(
                #[cfg(feature = "pretty")]
                split,
            ),
            #[cfg(feature = "dioxus")]
            Self::Dioxus(elements) => elements.generate_source(
                #[cfg(feature = "pretty")]
                split,
            ),
            #[cfg(test)]
            Self::Counting(counter) => counter.generate_files(
                #[cfg(feature = "pretty")]
                split,
            ),
        }
    }
}

impl Codegen {
    /// Places `elements` as a single Rust module file at `path`.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::Codegen::file("ui.rs", sofi::html::Elements::new("kit.json"));
    /// # let _ = plan;
    /// ```
    pub fn file<B: Backend + Default + 'static>(
        path: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(path, Layout::File, elements)
    }

    /// Places `elements` in directory `dir` with `mod.rs` and one file per element.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::Codegen::modules("ui", sofi::html::Elements::new("kit.json"));
    /// # let _ = plan;
    /// ```
    #[cfg(feature = "pretty")]
    pub fn modules<B: Backend + Default + 'static>(
        dir: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(dir, Layout::Modules(Gating::Ungated), elements)
    }

    /// Places `elements` in `dir` with each element module gated by a Cargo feature named after its tag.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::Codegen::features("ui", sofi::html::Elements::new("kit.json"));
    /// # let _ = plan;
    /// ```
    #[cfg(feature = "pretty")]
    pub fn features<B: Backend + Default + 'static>(
        dir: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(dir, Layout::Modules(Gating::PerFeature), elements)
    }

    fn placed<B: Backend + Default + 'static>(
        path: impl Into<PathBuf>,
        layout: Layout,
        elements: Elements<B>,
    ) -> Self {
        let path: PathBuf = path.into();
        Self {
            warnings: Warnings::Emit,
            placements: vec![Placement {
                path: normal(&path),
                layout,
                elements: PlacementElements::from_elements(elements),
            }],
        }
    }

    /// Suppresses manifest diagnostics and `[features]` hints during [`Self::run`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// sofi::Codegen::file("ui.rs", sofi::html::Elements::new("kit.json")).quiet().run()
    /// # }
    /// ```
    pub fn quiet(self) -> Self {
        Self { warnings: Warnings::Suppress, ..self }
    }

    /// Writes the plan into Cargo's `OUT_DIR` and emits `cargo::rerun-if-changed=` and warnings.
    ///
    /// # Errors
    ///
    /// Returns [`Error::OutDir`] when `OUT_DIR` is unset, along with any errors from [`Self::write_to`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// sofi::Codegen::file("ui.rs", sofi::html::Elements::new("kit.json")).run()
    /// # }
    /// ```
    pub fn run(&self) -> Result<(), Errors> {
        crate::plan::build_script::run_in(
            self,
            build_host::out_dir(),
            &mut build_host::cargo_output(),
        )
    }

    /// Generates all placements in memory without reading or modifying the target directory.
    ///
    /// # Errors
    ///
    /// Returns [`Errors`] aggregating any placement or generation failures.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use std::path::Path;
    /// # fn main() -> Result<(), sofi::Errors> {
    /// let out = sofi::Codegen::file("ui.rs", sofi::html::Elements::new("kit.json")).output()?;
    /// assert!(out.files.contains_key(Path::new("ui.rs")));
    /// # Ok(())
    /// # }
    /// ```
    pub fn output(&self) -> Result<CodegenOutput, Errors> {
        self.output_for(HeaderFormat::Standalone).map(|(output, _)| output)
    }

    /// Compares generated files against a relative-path text snapshot `disk`, including module cleanup.
    ///
    /// # Errors
    ///
    /// Returns [`Errors`] aggregating any placement or generation failures.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// # #[cfg(feature = "pretty")]
    /// # {
    /// # use std::{collections::BTreeMap, path::Path};
    /// let plan = sofi::Codegen::modules("ui", sofi::html::Elements::new("kit.json"));
    /// let disk = BTreeMap::from([("ui/old.rs".into(), "// Generated by sofi\n".into())]);
    /// assert!(plan.reconcile(&disk)?.remove.contains(Path::new("ui/old.rs")));
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    pub fn reconcile(&self, disk: &BTreeMap<PathBuf, String>) -> Result<OutputFilePlan, Errors> {
        let (output, placements) = self.output_for(HeaderFormat::Standalone)?;
        let managed: Vec<_> = placements
            .into_iter()
            .map(|placement| placement.destination.managed_output(placement.path))
            .collect();
        Ok(compare(&output, &managed, disk))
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
        let (output, placements) = self.output_for(HeaderFormat::Standalone)?;
        Ok((output, custom_data(&placements)))
    }

    /// Generates independent output roots with a single formatter invocation.
    /// Results follow the input order. Without editor data the second item is empty.
    ///
    /// # Errors
    ///
    /// Each result reports the same problems as [`Self::output`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// use sofi::{Codegen, html::Elements};
    /// let jobs = ["a.json", "b.json"].map(|path| Codegen::file("ui.rs", Elements::new(path)));
    /// for result in Codegen::outputs(jobs, false) {
    ///     let (output, _) = result?;
    ///     assert_eq!(output.files.len(), 1);
    /// }
    /// # Ok(()) }
    /// ```
    #[cfg(feature = "tooling")]
    pub fn outputs(
        plans: impl IntoIterator<Item = Self>,
        editor_data: bool,
    ) -> impl Iterator<Item = Result<(CodegenOutput, crate::custom_data::CustomDataElements), Errors>>
    {
        standalone_outputs(plans, editor_data)
    }

    #[cfg(feature = "tooling")]
    fn prepare_standalone(&self) -> Batch<RustFile> {
        self.prepare_placements(
            #[cfg(feature = "pretty")]
            |_| Link::Mod,
        )
    }

    fn output_for(
        &self,
        format: HeaderFormat,
    ) -> Result<(CodegenOutput, Vec<PlacementMetadata>), Errors> {
        #[cfg(feature = "pretty")]
        let batch = self.generate_placements(format, |_| Link::Mod);
        #[cfg(not(feature = "pretty"))]
        let batch = self.generate_placements(format);
        let (validation, placements, output) = merge_placements(batch);
        validation.map(|()| (output, placements))
    }

    /// Writes changed files under `root`, removes stale generated module siblings, and leaves identical files untouched.
    ///
    /// # Errors
    ///
    /// Returns [`Errors`] if any placement, generation, conflict check, read, or write fails.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// sofi::Codegen::file("ui.rs", sofi::html::Elements::new("kit.json")).write_to("src")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn write_to(&self, root: impl AsRef<Path>) -> Result<CodegenOutput, Errors> {
        #[cfg(feature = "pretty")]
        let batch = self.generate_placements(HeaderFormat::Standalone, |_| Link::Mod);
        #[cfg(not(feature = "pretty"))]
        let batch = self.generate_placements(HeaderFormat::Standalone);
        let write_plan = batch.plan_writes(Ok(root.as_ref()))?;
        write_plan.apply()?;
        Ok(write_plan.output)
    }

    /// Checks the placements and generates every one, whatever else failed;
    /// `link` says how `mod.rs` reaches the files of a module directory, given
    /// the directory.
    pub(crate) fn generate_placements(
        &self,
        format: HeaderFormat,
        #[cfg(feature = "pretty")] link: fn(&str) -> Link<'_>,
    ) -> Batch {
        let batch = self.prepare_placements(
            #[cfg(feature = "pretty")]
            link,
        );
        let batches = std::slice::from_ref(&batch);
        let mut formatter = match format {
            HeaderFormat::Included => Formatter::InMemory,
            HeaderFormat::Standalone => Formatter::standalone(batches),
        };
        batch.render_files(&mut formatter)
    }

    fn prepare_placements(
        &self,
        #[cfg(feature = "pretty")] link: fn(&str) -> Link<'_>,
    ) -> Batch<RustFile> {
        let parsed: Vec<ParsedPlacement<'_>> = self
            .placements
            .iter()
            .map(|placement| (placement, checked_path(&placement.path)))
            .collect();
        let path_errors = path_errors(&parsed);
        let results = generate_valid_placements(
            parsed,
            #[cfg(feature = "pretty")]
            link,
        );
        Batch {
            manifests: self
                .placements
                .iter()
                .map(|placement| placement.elements.manifest_path().to_path_buf())
                .collect(),
            path_errors,
            results,
        }
    }
}

type ParsedPlacement<'a> = (&'a Placement, Result<RelativePath, PlacementProblem>);

fn generate_valid_placements(
    parsed: Vec<ParsedPlacement<'_>>,
    #[cfg(feature = "pretty")] link: fn(&str) -> Link<'_>,
) -> Vec<ModuleResult<RustFile>> {
    parsed
        .into_iter()
        .filter_map(|(placement, path)| Some((placement, path.ok()?)))
        .map(|(placement, path)| {
            placement.generate(
                path,
                #[cfg(feature = "pretty")]
                link,
            )
        })
        .collect()
}

impl FromIterator<Codegen> for Codegen {
    fn from_iter<I: IntoIterator<Item = Self>>(iter: I) -> Self {
        let mut warnings = Warnings::default();
        let placements = iter
            .into_iter()
            .inspect(|plan| warnings = warnings.max(plan.warnings))
            .flat_map(|plan| plan.placements)
            .collect();
        Self { placements, warnings }
    }
}

impl<const N: usize> From<[Codegen; N]> for Codegen {
    fn from(plans: [Codegen; N]) -> Self {
        plans.into_iter().collect()
    }
}

/// Every placement of a plan after checking and generation.
pub(crate) struct Batch<T = String> {
    /// The manifest of every placement, generated or not.
    pub(crate) manifests: Vec<PathBuf>,
    path_errors: Vec<Error>,
    results: Vec<ModuleResult<T>>,
}

type ModuleResult<T> = Result<(PlacementMetadata, Vec<(PathBuf, T)>), Errors>;

#[cfg(feature = "tooling")]
fn custom_data(placements: &[PlacementMetadata]) -> crate::custom_data::CustomDataElements {
    crate::custom_data::CustomDataElements(
        placements
            .iter()
            .flat_map(|placement| crate::custom_data::elements(&placement.elements))
            .collect(),
    )
}

#[cfg(feature = "tooling")]
#[derive(Clone, Copy, Default)]
enum EditorData {
    #[default]
    Omit,
    Collect,
}

#[cfg(feature = "tooling")]
fn standalone_outputs(
    plans: impl IntoIterator<Item = Codegen>,
    editor_data: bool,
) -> impl Iterator<Item = Result<(CodegenOutput, crate::custom_data::CustomDataElements), Errors>> {
    let batches: Vec<_> = plans.into_iter().map(|plan| plan.prepare_standalone()).collect();
    let mut formatter = Formatter::standalone(&batches);
    let mode = if editor_data { EditorData::Collect } else { EditorData::Omit };
    batches.into_iter().map(move |batch| finish_batch(batch.render_files(&mut formatter), mode))
}

#[cfg(feature = "tooling")]
fn finish_batch(
    batch: Batch,
    editor_data: EditorData,
) -> Result<(CodegenOutput, crate::custom_data::CustomDataElements), Errors> {
    let (validation, placements, output) = merge_placements(batch);
    validation?;
    let data = match editor_data {
        EditorData::Collect => custom_data(&placements),
        EditorData::Omit => crate::custom_data::CustomDataElements(Vec::new()),
    };
    Ok((output, data))
}

enum Formatter {
    InMemory,
    Formatted(std::vec::IntoIter<String>),
    Failed(Arc<std::io::Error>),
}

impl Formatter {
    fn standalone(batches: &[Batch<RustFile>]) -> Self {
        let sources = batches
            .iter()
            .flat_map(|batch| batch.results.iter().flatten())
            .flat_map(|(_, files)| files.iter().map(|(_, file)| file.raw()));
        match build_host::rustfmt_batch(sources) {
            Ok(Some(files)) => Self::Formatted(files.into_iter()),
            Ok(None) => Self::InMemory,
            Err(error) => Self::Failed(Arc::new(error)),
        }
    }

    fn render(&mut self, file: &RustFile) -> Result<String, GenerationError> {
        match self {
            Self::InMemory => Ok(file.included()),
            Self::Formatted(files) => files
                .next()
                .map(|text| file.formatted(&text))
                .ok_or(GenerationError::MissingFormattedFile),
            Self::Failed(error) => Err(GenerationError::Format(Arc::clone(error))),
        }
    }
}

fn render_module(
    result: ModuleResult<RustFile>,
    formatter: &mut Formatter,
) -> ModuleResult<String> {
    let (placement, files) = result?;
    let files = files
        .into_iter()
        .map(|(path, file)| formatter.render(&file).map(|text| (path, text)))
        .collect::<Result<_, _>>()
        .map_err(|error| error.in_manifest(&placement.manifest))?;
    Ok((placement, files))
}

impl Batch<RustFile> {
    fn render_files(self, formatter: &mut Formatter) -> Batch {
        let results =
            self.results.into_iter().map(|result| render_module(result, formatter)).collect();
        Batch { manifests: self.manifests, path_errors: self.path_errors, results }
    }
}

impl Batch {
    /// What brings the target under `root` to what the placements say, or
    /// every error together: of the placements, of generation, of `root`
    /// itself, of reading the target, and a file that exists without the
    /// generated header, which nothing overwrites.
    pub(crate) fn plan_writes(
        self,
        root: Result<impl AsRef<Path>, Error>,
    ) -> Result<WritePlan, Errors> {
        let (validation, placements, output) = merge_placements(self);
        let managed: Vec<_> = placements
            .iter()
            .map(|placement| placement.destination.managed_output(placement.path.clone()))
            .collect();
        let reconciliation = root
            .map_err(Errors::from)
            .and_then(|dir| WritePlan::reconcile(dir.as_ref(), placements, output, &managed));
        both(validation, reconciliation).map(|((), write_plan)| write_plan)
    }
}

/// Keep successful placements for target validation even when others failed.
fn merge_placements(
    Batch { results, path_errors, .. }: Batch,
) -> (Result<(), Errors>, Vec<PlacementMetadata>, CodegenOutput) {
    let (successful, failed): (Vec<_>, Vec<_>) = results.into_iter().partition(Result::is_ok);
    let (generated, placement_files): (Vec<_>, Vec<_>) = successful.into_iter().flatten().unzip();
    let placements = deduplicate_diagnostics(generated);
    let validation = both(check(path_errors), all(failed)).map(|_| ());
    let (features, feature_errors) =
        placements.iter().fold((FeatureTable::new(), Vec::new()), merge_features);
    let files = placement_files.into_iter().flatten().collect();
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
    (both(validation, check(feature_errors)).map(|_| ()), placements, output)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MemberKind {
    Property,
    Attribute,
}

type UnresolvedKey = (PathBuf, TagName, MemberKind, String, String);

fn unresolved_key(manifest: &Path, diagnostic: &Diagnostic) -> Option<UnresolvedKey> {
    let Diagnostic::Unresolved { tag, member, name, ty } = diagnostic else {
        return None;
    };
    let kind = match member {
        Member::Property => MemberKind::Property,
        Member::Attribute => MemberKind::Attribute,
    };
    Some((manifest.to_path_buf(), tag.clone(), kind, name.clone(), ty.clone()))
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
            crate::record(seen, key);
        },
    );
}

/// `placements` with each [`Diagnostic::Unresolved`] kept only in the first
/// placement of its manifest that has it, so several backends over one
/// manifest warn once.
fn deduplicate_diagnostics(placements: Vec<PlacementMetadata>) -> Vec<PlacementMetadata> {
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
    pub(crate) placements: Vec<PlacementMetadata>,
    /// What every placement wants, merged.
    pub(crate) output: CodegenOutput,
    write: BTreeMap<PathBuf, OutputSnapshot>,
    remove: BTreeMap<PathBuf, OutputSnapshot>,
}

impl WritePlan {
    /// Reads the target under `root` and reconciles `output` against it.
    fn reconcile(
        root: &Path,
        placements: Vec<PlacementMetadata>,
        output: CodegenOutput,
        managed_outputs: &[ManagedOutput],
    ) -> Result<Self, Errors> {
        let module_dirs = managed_outputs.iter().filter_map(|managed| match managed {
            ManagedOutput::SingleFile(_) => None,
            ManagedOutput::ModuleDir(dir) => Some(dir.as_path()),
        });
        let disk = write::target_disk_entries(root, module_dirs, &output.files)?;
        let foreign_file_conflicts = output
            .files
            .keys()
            .filter(|path| disk.get(*path) == Some(&write::Target::Foreign))
            .map(|path| ForeignFileConflict::new(managed_outputs, path))
            .map(|conflict| Error::Placement {
                path: match conflict.output {
                    ManagedOutput::SingleFile(path) | ManagedOutput::ModuleDir(path) => path,
                },
                problem: PlacementProblem::NotGenerated(root.join(conflict.path)),
            });
        check(foreign_file_conflicts.collect())?;
        // A listed sibling may have disappeared before it could be read.
        let planned = |path: &Path| output.files.contains_key(path);
        let (write, remove) = disk
            .into_iter()
            .filter_map(|(path, status)| match status {
                write::Target::Missing => planned(&path).then_some((path, OutputSnapshot::Missing)),
                write::Target::Changed(original) => Some((path, original)),
                write::Target::Unchanged | write::Target::Foreign => None,
            })
            .partition(|(path, _)| planned(path));
        Ok(Self { root: root.to_path_buf(), placements, output, write, remove })
    }

    /// The module directory of a placement, under the root.
    pub(crate) fn dir_of(&self, placement: &PlacementMetadata) -> PathBuf {
        self.root.join(placement.path.as_path())
    }

    /// Writes the files that differ and removes the stale ones.
    pub(crate) fn apply(&self) -> Result<(), Error> {
        let files = self
            .output
            .files
            .iter()
            .filter_map(|(path, text)| Some((path, text, *self.write.get(path)?)));
        write::apply(&self.root, files, &self.remove)
    }
}

fn feature_conflict_error(path: &Path, conflict: FeatureConflict) -> Error {
    Error::Write { path: path.to_path_buf(), source: std::io::Error::other(conflict) }
}

fn merge_features(
    (features, errors): (FeatureTable, Vec<Error>),
    placement: &PlacementMetadata,
) -> (FeatureTable, Vec<Error>) {
    let Some(incoming) = placement.feature_table().cloned() else {
        return (features, errors);
    };
    match features.clone().try_merge(incoming.clone()) {
        Ok(merged) => (merged, errors),
        Err(conflicts) => {
            let combined = FeatureTable::from_map(
                incoming.into_map().into_iter().chain(features.into_map()).collect(),
            );
            let feature_conflicts = conflicts
                .into_iter()
                .map(|conflict| feature_conflict_error(placement.path.as_path(), conflict));
            (combined, errors.into_iter().chain(feature_conflicts).collect())
        }
    }
}

/// Metadata retained after the file contents move into the output.
pub(crate) struct PlacementMetadata {
    manifest: PathBuf,
    path: RelativePath,
    destination: Destination,
    diagnostics: Vec<Diagnostic>,
    inputs: BTreeSet<Input>,
    package_json: Option<PathBuf>,
    #[cfg(feature = "tooling")]
    elements: Vec<Element>,
}

enum Destination {
    File,
    #[cfg(feature = "pretty")]
    Modules {
        features: Option<FeatureTable>,
    },
}

impl Destination {
    fn managed_output(&self, path: RelativePath) -> ManagedOutput {
        match self {
            Self::File => ManagedOutput::SingleFile(path.0),
            #[cfg(feature = "pretty")]
            Self::Modules { .. } => ManagedOutput::ModuleDir(path.0),
        }
    }
}

impl Placement {
    /// [`emit_module`], each error naming the manifest.
    fn generate(
        &self,
        path: RelativePath,
        #[cfg(feature = "pretty")] link: fn(&str) -> Link<'_>,
    ) -> ModuleResult<RustFile> {
        let manifest = self.elements.manifest_path();
        emit_module(
            self,
            path,
            #[cfg(feature = "pretty")]
            link,
        )
        .map_err(|errors| errors.map(|error| in_manifest(error, manifest)))
    }
}

fn emit_module(
    placement: &Placement,
    path: RelativePath,
    #[cfg(feature = "pretty")] link: fn(&str) -> Link<'_>,
) -> ModuleResult<RustFile> {
    #[cfg(feature = "pretty")]
    let split_modules = match placement.layout {
        Layout::File => None,
        Layout::Modules(gating) => Some((path.slashed(), gating)),
    };
    let source = placement.elements.generate_files(
        #[cfg(feature = "pretty")]
        split_modules
            .as_ref()
            .map(|(dir, gating)| ModuleLayout { link: link(dir), gating: *gating }),
    )?;
    let output = source.output;
    let (destination, files) = match placement.layout {
        Layout::File => (Destination::File, vec![(path.0.clone(), output.root)]),
        #[cfg(feature = "pretty")]
        Layout::Modules(_) => {
            let module_dir = path.as_path();
            let mod_rs = (module_dir.join("mod.rs"), output.root);
            let files = once(mod_rs)
                .chain(output.files.into_iter().map(|(name, file)| (module_dir.join(name), file)))
                .collect();
            let features = output.features.map(FeatureTable::from_map);
            (Destination::Modules { features }, files)
        }
    };
    let generated = PlacementMetadata {
        manifest: placement.elements.manifest_path().to_path_buf(),
        path,
        destination,
        diagnostics: output.diagnostics,
        inputs: source.inputs,
        package_json: source.package_json,
        #[cfg(feature = "tooling")]
        elements: source.elements,
    };
    Ok((generated, files))
}

/// `error` naming `manifest`; read, JSON and internal errors name their file already.
fn in_manifest(error: Error, manifest: &Path) -> Error {
    if matches!(error, Error::Json { .. } | Error::Read { .. } | Error::Internal { .. }) {
        error
    } else {
        Error::In { manifest: manifest.to_path_buf(), error: Box::new(error) }
    }
}

impl PlacementMetadata {
    /// The manifest as given.
    pub(crate) fn manifest(&self) -> &Path {
        &self.manifest
    }

    /// What went wrong without stopping generation.
    pub(crate) fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter()
    }

    /// This placement without the [`Diagnostic::Unresolved`] that `seen` already
    /// recorded for its manifest.
    fn without_repeats(self, seen: &mut crate::Seen<UnresolvedKey>) -> Self {
        let manifest = &self.manifest;
        let diagnostics: Vec<Diagnostic> = self
            .diagnostics
            .into_iter()
            .filter(|diagnostic| is_unseen(manifest, diagnostic, seen))
            .collect();
        record_unresolved(manifest, &diagnostics, seen);
        Self { diagnostics, ..self }
    }

    /// The feature table, for a feature layout only.
    pub(crate) const fn feature_table(&self) -> Option<&FeatureTable> {
        match &self.destination {
            #[cfg(feature = "pretty")]
            Destination::Modules { features } => features.as_ref(),
            Destination::File => None,
        }
    }

    /// The files generation read besides the manifest: the package.json, the
    /// `.d.ts` files, the lock and the cached package.json files.
    fn additional_inputs(&self) -> impl Iterator<Item = Input> {
        self.package_json
            .iter()
            .map(|path| Input::Project { path: path.clone() })
            .chain(self.inputs.iter().cloned())
    }
}

/// Every bad path of the placements, and every placement that overlaps an
/// earlier one.
fn path_errors(parsed: &[ParsedPlacement<'_>]) -> Vec<Error> {
    parsed
        .iter()
        .enumerate()
        .flat_map(|(index, (placement, path_result))| match path_result {
            Err(problem) => {
                vec![Error::Placement { path: placement.path.clone(), problem: problem.clone() }]
            }
            Ok(path) => parsed
                .iter()
                .take(index)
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

/// The single-file source and tooling data of a [`GeneratedModule`].
#[derive(Debug)]
pub(crate) struct ModuleParts {
    /// The elements the module emits, under their renamed tags.
    #[cfg(feature = "tooling")]
    pub(crate) elements: Vec<Element>,
    /// The rendered single-file source (`Send + Sync`).
    pub(crate) module_source: String,
}

impl GeneratedModule {
    /// The elements the module emits, under their renamed tags.
    #[cfg(feature = "tooling")]
    pub(crate) fn elements(&self) -> &[Element] {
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
#[derive(Debug, Clone)]
struct CountingGenerator {
    inner: Elements<sofi_codegen::Html>,
    generation_count: Arc<AtomicUsize>,
}

#[cfg(test)]
impl CountingGenerator {
    fn manifest_path(&self) -> &Path {
        &self.inner.manifest
    }

    fn generate_files(
        &self,
        #[cfg(feature = "pretty")] split: Option<ModuleLayout<'_>>,
    ) -> Result<GeneratedSource, Errors> {
        self.generation_count.fetch_add(1, Ordering::SeqCst);
        self.inner.generate_source(
            #[cfg(feature = "pretty")]
            split,
        )
    }
}

#[cfg(test)]
fn counted_placement(path: &str, generation_count: &Arc<AtomicUsize>) -> Codegen {
    let inner = Elements::from_manifest_json(BUTTON);
    let elements = PlacementElements::Counting(CountingGenerator {
        inner,
        generation_count: Arc::clone(generation_count),
    });
    let placement = Placement { path: path.into(), layout: Layout::File, elements };
    Codegen { placements: vec![placement], warnings: Warnings::Emit }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        iter::once,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use sofi_codegen::Html;
    #[cfg(feature = "pretty")]
    use sofi_codegen::engine::Link;
    use sofi_test_common::fixture;
    use sofi_types::{
        codegen::{CodegenOutput, Diagnostic, Error, Errors},
        reconcile::ManagedOutput,
    };

    use crate::plan::{
        elements::Elements,
        placement::{
            BUTTON, Codegen, Destination, Formatter, HeaderFormat, PlacementMetadata, RelativePath,
            WritePlan, counted_placement, deduplicate_diagnostics,
        },
    };

    // Exercise placement and validation without starting a rustfmt process.
    fn generated(plan: &Codegen) -> Result<CodegenOutput, Errors> {
        plan.output_for(HeaderFormat::Included).map(|(output, _)| output)
    }

    #[cfg(feature = "pretty")]
    #[rstest::rstest]
    #[case::unchanged(None)]
    #[case::changed(Some("// Generated by sofi\n// stale"))]
    fn a_differently_cased_sibling_cannot_remove_a_planned_module(#[case] old: Option<&str>) {
        let dir = tempfile::tempdir().unwrap();
        let plan = Codegen::modules("ui", Elements::<Html>::from_manifest_json(BUTTON));
        let generated = plan.write_to(dir.path()).unwrap();
        let path = dir.path().join("ui/mod.rs");
        let alias = dir.path().join("ui/MOD.rs");
        let expected = &generated.files[Path::new("ui/mod.rs")];
        fixture::remove_conflict(&path).unwrap();
        fixture::write(alias, old.unwrap_or(expected)).unwrap();
        plan.write_to(dir.path()).unwrap();
        assert_eq!(fixture::read_text(path).unwrap(), *expected);
        assert_eq!(fixture::entries(dir.path().join("ui")).unwrap().len(), generated.files.len());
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
        let outputs = [ManagedOutput::SingleFile(path.clone())];
        let plan = |output| WritePlan::reconcile(dir.path(), vec![], output, &outputs).unwrap();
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
            crate::files::bounded::read_text_bytes(&dir.path().join(&path)).unwrap_err().kind(),
            std::io::ErrorKind::FileTooLarge
        );
        let file = dir.path().join(&path);
        fixture::mark_unchanged(&file).unwrap();
        let repeated = plan(changed.output);
        repeated.apply().unwrap();
        assert!(fixture::still_marked(&file).unwrap());

        let smaller = Codegen::file(&path, Elements::<Html>::from_manifest_json(BUTTON));
        let output = smaller.write_to(dir.path()).unwrap();
        assert!(crate::files::output::unchanged(&file, output.files[&path].as_bytes()).unwrap());
    }

    #[cfg(feature = "tooling")]
    #[test]
    fn custom_data_follows_placement_order_and_emitted_tags() {
        let button = Elements::<Html>::from_manifest_json(BUTTON);
        let renamed = |rule: &str| button.clone().rename([rule.parse().unwrap()]);
        let plan = Codegen::from([
            Codegen::file("z.rs", renamed("sl-button=z-button")),
            #[cfg(feature = "pretty")]
            Codegen::modules("middle", renamed("sl-button=m-button")),
            #[cfg(feature = "pretty")]
            Codegen::features("first", renamed("sl-button=f-button")),
            Codegen::file("a.rs", renamed("sl-button=a-button")),
        ]);
        let (output, data) = plan.output_with_custom_data().unwrap();
        let tags: Vec<_> = data.0.iter().map(|item| item.tag.as_str()).collect();
        #[cfg(feature = "pretty")]
        assert_eq!(tags, ["z-button", "m-button", "f-button", "a-button"]);
        #[cfg(not(feature = "pretty"))]
        assert_eq!(tags, ["z-button", "a-button"]);
        assert!(data.0.iter().all(|item| item.description.as_deref() == Some("A button.")));
        let expected = plan.output().unwrap();
        assert_eq!(output.files, expected.files);
        assert_eq!(output.features, expected.features);
        assert_eq!(output.inputs, expected.inputs);
        assert_eq!(output.diagnostics, expected.diagnostics);
    }

    #[test]
    fn the_output_generates_each_placement_once() {
        let generation_count = Arc::new(AtomicUsize::new(0));
        let plan: Codegen =
            ["a.rs", "b.rs"].map(|path| counted_placement(path, &generation_count)).into();

        let output = generated(&plan).unwrap();

        assert_eq!(
            output.files.keys().map(PathBuf::as_path).collect::<Vec<_>>(),
            [Path::new("a.rs"), Path::new("b.rs")]
        );
        assert_eq!(generation_count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn bad_path_placements_skip_codegen_but_report_errors_and_keep_manifests() {
        let generation_count = Arc::new(AtomicUsize::new(0));
        let plan: Codegen = ["/abs.rs", "../up.rs", "", "ok.rs"]
            .map(|path| counted_placement(path, &generation_count))
            .into();

        #[cfg(feature = "pretty")]
        let results = plan.generate_placements(HeaderFormat::Included, |_| Link::Mod);
        #[cfg(not(feature = "pretty"))]
        let results = plan.generate_placements(HeaderFormat::Included);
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
        let m1 = Elements::<Html>::from_manifest_json(
            r#"{"modules":[{"path":"a.js","declarations":[
                {"name":"A","customElement":true,"tagName":"x-a","dependencies":["x-b"]},
                {"name":"B","customElement":true,"tagName":"x-b"}
            ]}]}"#,
        );
        let m2 = Elements::<Html>::from_manifest_json(
            r#"{"modules":[{"path":"a.js","declarations":[
                {"name":"A","customElement":true,"tagName":"x-a"}
            ]}]}"#,
        );

        let idempotent =
            Codegen::from([Codegen::features("a", m1.clone()), Codegen::features("b", m1.clone())]);
        assert_eq!(generated(&idempotent).unwrap().features["x-a"], ["x-b"]);

        let conflicting = Codegen::from([Codegen::features("a", m1), Codegen::features("b", m2)]);
        let errors = generated(&conflicting).unwrap_err();
        let diagnostics: Vec<_> =
            errors.iter().map(|error| (error.diagnostic_code(), error.diagnostic_path())).collect();
        assert_eq!(diagnostics, [("SOFI0519", Some(Path::new("b")))]);
        let err = errors.to_string();
        assert!(err.contains("x-a"), "{err}");
        assert!(err.contains("conflicts"), "{err}");
    }

    fn test_placement(
        manifest: &str,
        path: &str,
        diagnostics: Vec<Diagnostic>,
    ) -> PlacementMetadata {
        PlacementMetadata {
            manifest: PathBuf::from(manifest),
            path: RelativePath(PathBuf::from(path)),
            destination: Destination::File,
            diagnostics,
            inputs: BTreeSet::new(),
            package_json: None,
            #[cfg(feature = "tooling")]
            elements: Vec::new(),
        }
    }

    #[test]
    fn deduplicate_diagnostics_keeps_first_per_manifest_and_keeps_other_diagnostics() {
        let unresolved =
            Elements::<Html>::from_manifest_json(BUTTON).generate().unwrap().diagnostics;
        assert_ne!(unresolved.len(), 0);
        let unused = Diagnostic::UnusedRename { from: "x-*".to_owned() };
        let with_unused: Vec<Diagnostic> =
            unresolved.iter().cloned().chain(once(unused.clone())).collect();

        let placements: Vec<PlacementMetadata> = (0..20)
            .map(|i| test_placement("a.json", &format!("a_{i}.rs"), with_unused.clone()))
            .chain(once(test_placement("b.json", "b.rs", unresolved.clone())))
            .collect();

        let deduped = deduplicate_diagnostics(placements);
        assert_eq!(deduped[0].diagnostics.len(), unresolved.len() + 1);
        assert!(deduped[1..20].iter().all(|p| p.diagnostics == vec![unused.clone()]));
        assert_eq!(deduped[20].diagnostics, unresolved);
    }

    #[test]
    fn formatter_failure_reports_internal_error_with_real_manifest_path() {
        let mut elements = Elements::<Html>::from_manifest_json(BUTTON);
        elements.manifest = PathBuf::from("kit/custom-elements.json");
        let plan = Codegen::file("ui.rs", elements);
        #[cfg(feature = "pretty")]
        let prepared = plan.prepare_placements(|_| Link::Mod);
        #[cfg(not(feature = "pretty"))]
        let prepared = plan.prepare_placements();
        let mut formatter = Formatter::Failed(Arc::new(std::io::Error::other("rustfmt failed")));
        let errors = prepared
            .render_files(&mut formatter)
            .results
            .into_iter()
            .next()
            .unwrap()
            .err()
            .unwrap();
        let error = errors.iter().next().unwrap();
        assert_eq!(error.diagnostic_code(), "SOFI0512");
        assert_eq!(error.diagnostic_path(), Some(Path::new("kit/custom-elements.json")));
        assert!(matches!(
            error,
            Error::Internal { manifest, .. } if manifest == Path::new("kit/custom-elements.json")
        ));
    }
}
