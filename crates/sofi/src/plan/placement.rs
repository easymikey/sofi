//! Places generated [`Elements`] modules under an output root via [`Codegen`].
use std::{
    collections::{BTreeMap, BTreeSet},
    iter::once,
    path::{Component, Path, PathBuf},
};

use sofi_types::{
    codegen::{CodegenOutput, Diagnostic, Error, Errors, Input, PlacementProblem},
    element::TagName,
    paths::{normal, overlap},
};

use crate::{
    build_host,
    error::{all, both, check},
    files::{stage::OutputSnapshot, write},
    plan::elements::Elements,
};

/// Maps one or more [`Elements`] plans to relative output paths.
///
/// Plans combine via [`FromIterator`] or `From<[Codegen; N]>`. Use [`Self::run`] under
/// Cargo or [`Self::output`] to collect the same files in memory.
///
/// # Examples
///
/// ```no_run
/// use sofi::{Codegen, maud::Elements};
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
    elements: Elements,
}

impl Codegen {
    /// Places `elements` as a single Rust module file at `path`.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::Codegen::file("ui.rs", sofi::maud::Elements::new("kit.json"));
    /// # let _ = plan;
    /// ```
    pub fn file(path: impl Into<PathBuf>, elements: Elements) -> Self {
        Self::file_path(&path.into(), elements)
    }

    pub(crate) fn file_path(path: &Path, elements: Elements) -> Self {
        Self {
            warnings: Warnings::Emit,
            placements: vec![Placement { path: normal(path), elements }],
        }
    }

    /// Suppresses manifest diagnostics during [`Self::run`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// sofi::Codegen::file("ui.rs", sofi::maud::Elements::new("kit.json")).quiet().run()
    /// # }
    /// ```
    pub fn quiet(self) -> Self {
        Self { warnings: Warnings::Suppress, ..self }
    }

    /// Writes the plan into Cargo's `OUT_DIR` and emits `cargo::rerun-if-changed=` and warnings.
    ///
    /// # Errors
    ///
    /// Returns [`Error::OutDir`] when `OUT_DIR` is unset, or [`Errors`] for placement,
    /// generation, staging, or Cargo output failures.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// sofi::Codegen::file("ui.rs", sofi::maud::Elements::new("kit.json")).run()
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
    /// let out = sofi::Codegen::file("ui.rs", sofi::maud::Elements::new("kit.json")).output()?;
    /// assert!(out.files.contains_key(Path::new("ui.rs")));
    /// # Ok(())
    /// # }
    /// ```
    pub fn output(&self) -> Result<CodegenOutput, Errors> {
        self.generate_placements().into_output()
    }

    /// Generates independent plans in memory in input order.
    ///
    /// # Errors
    ///
    /// Each result reports the same problems as [`Self::output`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// use sofi::{Codegen, maud::Elements};
    /// let jobs = ["a.json", "b.json"].map(|path| Codegen::file("ui.rs", Elements::new(path)));
    /// for result in Codegen::outputs(jobs) {
    ///     let output = result?;
    ///     assert_eq!(output.files.len(), 1);
    /// }
    /// # Ok(()) }
    /// ```
    #[cfg(feature = "build")]
    pub fn outputs(
        plans: impl IntoIterator<Item = Self>,
    ) -> impl Iterator<Item = Result<CodegenOutput, Errors>> {
        plans.into_iter().map(|plan| plan.output())
    }

    /// Checks paths and generates each valid placement, collecting errors across the batch.
    pub(crate) fn generate_placements(&self) -> Batch {
        let parsed: Vec<ParsedPlacement<'_>> = self
            .placements
            .iter()
            .map(|placement| (placement, checked_path(&placement.path)))
            .collect();
        let path_errors = path_errors(&parsed);
        let results = parsed
            .into_iter()
            .filter_map(|(placement, path)| Some(placement.generate(path.ok()?)))
            .collect();
        Batch {
            manifests: self
                .placements
                .iter()
                .map(|placement| placement.elements.manifest.clone())
                .collect(),
            path_errors,
            results,
        }
    }
}

type ParsedPlacement<'a> = (&'a Placement, Result<RelativePath, PlacementProblem>);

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
pub(crate) struct Batch {
    /// The manifest of every placement, generated or not.
    pub(crate) manifests: Vec<PathBuf>,
    path_errors: Vec<Error>,
    results: Vec<ModuleResult>,
}

type ModuleResult = Result<(PlacementMetadata, (PathBuf, String)), Errors>;

impl Batch {
    fn into_output(self) -> Result<CodegenOutput, Errors> {
        let (validation, output) = merge_placements(self);
        validation.map(|()| output)
    }

    /// Reports placement, generation and output errors together before staging any writes.
    pub(crate) fn plan_writes(
        self,
        root: Result<impl AsRef<Path>, Error>,
    ) -> Result<WritePlan, Errors> {
        match root {
            Ok(dir) => self.plan_writes_at(Ok(dir.as_ref())),
            Err(error) => self.plan_writes_at(Err(error)),
        }
    }

    fn plan_writes_at(self, root: Result<&Path, Error>) -> Result<WritePlan, Errors> {
        let (validation, output) = merge_placements(self);
        let writes = root.map_err(Errors::from).and_then(|dir| WritePlan::new(dir, output));
        both(validation, writes).map(|((), plan)| plan)
    }
}

/// Keep successful placements for target validation even when others failed.
fn merge_placements(
    Batch { results, path_errors, .. }: Batch,
) -> (Result<(), Errors>, CodegenOutput) {
    let (successful, failed): (Vec<_>, Vec<_>) = results.into_iter().partition(Result::is_ok);
    let (generated, files) = successful.into_iter().flatten().unzip();
    let placements = deduplicate_diagnostics(generated);
    let validation = both(check(path_errors), all(failed)).map(|_| ());
    let inputs = placements
        .iter()
        .flat_map(|placement| {
            once(Input::Project { path: placement.manifest.clone() })
                .chain(placement.additional_inputs())
        })
        .collect();
    let diagnostics = placements
        .into_iter()
        .flat_map(|placement| {
            placement
                .diagnostics
                .into_iter()
                .map(move |diagnostic| (placement.manifest.clone(), diagnostic))
        })
        .collect();
    (validation, CodegenOutput { files, diagnostics, inputs })
}

type UnresolvedKey = (PathBuf, TagName, String, String);

fn unresolved_key(manifest: &Path, diagnostic: &Diagnostic) -> Option<UnresolvedKey> {
    let Diagnostic::Unresolved { tag, name, ty, .. } = diagnostic else {
        return None;
    };
    Some((manifest.to_path_buf(), tag.clone(), name.clone(), ty.clone()))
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
/// placement of its manifest that has it, so several bindings for one
/// manifest warn once.
fn deduplicate_diagnostics(placements: Vec<PlacementMetadata>) -> Vec<PlacementMetadata> {
    placements
        .into_iter()
        .scan(crate::Seen::default(), |seen, placement| Some(placement.without_repeats(seen)))
        .collect()
}

/// Files to publish, with a snapshot of each original for the final conflict check.
pub(crate) struct WritePlan {
    root: PathBuf,
    pub(crate) output: CodegenOutput,
    write: BTreeMap<PathBuf, OutputSnapshot>,
}

impl WritePlan {
    fn new(root: &Path, output: CodegenOutput) -> Result<Self, Errors> {
        let write = write::target_disk_entries(root, &output.files)?;
        Ok(Self { root: root.to_path_buf(), output, write })
    }

    pub(crate) fn apply(&self) -> Result<(), Error> {
        let files = self
            .output
            .files
            .iter()
            .filter_map(|(path, text)| Some((path, text, *self.write.get(path)?)));
        write::apply(&self.root, files)
    }
}

/// Metadata retained after the file contents move into the output.
struct PlacementMetadata {
    manifest: PathBuf,
    diagnostics: Vec<Diagnostic>,
    inputs: BTreeSet<Input>,
    package_json: Option<PathBuf>,
}

impl Placement {
    fn generate(&self, path: RelativePath) -> ModuleResult {
        let manifest = &self.elements.manifest;
        let source = self
            .elements
            .generate_source(path.as_path().to_str().unwrap_or_default())
            .map_err(|errors| errors.map(|error| in_manifest(error, manifest)))?;
        let metadata = PlacementMetadata {
            manifest: manifest.clone(),
            diagnostics: source.output.diagnostics,
            inputs: source.inputs,
            package_json: source.package_json,
        };
        Ok((metadata, (path.0, source.output.root.included())))
    }
}

/// `error` naming `manifest`; read and JSON errors name their file already.
fn in_manifest(error: Error, manifest: &Path) -> Error {
    if matches!(error, Error::Json { .. } | Error::Read { .. }) {
        error
    } else {
        Error::In { manifest: manifest.to_path_buf(), error: Box::new(error) }
    }
}

impl PlacementMetadata {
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

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        iter::once,
        path::PathBuf,
    };

    use sofi_test_common::fixture;
    use sofi_types::codegen::{CodegenOutput, Diagnostic};

    use crate::plan::{
        elements::Elements,
        placement::{Codegen, PlacementMetadata, WritePlan, deduplicate_diagnostics},
    };

    const BUTTON: &str = include_str!("../../../../tests/fixtures/button.json");

    #[test]
    fn repeated_writes_at_and_above_the_input_limit_leave_identical_outputs_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = PathBuf::from("large.rs");
        let limit = 64 * 1024 * 1024;
        let text = " ".repeat(limit);
        let at_limit = CodegenOutput {
            files: BTreeMap::from([(path.clone(), text)]),
            ..CodegenOutput::default()
        };
        let plan = |output| WritePlan::new(dir.path(), output).unwrap();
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

        let smaller = Codegen::file(&path, Elements::from_manifest_json(BUTTON));
        let replacement = plan(smaller.output().unwrap());
        replacement.apply().unwrap();
        assert!(
            crate::files::output::unchanged(&file, replacement.output.files[&path].as_bytes())
                .unwrap()
        );
    }

    #[test]
    fn bad_path_placements_skip_codegen_but_report_errors_and_keep_manifests() {
        let plan: Codegen = ["/abs.rs", "../up.rs", "", "ok.rs"]
            .map(|path| Codegen::file(path, Elements::new("missing.json")))
            .into();

        let results = plan.generate_placements();
        assert_eq!(results.manifests.len(), 4);
        let errors = results.into_output().unwrap_err();
        assert_eq!(errors.iter().filter(|e| matches!(e, crate::Error::Read { .. })).count(), 1);
        let err = errors.to_string();
        assert!(err.contains(r#"cannot place "/abs.rs""#), "{err}");
        assert!(err.contains(r#"cannot place "../up.rs""#), "{err}");
        assert!(err.contains(r#"cannot place """#), "{err}");
    }

    fn test_placement(manifest: &str, diagnostics: Vec<Diagnostic>) -> PlacementMetadata {
        PlacementMetadata {
            manifest: PathBuf::from(manifest),
            diagnostics,
            inputs: BTreeSet::new(),
            package_json: None,
        }
    }

    #[test]
    fn deduplicate_diagnostics_keeps_first_per_manifest_and_keeps_other_diagnostics() {
        let unresolved = Elements::from_manifest_json(BUTTON).generate().unwrap().diagnostics;
        assert_ne!(unresolved.len(), 0);
        let unused = Diagnostic::UnusedGlob { glob: "x-*".to_owned(), closest: None };
        let with_unused: Vec<Diagnostic> =
            unresolved.iter().cloned().chain(once(unused.clone())).collect();

        let placements: Vec<PlacementMetadata> = (0..20)
            .map(|_| test_placement("a.json", with_unused.clone()))
            .chain(once(test_placement("b.json", unresolved.clone())))
            .collect();

        let deduped = deduplicate_diagnostics(placements);
        assert_eq!(deduped[0].diagnostics.len(), unresolved.len() + 1);
        assert!(deduped[1..20].iter().all(|p| p.diagnostics == vec![unused.clone()]));
        assert_eq!(deduped[20].diagnostics, unresolved);
    }
}
