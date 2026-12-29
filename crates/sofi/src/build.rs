//! Cargo-driven bindings and self-contained browser assets, generated in process.

pub mod bundle;
mod catalog;
mod digests;
mod emit;
mod error;
pub use error::BuildError;
pub(crate) mod project;

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

use catalog::Component;
use graviola::hashing::{Hash as _, Sha256};
use serde::{Deserialize, Serialize};
pub use sofi_codegen::OutputMode;
use sofi_core::config::BudgetError;

use crate::{
    build_host, files::write::link_under, packages::Cache, plan::elements::Elements,
    used::UsedMentions,
};

/// Applies a library's configured selection, names and types to an element plan.
/// Paths in `settings` must already be resolved against the configuration directory.
///
/// # Examples
/// ```
/// let settings = Default::default();
/// let _plan = sofi::build::configured_elements(sofi::maud::Elements::new("elements.json"), &settings);
/// ```
pub fn configured_elements(
    elements: Elements,
    settings: &sofi_core::config::LibraryOptions,
) -> Elements {
    let elements =
        elements.only(settings.only.iter().cloned()).except(settings.except.iter().cloned());
    let elements = settings.types.iter().fold(elements, Elements::types);
    let elements = settings.tokens.iter().fold(elements, Elements::tokens_from);
    settings.strip_prefix.iter().fold(elements, Elements::strip_prefix)
}

/// Builds the project's used JS bundle, embedded assets and bindings under Cargo's `OUT_DIR`.
///
/// Always generates plain assets. The `axum` feature is an alias for `build`:
/// Cargo can enable it for unrelated build dependencies. To generate a router,
/// migrate to [`sync_axum`].
///
/// When pinned npm packages are missing from the local cache and neither
/// `CARGO_NET_OFFLINE` nor `SOFI_OFFLINE` is enabled, this invokes `sofi fetch`
/// automatically (honoring `SOFI_BIN`) before retrying the build.
///
/// # Errors
/// Returns a diagnostic for invalid configuration, missing pins, code generation, bundling or I/O.
///
/// # Examples
/// ```no_run
/// fn main() -> Result<(), sofi::build::BuildError> {
///     sofi::build::sync()
/// }
/// ```
pub fn sync() -> Result<(), BuildError> {
    sync_cargo(OutputMode::Plain)
}

/// Builds the same bundle as [`sync`] with a `router()`.
///
/// Add `axum` 0.8 to the application's dependencies. The reload route and
/// browser script are enabled only in builds with debug assertions.
/// Automatically invokes `sofi fetch` for missing cached pins when online.
///
/// # Errors
/// Returns a diagnostic for invalid configuration, missing pins, code generation, bundling or I/O.
///
/// # Examples
/// ```no_run
/// fn main() -> Result<(), sofi::build::BuildError> {
///     sofi::build::sync_axum()
/// }
/// ```
pub fn sync_axum() -> Result<(), BuildError> {
    sync_cargo(OutputMode::Axum)
}

/// Builds the bundle using `sofi.toml` and `sofi.lock` at `workspace_root`.
///
/// # Errors
/// Returns [`BuildError`] if Cargo output, package resolution or generation fails.
///
/// # Examples
/// ```no_run
/// sofi::build::sync_at(std::path::Path::new(".."))?;
/// # Ok::<(), sofi::build::BuildError>(())
/// ```
pub fn sync_at(workspace_root: &Path) -> Result<(), BuildError> {
    sync_cargo_at(workspace_root, OutputMode::Plain)
}

fn sync_cargo(mode: OutputMode) -> Result<(), BuildError> {
    let root = build_host::env_path("CARGO_MANIFEST_DIR")
        .ok_or(BuildError::Environment("CARGO_MANIFEST_DIR"))?;
    sync_cargo_at(&root, mode)
}

fn sync_cargo_at(root: &Path, mode: OutputMode) -> Result<(), BuildError> {
    let out = build_host::env_path("OUT_DIR").ok_or(BuildError::Environment("OUT_DIR"))?;
    let mut cargo = build_host::cargo_output();
    sync_cargo_to(root, &out, mode, &mut cargo)
}

fn sync_cargo_to(
    root: &Path,
    out: &Path,
    mode: OutputMode,
    cargo: &mut dyn io::Write,
) -> Result<(), BuildError> {
    match sync_bundle_to(root, out, mode, Some(cargo)) {
        Err(BuildError::MissingPackage(missing)) => {
            retry_cargo_after_fetch((root, out), mode, cargo, missing)
        }
        result => result,
    }
}

fn retry_cargo_after_fetch(
    (root, out): (&Path, &Path),
    mode: OutputMode,
    cargo: &mut dyn io::Write,
    missing: sofi_types::package_name::PackageId,
) -> Result<(), BuildError> {
    let config = Path::new("sofi.toml");
    match build_host::fetch_pinned_packages(root, config)? {
        build_host::FetchAttempt::Fetched => sync_bundle_to(root, out, mode, Some(cargo)),
        build_host::FetchAttempt::Failed(detail) if !detail.is_empty() => {
            Err(BuildError::InvalidInput(format!(
                "Package {missing} not in cache and `sofi fetch` failed: {detail}"
            )))
        }
        build_host::FetchAttempt::Offline
        | build_host::FetchAttempt::MissingCli
        | build_host::FetchAttempt::Failed(_) => Err(BuildError::MissingPackage(missing)),
    }
}

/// Builds into `out` using the user cache and an explicit serving mode.
///
/// Both the CLI and embedded builds use this entry point. Pass a writer to emit
/// Cargo watches and warnings, including on fingerprint hits.
/// A tool built for Maud 0.27 selects 0.28 when the consumer's Cargo manifest
/// or workspace lockfile requests 0.28 without 0.27.
///
/// # Errors
/// Returns a build diagnostic for invalid inputs, generation failures or I/O errors.
///
/// # Examples
/// ```no_run
/// use std::{io, path::Path};
/// use sofi::build::{OutputMode, sync_bundle};
/// sync_bundle(Path::new("."), Path::new("target/ui"), OutputMode::Plain, None::<&mut io::Sink>)?;
/// # Ok::<(), sofi::build::BuildError>(())
/// ```
pub fn sync_bundle<W: io::Write>(
    root: &Path,
    out: &Path,
    mode: OutputMode,
    cargo: Option<&mut W>,
) -> Result<(), BuildError> {
    let cargo: Option<&mut dyn io::Write> = match cargo {
        Some(writer) => Some(writer),
        None => None,
    };
    sync_bundle_to(root, out, mode, cargo)
}

fn sync_bundle_to(
    root: &Path,
    out: &Path,
    mode: OutputMode,
    cargo: Option<&mut dyn io::Write>,
) -> Result<(), BuildError> {
    let (cache, inputs) = cache_inputs(build_host::env_path);
    let result = sync_project(root, out, cache.as_ref(), mode)?;
    let Some(cargo) = cargo else { return Ok(()) };
    inputs.into_iter().try_for_each(|key| writeln!(cargo, "cargo:rerun-if-env-changed={key}"))?;
    for warning in result.warnings {
        writeln!(cargo, "cargo:warning={}", warning.replace(['\r', '\n'], " "))?;
    }
    write_cargo_watches(cargo, &result.watches)?;
    Ok(())
}

fn write_cargo_watches(cargo: &mut dyn io::Write, watches: &BTreeSet<PathBuf>) -> io::Result<()> {
    // A missing directory makes Cargo dirty forever. Watch its parent until it appears.
    let watches = watches
        .iter()
        .map(|path| {
            path.ancestors()
                .find(|ancestor| crate::files::bounded::exists(ancestor))
                .unwrap_or(path)
        })
        .collect::<BTreeSet<_>>();
    watches.into_iter().try_for_each(|path| {
        let value = build_host::watch_path(path)?;
        writeln!(cargo, "cargo:rerun-if-changed={value}")
    })
}

/// Builds the project's used bundle with a `router()` into Cargo's `OUT_DIR`
/// and prints the corresponding `cargo:rerun-if-*` directives.
///
/// Use this as a one-line `build.rs` entry point when `sofi.toml` or source templates
/// live at `workspace_root` (for example in a Cargo workspace).
///
/// # Errors
/// Returns a diagnostic if `OUT_DIR` is missing/empty or if building or writing directives fails.
///
/// # Examples
/// ```no_run
/// fn main() -> Result<(), sofi::build::BuildError> {
///     sofi::build::sync_axum_at(std::path::Path::new("."))
/// }
/// ```
pub fn sync_axum_at(workspace_root: &Path) -> Result<(), BuildError> {
    sync_cargo_at(workspace_root, OutputMode::Axum)
}

#[derive(Debug)]
struct SyncResult {
    watches: BTreeSet<PathBuf>,
    warnings: Vec<String>,
}

fn sync_project(
    root: &Path,
    out: &Path,
    cache: Option<&Cache>,
    mode: OutputMode,
) -> Result<SyncResult, BuildError> {
    let at = |path: &Path, source| BuildError::Path { path: path.into(), source };
    crate::files::bounded::create_dir_all(out).map_err(|e| at(out, e))?;
    let out = crate::files::bounded::canonicalize(out).map_err(|e| at(out, e))?;
    let root = crate::files::bounded::canonicalize(root).map_err(|e| at(root, e))?;
    let (mut project, fingerprint) =
        project::load(&root, &out, cache, &project::ToolIdentity::current(mode)?)?;
    let mentions = project::mentions(&project)?;
    let state_path = safe_destination(&out, Path::new("sofi-fingerprint.txt"))?;
    let previous: Option<BundleState> = match crate::files::bounded::read_text_bytes(&state_path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        result => serde_json::from_slice(&result.map_err(|e| at(&state_path, e))?).ok(),
    };
    let inputs = ReuseInputs {
        fingerprint_key: &fingerprint.key,
        bindings_module: Path::new(&project.module),
        mentions: &mentions,
        artifacts: artifact_state(previous.as_ref(), &out),
        bundle_inputs: bundle_inputs_state(previous.as_ref(), &fingerprint.facts),
    };
    if let BundleDecision::Reuse(BundleSizes { js, css }) =
        bundle_decision(previous.as_ref(), inputs)
    {
        project.budget.check(js, css)?;
        let warnings =
            previous.as_ref().map(|state| state.warnings(&project, &mentions)).unwrap_or_default();
        let watches = previous
            .iter()
            .flat_map(|state| state.bundle_inputs.keys().cloned())
            .chain(fingerprint.watches)
            .collect();
        return Ok(SyncResult { watches, warnings });
    }
    let registry = bundle::registry::preloaded(
        std::mem::take(&mut project.cached),
        std::mem::take(&mut project.packages),
        std::mem::take(&mut project.entry_files),
    )
    .map_err(preload_error)?;
    let generated = catalog::generate(&project, cache, &registry)?;
    let selected = catalog::select(&generated.components, &mentions);
    let (js, bundle_inputs) = {
        let entries: BTreeSet<_> = selected.iter().map(catalog::Selected::module).collect();
        bundle::link::bundle_entries_with_inputs(
            &registry,
            entries.into_iter(),
            bundle::link::Delivery::Components(project.css),
        )?
    };
    drop(registry);
    // Publish exactly the stylesheet bytes that passed the budget.
    let styles = emit::styles(&project)?;
    let css = styles.values().try_fold(0usize, |total, style| {
        total.checked_add(style.len()).ok_or(BudgetError::Overflow)
    })?;
    project.budget.check(js.code.len(), css)?;
    // A failed publish must not leave the old fingerprint certifying partly replaced files.
    if let Some(old) = &previous {
        write_changed(&state_path, &serde_json::to_vec(&old.invalidated())?)?;
    }
    let outputs = emit::write(&out, &project, &generated, (&js, styles))?;
    let warnings = sync_warnings(&selected, &generated.components, &project, &mentions);
    let state = BundleState {
        inputs: fingerprint.key,
        components: generated.components,
        selected,
        outputs,
        bundle_inputs,
    };
    previous
        .iter()
        .flat_map(|old| old.outputs.difference(&state.outputs))
        .filter(|p| p.starts_with("sofi-assets"))
        .try_for_each(|path| remove_stale(&out, path))?;
    write_changed(&state_path, &serde_json::to_vec(&state)?)?;
    let watches =
        fingerprint.watches.into_iter().chain(state.bundle_inputs.keys().cloned()).collect();
    Ok(SyncResult { watches, warnings })
}

#[derive(Serialize, Deserialize)]
struct BundleState {
    inputs: String,
    components: Vec<Component>,
    selected: BTreeSet<catalog::Selected>,
    outputs: BTreeSet<PathBuf>,
    #[serde(default)]
    bundle_inputs: BTreeMap<PathBuf, String>,
}

#[derive(Serialize)]
struct InvalidatedState<'a> {
    inputs: &'static str,
    components: &'a [Component],
    selected: &'a BTreeSet<catalog::Selected>,
    outputs: &'a BTreeSet<PathBuf>,
    bundle_inputs: &'a BTreeMap<PathBuf, String>,
}

impl BundleState {
    fn invalidated(&self) -> InvalidatedState<'_> {
        InvalidatedState {
            inputs: "",
            components: &self.components,
            selected: &self.selected,
            outputs: &self.outputs,
            bundle_inputs: &self.bundle_inputs,
        }
    }

    fn warnings(&self, project: &project::Project, mentions: &UsedMentions) -> Vec<String> {
        sync_warnings(&self.selected, &self.components, project, mentions)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct BundleSizes {
    js: usize,
    css: usize,
}

fn artifact_state(previous: Option<&BundleState>, out: &Path) -> Option<BundleSizes> {
    previous?
        .outputs
        .iter()
        .try_fold(BundleSizes::default(), |sizes, relative| add_artifact(sizes, out, relative))
}

fn add_artifact(sizes: BundleSizes, out: &Path, relative: &Path) -> Option<BundleSizes> {
    let metadata =
        safe_destination(out, relative).and_then(crate::files::bounded::metadata).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let len = usize::try_from(metadata.len()).ok()?;
    // Only the generated entry lives directly under sofi-assets; package JS is a copy.
    match relative.extension().and_then(|ext| ext.to_str()) {
        Some("js") if relative.parent() == Some(Path::new("sofi-assets")) => {
            Some(BundleSizes { js: sizes.js.checked_add(len)?, ..sizes })
        }
        Some(ext) if ext.eq_ignore_ascii_case("css") => {
            Some(BundleSizes { css: sizes.css.checked_add(len)?, ..sizes })
        }
        _ => Some(sizes),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BundleInputsState {
    Current,
    Stale,
}

fn bundle_inputs_state(
    previous: Option<&BundleState>,
    facts: &BTreeMap<PathBuf, String>,
) -> BundleInputsState {
    let Some(state) = previous else {
        return BundleInputsState::Stale;
    };
    if state
        .bundle_inputs
        .iter()
        .all(|(path, expected)| bundle_input_matches(path, expected, facts))
    {
        BundleInputsState::Current
    } else {
        BundleInputsState::Stale
    }
}

fn bundle_input_matches(path: &Path, expected: &str, facts: &BTreeMap<PathBuf, String>) -> bool {
    if let Some(actual) = facts.get(path) {
        return actual == expected;
    }
    crate::files::bounded::read_text_bytes(path).is_ok_and(|bytes| digest(&bytes) == expected)
}

#[derive(Clone, Copy)]
struct ReuseInputs<'a> {
    fingerprint_key: &'a str,
    bindings_module: &'a Path,
    mentions: &'a UsedMentions,
    artifacts: Option<BundleSizes>,
    bundle_inputs: BundleInputsState,
}

#[derive(Debug, PartialEq, Eq)]
enum BundleDecision {
    Reuse(BundleSizes),
    Rebuild,
}

fn bundle_decision(previous: Option<&BundleState>, inputs: ReuseInputs<'_>) -> BundleDecision {
    if let Some(sizes) = inputs.artifacts
        && inputs.bundle_inputs == BundleInputsState::Current
        && previous.is_some_and(|state| {
            state.inputs == inputs.fingerprint_key
                && state.outputs.contains(inputs.bindings_module)
                && state.selected == catalog::select(&state.components, inputs.mentions)
        })
    {
        BundleDecision::Reuse(sizes)
    } else {
        BundleDecision::Rebuild
    }
}

fn sync_warnings(
    selected: &BTreeSet<catalog::Selected>,
    components: &[Component],
    project: &project::Project,
    mentions: &UsedMentions,
) -> Vec<String> {
    const UNKNOWN_ELEMENT: &str = "SOFI0701";
    let unknown = selected
        .is_empty()
        .then(|| catalog::unknown_warning(components, mentions))
        .flatten()
        .map(|warning| format!("[{UNKNOWN_ELEMENT}] {warning}"));
    let unused_data = project
        .data_attributes
        .as_ref()
        .filter(|_| !project.scan.is_empty())
        .map(|names| {
            crate::used::unused_data_attributes(names, mentions)
                .into_iter()
                .map(|diag| format!("[{}] {diag}", diag.diagnostic_code()))
        })
        .into_iter()
        .flatten();
    let css = (project.css == bundle::CssMode::Minify && !cfg!(feature = "minify-css")).then(|| {
        "build.minify_css requires features = [\"minify-css\"] on the sofi build dependency or `sofi build`; copying CSS unchanged".to_owned()
    });
    unknown.into_iter().chain(unused_data).chain(css).collect()
}

fn remove_stale(out: &Path, path: &Path) -> io::Result<()> {
    let dest = safe_destination(out, path)?;
    if crate::files::bounded::is_file(&dest) {
        crate::files::bounded::remove_file(dest)?;
    }
    Ok(())
}

fn safe_destination(out: &Path, path: &Path) -> io::Result<PathBuf> {
    let destination = out.join(path);
    if link_under(out, &destination)?.is_some() {
        return Err(invalid(format!("output is a symlink: {}", destination.display())));
    }
    Ok(destination)
}

// Cargo has a separate I/O diagnostic for reading pinned inputs before bundling.
fn preload_error(error: bundle::BundleError) -> io::Error {
    let kind = if let bundle::BundleError::Io { source, .. } = &error {
        source.kind()
    } else {
        io::ErrorKind::InvalidData
    };
    io::Error::new(kind, error)
}

fn at_path(path: &Path, err: &io::Error) -> io::Error {
    io::Error::new(err.kind(), format!("{}: {err}", path.display()))
}

fn text_bytes(path: &Path) -> io::Result<Vec<u8>> {
    crate::files::bounded::read_text_bytes(path).map_err(|err| at_path(path, &err))
}

fn write_changed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match crate::files::output::unchanged(path, bytes) {
        Ok(true) => Ok(()),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        Ok(false) | Err(_) => crate::files::bounded::replace(path, bytes),
    }
}

fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn digest(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(Sha256::hash(bytes).as_ref())
}

fn cache_inputs(
    mut var: impl FnMut(&'static str) -> Option<PathBuf>,
) -> (Option<Cache>, BTreeSet<&'static str>) {
    let mut inputs = BTreeSet::new();
    let cache = Cache::from_env(|key| {
        inputs = &inputs | &BTreeSet::from([key]);
        var(key)
    });
    (cache, inputs)
}

#[cfg(test)]
mod cache_inputs_tests {
    use std::path::PathBuf;

    use crate::build::cache_inputs;

    #[rstest::rstest]
    #[case(Some("XDG_CACHE_HOME"), &["XDG_CACHE_HOME"])]
    #[case(Some("HOME"), &["XDG_CACHE_HOME", "HOME"])]
    #[case(Some("LOCALAPPDATA"), &["XDG_CACHE_HOME", "HOME", "LOCALAPPDATA"])]
    #[case(None, &["XDG_CACHE_HOME", "HOME", "LOCALAPPDATA"])]
    fn watches_the_chosen_cache_variable_and_every_absent_higher_priority_one(
        #[case] set: Option<&str>,
        #[case] expected: &[&str],
    ) {
        let (cache, watched) =
            cache_inputs(|key| (Some(key) == set).then(|| PathBuf::from("cache-root")));
        assert_eq!(cache.is_some(), set.is_some());
        assert_eq!(watched, expected.iter().copied().collect());
    }
}

#[cfg(test)]
mod warning_tests {
    use std::path::Path;

    use sofi_test_common::fixture;

    use crate::build::{OutputMode, sync_project};

    #[test]
    fn no_selection_only_warns_about_markup_tags_on_cold_and_warm_builds() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let out = root.join("out");
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sync-kit");
        let config =
            format!("[dependencies]\n'@acme/kit'={{path={:?}}}\n", project.to_str().unwrap());
        fixture::write(root.join("sofi.toml"), config).unwrap();
        fixture::create_dir(root.join("src")).unwrap();
        let source = root.join("src/lib.rs");
        fixture::write(&source, "fn page() { html! { other-notice {} } }").unwrap();
        let cold = sync_project(root, &out, None, OutputMode::Plain).unwrap().warnings;
        assert_eq!(cold.len(), 1, "{cold:?}");
        assert!(cold[0].contains("<other-notice>") && cold[0].contains("Check the tag spelling"));
        assert_eq!(sync_project(root, &out, None, OutputMode::Plain).unwrap().warnings, cold);
        fixture::write(&source, r#"const SLUG: &str = "non-ui-slug";"#).unwrap();
        assert_eq!(
            sync_project(root, &out, None, OutputMode::Plain).unwrap().warnings,
            Vec::<String>::new()
        );
        fixture::write(&source, "fn page() { html! { x-button {} other-notice {} } }").unwrap();
        assert_eq!(
            sync_project(root, &out, None, OutputMode::Plain).unwrap().warnings,
            Vec::<String>::new()
        );
        fixture::write(source, "").unwrap();
        assert_eq!(
            sync_project(root, &out, None, OutputMode::Plain).unwrap().warnings,
            Vec::<String>::new()
        );
    }

    #[test]
    fn unused_data_attributes_warn_only_when_scan_is_configured() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let out = root.join("out");
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sync-kit");
        fixture::create_dir(root.join("src")).unwrap();
        fixture::write(
            root.join("src/lib.rs"),
            "fn page() { html! { x-button data-id=\"1\" {} } }",
        )
        .unwrap();

        // Without [build].scan, declared data-attributes do not emit unused warnings.
        let without_scan = format!(
            "[build]\ndata-attributes = ['data-id', 'data-unused']\n\
             [dependencies]\n'@acme/kit'={{path={:?}}}\n",
            project.to_str().unwrap()
        );
        fixture::write(root.join("sofi.toml"), without_scan).unwrap();
        assert_eq!(
            sync_project(root, &out, None, OutputMode::Plain).unwrap().warnings,
            Vec::<String>::new()
        );

        // With [build].scan, unused data-attributes emit SOFI0622 on cold and warm builds.
        let with_scan = format!(
            "[build]\ndata-attributes = ['data-id', 'data-unused']\nscan = ['src']\n\
             [dependencies]\n'@acme/kit'={{path={:?}}}\n",
            project.to_str().unwrap()
        );
        fixture::write(root.join("sofi.toml"), with_scan).unwrap();
        let cold = sync_project(root, &out, None, OutputMode::Plain).unwrap().warnings;
        assert_eq!(
            cold,
            vec!["[SOFI0622] data-attribute \"data-unused\" in [build].data-attributes is unused"]
        );
        assert_eq!(sync_project(root, &out, None, OutputMode::Plain).unwrap().warnings, cold);
    }
}

#[cfg(test)]
mod plan_tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        io,
        path::{Path, PathBuf},
    };

    use sofi_test_common::fixture;

    #[cfg(unix)]
    use crate::build::write_changed;
    use crate::{
        build::{
            BuildError, BundleDecision, BundleInputsState, BundleSizes, BundleState, OutputMode,
            ReuseInputs, bundle_decision, sync_project,
        },
        packages::Cache,
        used::UsedMentions,
    };

    fn unpack_ui(dir: &Path) -> io::Result<()> {
        fixture::write(
            dir.join("package.json"),
            r#"{"name":"ui","version":"1.0.0","customElements":"cem.json"}"#,
        )?;
        fixture::write(
            dir.join("cem.json"),
            r#"{"modules":[{"path":"button.js","declarations":[
                    {"name":"Button","customElement":true,"tagName":"x-button"}
                ]}]}"#,
        )?;
        fixture::write(dir.join("ui.min.js"), "import 'base';")
    }

    fn unpack_base(dir: &Path) -> io::Result<()> {
        fixture::write(dir.join("package.json"), r#"{"name":"base","version":"1.0.0"}"#)
    }

    #[test]
    fn default_binding_requires_a_component_library() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        fixture::write(root.join("sofi.toml"), "[dependencies]\n").unwrap();
        sync_project(root, &out, None, OutputMode::Plain).unwrap();
        let code = fixture::read_text(out.join("ui.rs")).unwrap();
        assert!(code.contains("requires a typed Maud schema"));
    }

    #[test]
    fn default_binding_diagnoses_multiple_schemas() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        fixture::create_dir(root.join("ui")).unwrap();
        fixture::create_dir(root.join("other")).unwrap();
        unpack_ui(&root.join("ui")).unwrap();
        fixture::write(
            root.join("other/package.json"),
            r#"{"name":"other","customElements":"cem.json"}"#,
        )
        .unwrap();
        fixture::write(
            root.join("other/cem.json"),
            r#"{"modules":[{"path":"card.js","declarations":[
                {"name":"Card","customElement":true,"tagName":"x-card"}
            ]}]}"#,
        )
        .unwrap();
        fixture::write(
            root.join("sofi.toml"),
            "[dependencies]\nui={path='ui'}\nother={path='other'}\n",
        )
        .unwrap();
        sync_project(root, &out, None, OutputMode::Plain).unwrap();
        let code = fixture::read_text(out.join("ui.rs")).unwrap();
        assert!(code.contains("multiple Maud schemas"));
        assert!(code.contains("sofi::include_ui!"));
    }

    #[test]
    fn selected_explicit_bundle_uses_transitive_pins_and_retries_failed_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        let cache = Cache::new(root.join("cache"));
        let ui = crate::test_support::integrity(b"ui");
        let base = crate::test_support::integrity(b"base");
        cache.package(&ui).store(unpack_ui).unwrap();
        let package = cache.package(&base);
        package.store(unpack_base).unwrap();
        fixture::write(
            root.join("sofi.toml"),
            r#"
[dependencies]
ui = { version = "^1", bundle = "ui.min.js" }
"#,
        )
        .unwrap();
        fixture::write(
            root.join("sofi.lock"),
            format!(
                r#"version = 1
[pins]
ui = {{ version = "1.0.0", integrity = "{ui}" }}
base = {{ version = "1.0.0", integrity = "{base}" }}
"#
            ),
        )
        .unwrap();
        let sync = || sync_project(root, &out, Some(&cache), OutputMode::Plain);
        sync().unwrap();
        fixture::create_dir(root.join("src")).unwrap();
        fixture::write(root.join("src/lib.rs"), "fn page() { html! { x-button {} } }").unwrap();
        let error = sync().unwrap_err();
        assert!(format!("{error:?}").contains("SOFI0822"));
        assert!(
            matches!(&error, BuildError::Bundle(message) if message.to_string().contains("index.js")),
            "{error}"
        );
        fixture::write(package.path().join("index.js"), "globalThis.loaded();").unwrap();
        sync().unwrap();
    }

    #[test]
    fn changing_serving_mode_replaces_the_router_even_on_a_warm_build() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        fixture::create_dir(root.join("kit")).unwrap();
        unpack_ui(&root.join("kit")).unwrap();
        fixture::write(root.join("sofi.toml"), "[dependencies]\nui={path='kit'}\n").unwrap();
        let has_router = || fixture::read_text(out.join("ui.rs")).unwrap().contains("fn router");
        sync_project(root, &out, None, OutputMode::Plain).unwrap();
        assert!(!has_router());
        sync_project(root, &out, None, OutputMode::Axum).unwrap();
        assert!(has_router());
        sync_project(root, &out, None, OutputMode::Plain).unwrap();
        assert!(!has_router());
    }

    fn budget_config(root: &Path, limits: &str) {
        let config = format!(
            "[dependencies]
ui={{path='kit', assets=['styles', 'styles/a.css', 'extra.js']}}
[build]
minify_css=false
[build.budget]
{limits}
"
        );
        fixture::write(root.join("sofi.toml"), config).unwrap();
    }

    fn cargo_sync(root: &Path, out: &Path) -> Result<String, BuildError> {
        use crate::build::sync_bundle;

        let mut directives = Vec::new();
        sync_bundle(root, out, OutputMode::Plain, Some(&mut directives))?;
        Ok(String::from_utf8(directives).unwrap())
    }

    fn sync_maud(root: &Path, native: bool) -> String {
        let out = root.join("out");
        let directives = cargo_sync(root, &out).unwrap();
        let source = fixture::read_text(out.join("ui.rs")).unwrap();
        let native =
            native || sofi_codegen::MaudVersion::compiled() == sofi_codegen::MaudVersion::V028;
        assert_eq!(source.contains("fn append_html_to"), native);
        assert_eq!(source.contains("fn render_to"), !native);
        assert_eq!(source.contains("from_already_escaped_const"), native);
        directives
    }

    #[test]
    fn cargo_maud_version_switches_bindings_and_head_on_a_warm_build() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        fixture::create_dir(root.join("kit")).unwrap();
        unpack_ui(&root.join("kit")).unwrap();
        fixture::write(root.join("sofi.toml"), "[dependencies]\nui={path='kit'}\n").unwrap();
        let manifest = root.join("Cargo.toml");
        let workspace = tmp.path().join("Cargo.toml");
        let lock = tmp.path().join("Cargo.lock");
        let members = "[workspace]\nmembers=['app']\n";
        fixture::write(
            &workspace,
            format!("{members}[workspace.dependencies]\nmaud='~0.28'\nold={{package='maud',version='0.27'}}\n"),
        )
        .unwrap();
        let v028 = "[[package]]\nname='maud'\nversion='0.28.1'\n";
        let v027 = "[[package]]\nname='maud'\nversion='0.27.0'\n";
        let sync = |native| sync_maud(&root, native);
        fixture::write(&manifest, "[dependencies]\nmaud='0.27'\n").unwrap();
        sync(false);
        fixture::write(&manifest, "[dependencies]\nhtml={package='maud',version='=0.28.0'}\n")
            .unwrap();
        sync(true);
        fixture::write(&manifest, "[dependencies]\nmaud={workspace=true}\n").unwrap();
        sync(true);
        fixture::write(&workspace, members).unwrap();
        fixture::write(&manifest, "[dependencies]\nmaud='*'\n").unwrap();
        fixture::write(&lock, v027).unwrap();
        sync(false);
        fixture::write(&lock, v028).unwrap();
        let directives = sync(true);
        assert!(
            sofi_codegen::MaudVersion::compiled() == sofi_codegen::MaudVersion::V028
                || (directives.contains("Cargo.toml") && directives.contains("Cargo.lock"))
        );
        fixture::write(&lock, format!("{v028}{v027}")).unwrap();
        sync(false);
        fixture::write(root.join("Cargo.lock"), v028).unwrap();
        sync(true);
    }

    #[test]
    fn budget_checks_distinct_styles_and_actual_cached_bytes_before_publication() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        let kit = root.join("kit");
        fixture::create_dir(kit.join("styles")).unwrap();
        unpack_ui(&kit).unwrap();
        fixture::write(kit.join("button.js"), "globalThis.loaded();").unwrap();
        fixture::create_dir(root.join("src")).unwrap();
        fixture::write(root.join("src/lib.rs"), "fn page() { html! { x-button {} } }").unwrap();
        fixture::write(kit.join("styles/a.css"), "a { }").unwrap();
        fixture::write(kit.join("styles/b.css"), "b{}").unwrap();
        fixture::write(kit.join("extra.js"), "globalThis.extra();").unwrap();
        let configure = |limits: &str| budget_config(root, limits);
        let sync = || cargo_sync(root, &out);
        configure("css=7");
        assert!(sync().unwrap_err().to_string().contains("got 8 bytes"));
        let assets = out.join("sofi-assets");
        assert_eq!(
            crate::files::bounded::metadata(&assets).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        configure("css=8");
        let directives = sync().unwrap();
        assert!(!directives.contains("cargo:warning=build.minify_css"));
        assert_eq!(directives, sync().unwrap());
        let published = assets.join("ui@1.0.0/styles/a.css");
        assert_eq!(fixture::read_text(&published).unwrap(), "a { }");
        fixture::write(&published, "a {  }").unwrap();
        assert!(sync().unwrap_err().to_string().contains("got 9 bytes"));
        fixture::write(&published, "a { }").unwrap();
        let js = crate::files::bounded::read_dir(&assets)
            .unwrap()
            .map(|file| file.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "js"))
            .unwrap();
        let bytes = crate::files::bounded::metadata(&js).unwrap().len();
        assert!(bytes > 0);
        configure(&format!("js={bytes}\ntotal={}", bytes + 8));
        assert_eq!(directives, sync().unwrap());
        let original = crate::files::bounded::read(&js).unwrap();
        fixture::write(&js, vec![b' '; original.len() + 1]).unwrap();
        assert!(sync().unwrap_err().to_string().contains("build.budget.js"));
        fixture::write(&js, original).unwrap();
        configure(&format!("total={}", bytes + 7));
        assert!(sync().unwrap_err().to_string().contains("build.budget.total"));
        fixture::write(kit.join("styles/a.css"), "a { color: red }").unwrap();
        assert!(sync().unwrap_err().to_string().contains("build.budget.total"));
        assert_eq!(fixture::read_text(published).unwrap(), "a { }");
    }

    #[test]
    fn css_policy_applies_before_budget_etag_and_gzip() {
        use std::io::Read as _;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        let kit = root.join("kit");
        fixture::create_dir(&kit).unwrap();
        fixture::write(kit.join("package.json"), r#"{"name":"kit"}"#).unwrap();
        let source = "body { margin: 0px; }";
        fixture::write(kit.join("theme.css"), source).unwrap();
        let expected = cfg!(feature = "minify-css").then_some("body{margin:0}").unwrap_or(source);
        fixture::write(root.join("sofi.toml"), format!(
            "[dependencies]\nkit={{path='kit', assets=['theme.css']}}\n[build]\nminify_css=true\n[build.budget]\ncss={}", expected.len())).unwrap();
        let directives = cargo_sync(root, &out).unwrap();
        assert_eq!(directives.contains("`sofi build`"), !cfg!(feature = "minify-css"));
        let css = out.join("sofi-assets/kit/theme.css");
        assert_eq!(fixture::read_text(&css).unwrap(), expected);
        let compressed = crate::files::bounded::read(css.with_extension("css.gz")).unwrap();
        let mut decoded = String::new();
        flate2::read::GzDecoder::new(compressed.as_slice()).read_to_string(&mut decoded).unwrap();
        assert_eq!(decoded, expected);
        let ui = fixture::read_text(out.join("ui.rs")).unwrap();
        assert!(!ui.contains("IMPORT_MAP") && !ui.contains("thread_local"));
        sync_project(root, &out, None, OutputMode::Axum).unwrap();
        let server = fixture::read_text(out.join("ui.rs")).unwrap();
        assert!(server.contains(&crate::build::digest(expected.as_bytes())));
    }

    const DECLARATION: &str =
        "interface Widget { title: string } interface HTMLElementTagNameMap { 'x-widget': Widget }";

    #[rstest::rstest]
    #[case::exports(
        r#"{"name":"kit","exports":{".":{"default":"./index.js","types":"./dist/index.d.ts"}}}"#,
        "dist/index.d.ts"
    )]
    #[case::types(r#"{"name":"kit","types":"./dist/kit.d.ts"}"#, "dist/kit.d.ts")]
    #[case::typings(r#"{"name":"kit","typings":"./dist/kit.d.ts"}"#, "dist/kit.d.ts")]
    #[case::index(r#"{"name":"kit"}"#, "index.d.ts")]
    fn builds_a_declaration_only_package_and_prefers_an_added_cem(
        #[case] package: &str,
        #[case] entry: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        let kit = root.join("kit");
        fixture::create_dir(kit.join("dist")).unwrap();
        fixture::create_dir(root.join("src")).unwrap();
        fixture::write(root.join("src/lib.rs"), "fn show() { html! { x-widget {} } }").unwrap();
        fixture::write(root.join("sofi.toml"), "[dependencies]\nkit={path='kit'}").unwrap();
        fixture::write(kit.join("package.json"), package).unwrap();
        fixture::write(kit.join("index.js"), "globalThis.register();").unwrap();
        fixture::write(kit.join(entry), DECLARATION).unwrap();
        cargo_sync(root, &out).unwrap();
        let generated = || fixture::read_text(out.join("ui.rs")).unwrap();
        assert!(generated().contains("XWidget"));
        fixture::write(kit.join("custom-elements.json"), r#"{"modules":[{"path":"index.js","declarations":[
            {"name":"Widget","customElement":true,"tagName":"x-widget","attributes":[{"name":"cem-only"}]}
        ]}]}"#).unwrap();
        cargo_sync(root, &out).unwrap();
        assert!(generated().contains("cem_only"));
    }

    fn unpack_widget(dir: &Path) -> io::Result<()> {
        fixture::write(dir.join("package.json"), r#"{"name":"kit","version":"1.0.0"}"#)?;
        fixture::write(dir.join("index.js"), "globalThis.register();")?;
        fixture::write(dir.join("index.d.ts"), DECLARATION)
    }

    #[test]
    fn builds_from_pinned_declarations_without_a_cem() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        let cache = Cache::new(root.join("cache"));
        let pin = crate::test_support::integrity(b"widget");
        cache.package(&pin).store(unpack_widget).unwrap();
        fixture::create_dir(root.join("src")).unwrap();
        fixture::write(root.join("src/lib.rs"), "fn show() { html! { x-widget {} } }").unwrap();
        fixture::write(root.join("sofi.toml"), "[dependencies]\nkit='^1'").unwrap();
        fixture::write(
            root.join("sofi.lock"),
            format!("version = 1\n[pins]\nkit = {{version='1.0.0',integrity='{pin}'}}"),
        )
        .unwrap();
        sync_project(root, &out, Some(&cache), OutputMode::Plain).unwrap();
        assert!(fixture::read_text(out.join("ui.rs")).unwrap().contains("XWidget"));
    }

    fn script_package(root: &Path, name: &str) {
        let dir = root.join(name);
        fixture::create_dir(&dir).unwrap();
        fixture::write(dir.join("package.json"), format!(r#"{{"name":"{name}"}}"#)).unwrap();
        fixture::write(dir.join("index.js"), "").unwrap();
    }

    #[rstest::rstest]
    fn component_bundles_bridge_htmx_and_follow_the_lit_css_policy(
        #[values(false, true)] minify: bool,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        script_package(root, "kit");
        script_package(root, "lit");
        fixture::create_dir(root.join("src")).unwrap();
        fixture::write(root.join("src/lib.rs"), "fn show() { html_lazy! { x-widget {} } }")
            .unwrap();
        fixture::write(root.join("kit/index.d.ts"), DECLARATION).unwrap();
        fixture::write(root.join("lit/index.js"), "export const css = globalThis.css;").unwrap();
        fixture::write(
            root.join("kit/index.js"),
            "import {css} from 'lit'; globalThis.theme=css`body { margin: 0px; }`;",
        )
        .unwrap();
        fixture::write(root.join("sofi.toml"), format!(
            "[dependencies]\nkit={{path='kit'}}\nlit={{path='lit',assets=['index.js']}}\n[build]\nminify_css={minify}")).unwrap();
        cargo_sync(root, &out).unwrap();
        let bundle = fixture::entries(out.join("sofi-assets"))
            .unwrap()
            .into_iter()
            .find(|path| path.extension().is_some_and(|ext| ext == "js"))
            .unwrap();
        let js = fixture::read_text(bundle).unwrap();
        assert_eq!(js.matches("htmx:configRequest").count(), 1);
        let expected = match (minify, cfg!(feature = "minify-css")) {
            (true, true) => "body{margin:0}",
            _ => "body { margin: 0px; }",
        };
        assert!(js.contains(expected), "{js}");
    }

    #[test]
    fn scripts_with_declarations_contribute_a_schema_only_when_they_define_elements() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        script_package(root, "kit");
        script_package(root, "other");
        fixture::write(root.join("kit/index.d.ts"), DECLARATION).unwrap();
        fixture::write(root.join("other/index.d.ts"), "export type Mode = 'simple' | 'full'")
            .unwrap();
        fixture::write(root.join("sofi.toml"),
            "[dependencies]\nkit={path='kit', assets=['index.js']}\nother={path='other',assets=['index.js']}").unwrap();
        cargo_sync(root, &out).unwrap();
        let ui = fixture::read_text(out.join("ui.rs")).unwrap();
        assert!(ui.contains("XWidget") && !ui.contains("multiple Maud schemas"));
    }

    #[test]
    fn dependency_scripts_keep_first_declaration_order() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        script_package(root, "htmx.org");
        script_package(root, "htmx-ext-sse");
        fixture::write(root.join("sofi.toml"),
            "[dependencies]\n'htmx.org'={path='htmx.org',assets=['index.js']}\nhtmx-ext-sse={path='htmx-ext-sse',assets=['index.js']}").unwrap();
        cargo_sync(root, &out).unwrap();
        let ui = fixture::read_text(out.join("ui.rs")).unwrap();
        let scripts = ui.split_once("SCRIPTS").unwrap().1;
        assert!(
            scripts.find("htmx.org/index.js").unwrap()
                < scripts.find("htmx-ext-sse/index.js").unwrap()
        );
    }

    #[test]
    fn retrying_original_inputs_repairs_a_partially_published_build() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        let kit = root.join("kit");
        fixture::create_dir(&kit).unwrap();
        fixture::write(kit.join("package.json"), r#"{"name":"kit"}"#).unwrap();
        let config = root.join("sofi.toml");
        let original = "[dependencies]\nkit={path='kit', assets=['icon.svg']}\n";
        let source = kit.join("icon.svg");
        let published = out.join("sofi-assets/kit/icon.svg");
        let sync = || sync_project(root, &out, None, OutputMode::Plain).map(|r| r.watches);
        fixture::write(&config, original).unwrap();
        fixture::write(&source, "original").unwrap();
        let watches = sync().unwrap();
        assert_eq!(crate::files::bounded::read(&published).unwrap(), b"original");

        // Fail after replacing the asset, leaving every original output present.
        fixture::create_dir(out.join("blocked.rs")).unwrap();
        fixture::write(&config, format!("{original}[build]\nmodule='blocked.rs'\n")).unwrap();
        fixture::write(&source, "replacement").unwrap();
        assert!(matches!(sync(), Err(BuildError::Io(_))));
        assert_eq!(crate::files::bounded::read(&published).unwrap(), b"replacement");

        fixture::write(config, original).unwrap();
        fixture::write(source, "original").unwrap();
        assert_eq!(sync().unwrap(), watches);
        assert_eq!(crate::files::bounded::read(published).unwrap(), b"original");
    }

    #[cfg(unix)]
    #[test]
    fn failed_comparison_does_not_replace_the_output() {
        let tmp = tempfile::tempdir().unwrap();
        let output = tmp.path().join("ui.rs");
        fixture::symlink("ui.rs", &output).unwrap();
        let error = crate::files::bounded::open(&output).unwrap_err();
        let failed = write_changed(&output, b"new").unwrap_err();
        assert_eq!(failed.raw_os_error(), error.raw_os_error());
        assert!(crate::files::bounded::symlink_metadata(&output).unwrap().is_symlink());
    }

    #[test]
    fn reuse_requires_matching_inputs_selection_module_and_complete_outputs() {
        let mentions = UsedMentions::default();
        let inputs = || ReuseInputs {
            fingerprint_key: "key",
            bindings_module: Path::new("ui.rs"),
            mentions: &mentions,
            artifacts: Some(BundleSizes::default()),
            bundle_inputs: BundleInputsState::Current,
        };
        let state = BundleState {
            inputs: "key".into(),
            components: Vec::new(),
            selected: BTreeSet::new(),
            outputs: [PathBuf::from("ui.rs")].into(),
            bundle_inputs: BTreeMap::new(),
        };
        assert_eq!(
            bundle_decision(Some(&state), inputs()),
            BundleDecision::Reuse(BundleSizes::default())
        );
        assert_eq!(bundle_decision(None, inputs()), BundleDecision::Rebuild);
        assert_eq!(
            bundle_decision(
                Some(&state),
                ReuseInputs { bundle_inputs: BundleInputsState::Stale, ..inputs() }
            ),
            BundleDecision::Rebuild
        );
        assert_eq!(
            bundle_decision(Some(&state), ReuseInputs { fingerprint_key: "other", ..inputs() }),
            BundleDecision::Rebuild
        );
        assert_eq!(
            bundle_decision(
                Some(&state),
                ReuseInputs { bindings_module: Path::new("other.rs"), ..inputs() }
            ),
            BundleDecision::Rebuild
        );
        assert_eq!(
            bundle_decision(Some(&state), ReuseInputs { artifacts: None, ..inputs() }),
            BundleDecision::Rebuild
        );
        let changed = BundleState {
            selected: serde_json::from_str(r#"[["x-button","kit/button.js"]]"#).unwrap(),
            ..state
        };
        assert_eq!(bundle_decision(Some(&changed), inputs()), BundleDecision::Rebuild);
    }
}

#[cfg(test)]
#[cfg(feature = "axum")]
mod emit_axum_bundle_tests {
    use std::path::Path;

    use sofi_test_common::fixture;

    use crate::build::{OutputMode, sync_cargo_to};

    #[test]
    fn emit_axum_bundle_writes_axum_router_gz_sidecars_and_cargo_directives() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let out = root.join("out");
        let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sync-kit");
        fixture::write(
            root.join("sofi.toml"),
            format!(
                "[dependencies]\n'@acme/kit'={{path={:?}, assets=['dist/theme.css']}}\n",
                kit.to_str().unwrap()
            ),
        )
        .unwrap();
        fixture::create_dir(root.join("src")).unwrap();
        fixture::write(root.join("src/lib.rs"), "fn page() { html! { x-button {} } }").unwrap();

        let mut cargo = Vec::new();
        sync_cargo_to(root, &out, OutputMode::Axum, &mut cargo).unwrap();
        let directives = String::from_utf8(cargo).unwrap();
        assert!(directives.contains("cargo:rerun-if-env-changed=XDG_CACHE_HOME\n"), "{directives}");
        assert!(directives.contains("cargo:rerun-if-changed="), "{directives}");

        let ui = fixture::read_text(out.join("ui.rs")).unwrap();
        assert!(ui.contains("fn router"), "{ui}");
        assert!(crate::files::bounded::is_file(
            &out.join("sofi-assets/@acme/kit@1.0.0/dist/theme.css.gz")
        ));
    }
}
