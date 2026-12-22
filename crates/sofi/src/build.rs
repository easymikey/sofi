//! Cargo-driven bindings and self-contained browser assets. No CLI, Node, or network.

pub mod bundle;
mod catalog;
mod digests;
mod emit;
mod error;
pub use error::BuildError;
mod project;

use std::{
    collections::BTreeSet,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use catalog::Component;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use sofi_codegen::{Backend, OutputMode};
use sofi_fs::is_file;

use crate::{
    build_host, files::write::link_under, packages::Cache, plan::elements::Elements,
    used::UsedMentions,
};

const fn output_mode() -> OutputMode {
    if cfg!(feature = "axum") { OutputMode::Axum } else { OutputMode::Plain }
}

/// Applies a library's configured selection, names, types and backend options to an element plan.
/// Paths in `settings` must already be resolved against the configuration directory.
///
/// # Examples
/// ```
/// let settings = Default::default();
/// let _plan = sofi::build::configured_elements(sofi::html::Elements::new("elements.json"), &settings);
/// ```
pub fn configured_elements<B: Backend + Default>(
    elements: Elements<B>,
    settings: &sofi_core::codegen::CodegenSettings,
) -> Elements<B> {
    let elements = elements
        .only(settings.only.iter().cloned())
        .except(settings.except.iter().cloned())
        .rename(settings.rename.iter().cloned())
        .meta(settings.meta)
        .serde(settings.serde)
        .loader(settings.loader)
        .import_base(settings.import_base.clone());
    let elements = settings.types.iter().fold(elements, Elements::types);
    let elements = settings.tokens.iter().fold(elements, Elements::tokens_from);
    settings.strip_prefix.iter().fold(elements, Elements::strip_prefix)
}

/// Builds the project's used JS bundle, embedded assets and bindings under Cargo's `OUT_DIR`.
///
/// # Errors
/// Returns a diagnostic for invalid configuration, missing pins, code generation, bundling or I/O.
///
/// # Examples
/// ```no_run
/// fn main() -> Result<(), sofi::build::BuildError> {
///     sofi::build::sync_used_bundle()
/// }
/// ```
pub fn sync_used_bundle() -> Result<(), BuildError> {
    let root = build_host::env_path("CARGO_MANIFEST_DIR")
        .ok_or(BuildError::Environment("CARGO_MANIFEST_DIR"))?;
    let out = build_host::env_path("OUT_DIR").ok_or(BuildError::Environment("OUT_DIR"))?;
    let mut cargo = build_host::cargo_output();
    let (cache, inputs) = cache_inputs(build_host::env_path);
    inputs.into_iter().try_for_each(|key| writeln!(cargo, "cargo:rerun-if-env-changed={key}"))?;
    let result = sync_project(&root, &out, cache.as_ref())?;
    for warning in result.warnings {
        writeln!(cargo, "cargo:warning={warning}")?;
    }
    result.watches.into_iter().try_for_each(|path| {
        let value = path
            .to_str()
            .filter(|s| !s.contains(['\n', '\r']))
            .ok_or_else(|| invalid("Cargo watch paths must be single-line UTF-8"))?;
        writeln!(cargo, "cargo:rerun-if-changed={value}")
    })?;
    Ok(())
}

/// Synchronizes a project's used bundle into a dedicated output directory and returns its Cargo watch paths.
/// The cache is read-only. Registry pins are checked even on a fingerprint hit.
///
/// # Errors
/// Returns a diagnostic if required inputs cannot be resolved, or outputs cannot be produced.
///
/// # Examples
/// ```no_run
/// # use std::path::Path;
/// let inputs = sofi::build::sync_used_bundle_to_out_dir(Path::new("app"), Path::new("out"), sofi::Cache::user().as_ref())?;
/// # Ok::<(), sofi::build::BuildError>(())
/// ```
pub fn sync_used_bundle_to_out_dir(
    root: &Path,
    out: &Path,
    cache: Option<&Cache>,
) -> Result<BTreeSet<PathBuf>, BuildError> {
    Ok(sync_project(root, out, cache)?.watches)
}

struct SyncResult {
    watches: BTreeSet<PathBuf>,
    warnings: Vec<String>,
}

fn sync_project(root: &Path, out: &Path, cache: Option<&Cache>) -> Result<SyncResult, BuildError> {
    let at = |path: &Path, source| BuildError::Path { path: path.into(), source };
    sofi_fs::create_dir_all(out).map_err(|e| at(out, e))?;
    let out = sofi_fs::canonicalize(out).map_err(|e| at(out, e))?;
    let root = sofi_fs::canonicalize(root).map_err(|e| at(root, e))?;
    let (mut project, fingerprint) =
        project::load(&root, &out, cache, &project::ToolIdentity::current()?)?;
    let mentions = project::mentions(&project)?;
    let state_path = safe_destination(&out, Path::new("sofi-fingerprint.txt"))?;
    let mut previous: Option<BundleState> = match sofi_fs::read_text_bytes(&state_path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        result => serde_json::from_slice(&result.map_err(|e| at(&state_path, e))?).ok(),
    };
    let inputs = ReuseInputs {
        fingerprint_key: &fingerprint.key,
        bindings_module: Path::new(&project.module),
        mentions: &mentions,
        artifacts: artifact_state(previous.as_ref(), &out),
    };
    if bundle_decision(previous.as_ref(), inputs) == BundleDecision::Reuse {
        let warnings =
            previous.as_ref().map(|state| state.warnings(&project, &mentions)).unwrap_or_default();
        return Ok(SyncResult { watches: fingerprint.watches, warnings });
    }
    let generated = catalog::generate(&project, cache)?;
    let selected = catalog::select(&generated.components, &mentions);
    let js = {
        let registry = bundle::registry::preloaded(
            std::mem::take(&mut project.cached),
            std::mem::take(&mut project.packages),
            std::mem::take(&mut project.entry_files),
        )
        .map_err(preload_error)?;
        let mut entries: Vec<_> = selected.iter().map(catalog::Selected::module).collect();
        entries.sort_unstable();
        entries.dedup();
        bundle::link::bundle_entries(&registry, entries.into_iter())?
    };
    // A failed publish must not leave the old fingerprint certifying partly replaced files.
    if let Some(old) = &mut previous {
        old.inputs.clear();
        write_changed(&state_path, &serde_json::to_vec(old)?)?;
    }
    let outputs = emit::write(&out, &project, &generated, &js)?;
    let warnings = sync_warnings(selected.is_empty(), &generated.components, &project, &mentions);
    let state = BundleState {
        inputs: fingerprint.key,
        components: generated.components,
        selected,
        outputs,
    };
    previous
        .iter()
        .flat_map(|old| old.outputs.difference(&state.outputs))
        .filter(|p| p.starts_with("sofi-assets"))
        .try_for_each(|path| remove_stale(&out, path))?;
    write_changed(&state_path, &serde_json::to_vec(&state)?)?;
    Ok(SyncResult { watches: fingerprint.watches, warnings })
}

#[derive(Serialize, Deserialize)]
struct BundleState {
    inputs: String,
    components: Vec<Component>,
    selected: BTreeSet<catalog::Selected>,
    outputs: BTreeSet<PathBuf>,
}

impl BundleState {
    fn warnings(&self, project: &project::Project, mentions: &UsedMentions) -> Vec<String> {
        sync_warnings(self.selected.is_empty(), &self.components, project, mentions)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArtifactState {
    Complete,
    Incomplete,
}

fn artifact_state(previous: Option<&BundleState>, out: &Path) -> ArtifactState {
    let complete = previous.is_some_and(|state| {
        state
            .outputs
            .iter()
            .all(|relative| safe_destination(out, relative).is_ok_and(|path| is_file(&path)))
    });
    if complete { ArtifactState::Complete } else { ArtifactState::Incomplete }
}

#[derive(Clone, Copy)]
struct ReuseInputs<'a> {
    fingerprint_key: &'a str,
    bindings_module: &'a Path,
    mentions: &'a UsedMentions,
    artifacts: ArtifactState,
}

#[derive(Debug, PartialEq, Eq)]
enum BundleDecision {
    Reuse,
    Rebuild,
}

fn bundle_decision(previous: Option<&BundleState>, inputs: ReuseInputs<'_>) -> BundleDecision {
    if previous.is_some_and(|state| {
        state.inputs == inputs.fingerprint_key
            && state.outputs.contains(inputs.bindings_module)
            && inputs.artifacts == ArtifactState::Complete
            && state.selected == catalog::select(&state.components, inputs.mentions)
    }) {
        BundleDecision::Reuse
    } else {
        BundleDecision::Rebuild
    }
}

fn sync_warnings(
    empty: bool,
    components: &[Component],
    project: &project::Project,
    mentions: &UsedMentions,
) -> Vec<String> {
    let unknown = empty
        .then(|| catalog::unknown_warning(components, mentions))
        .flatten()
        .map(|warning| format!("[SOFI0701] {warning}"));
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
    unknown.into_iter().chain(unused_data).collect()
}

fn remove_stale(out: &Path, path: &Path) -> io::Result<()> {
    let dest = safe_destination(out, path)?;
    if is_file(&dest) {
        sofi_fs::remove_file(dest)?;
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
    sofi_fs::read_text_bytes(path).map_err(|err| at_path(path, &err))
}

fn write_changed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match sofi_fs::unchanged(path, bytes) {
        Ok(true) => Ok(()),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        Ok(false) | Err(_) => sofi_fs::replace(path, bytes),
    }
}

fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn digest(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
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

    use crate::build::sync_project;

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
        let cold = sync_project(root, &out, None).unwrap().warnings;
        assert_eq!(cold.len(), 1, "{cold:?}");
        assert!(cold[0].contains("<other-notice>") && cold[0].contains("Check the tag spelling"));
        assert_eq!(sync_project(root, &out, None).unwrap().warnings, cold);
        fixture::write(&source, r#"const SLUG: &str = "non-ui-slug";"#).unwrap();
        assert_eq!(sync_project(root, &out, None).unwrap().warnings, Vec::<String>::new());
        fixture::write(&source, "fn page() { html! { x-button {} other-notice {} } }").unwrap();
        assert_eq!(sync_project(root, &out, None).unwrap().warnings, Vec::<String>::new());
        fixture::write(source, "").unwrap();
        assert_eq!(sync_project(root, &out, None).unwrap().warnings, Vec::<String>::new());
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

        // Without [vendor].scan, declared data-attributes do not emit unused warnings.
        let without_scan = format!(
            "[build]\ndata-attributes = ['data-id', 'data-unused']\n\
             [dependencies]\n'@acme/kit'={{path={:?}}}\n",
            project.to_str().unwrap()
        );
        fixture::write(root.join("sofi.toml"), without_scan).unwrap();
        assert_eq!(sync_project(root, &out, None).unwrap().warnings, Vec::<String>::new());

        // With [vendor].scan, unused data-attributes emit SOFI0622 on cold and warm builds.
        let with_scan = format!(
            "[build]\ndata-attributes = ['data-id', 'data-unused']\n\
             [vendor]\ndir = 'vendor'\nscan = ['src']\n\
             [dependencies]\n'@acme/kit'={{path={:?}}}\n",
            project.to_str().unwrap()
        );
        fixture::write(root.join("sofi.toml"), with_scan).unwrap();
        let cold = sync_project(root, &out, None).unwrap().warnings;
        assert_eq!(
            cold,
            vec!["[SOFI0622] data-attribute \"data-unused\" in [build].data-attributes is unused"]
        );
        assert_eq!(sync_project(root, &out, None).unwrap().warnings, cold);
    }
}

#[cfg(test)]
mod plan_tests {
    use std::{
        collections::BTreeSet,
        io,
        path::{Path, PathBuf},
    };

    use sofi_test_common::fixture;

    #[cfg(unix)]
    use crate::build::write_changed;
    use crate::{
        build::{
            ArtifactState, BuildError, BundleDecision, BundleState, ReuseInputs, bundle_decision,
            sync_used_bundle_to_out_dir,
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
            format!(
                r#"
[dependencies]
ui = {{ version = "^1", bundle = "ui.min.js", loader = "bundle" }}
[pins]
ui = {{ version = "1.0.0", integrity = "{ui}" }}
base = {{ version = "1.0.0", integrity = "{base}" }}
"#
            ),
        )
        .unwrap();
        let sync = || sync_used_bundle_to_out_dir(root, &out, Some(&cache));
        drop(sync().unwrap());
        fixture::create_dir(root.join("src")).unwrap();
        fixture::write(root.join("src/lib.rs"), "fn page() { html! { x-button {} } }").unwrap();
        let error = sync().unwrap_err();
        assert!(format!("{error:?}").contains("SOFI0822"));
        assert!(
            matches!(&error, BuildError::Bundle(message) if message.to_string().contains("index.js")),
            "{error}"
        );
        fixture::write(package.path().join("index.js"), "globalThis.loaded();").unwrap();
        drop(sync().unwrap());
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
        let sync = || sync_used_bundle_to_out_dir(root, &out, None);
        fixture::write(&config, original).unwrap();
        fixture::write(&source, "original").unwrap();
        let watches = sync().unwrap();
        assert_eq!(sofi_fs::read(&published).unwrap(), b"original");

        // Fail after replacing the asset, leaving every original output present.
        fixture::create_dir(out.join("blocked.rs")).unwrap();
        fixture::write(&config, format!("{original}[build]\nmodule='blocked.rs'\n")).unwrap();
        fixture::write(&source, "replacement").unwrap();
        assert!(matches!(sync(), Err(BuildError::Io(_))));
        assert_eq!(sofi_fs::read(&published).unwrap(), b"replacement");

        fixture::write(config, original).unwrap();
        fixture::write(source, "original").unwrap();
        assert_eq!(sync().unwrap(), watches);
        assert_eq!(sofi_fs::read(published).unwrap(), b"original");
    }

    #[cfg(unix)]
    #[test]
    fn failed_comparison_does_not_replace_the_output() {
        let tmp = tempfile::tempdir().unwrap();
        let output = tmp.path().join("ui.rs");
        fixture::symlink("ui.rs", &output).unwrap();
        let error = sofi_fs::open(&output).unwrap_err();
        let failed = write_changed(&output, b"new").unwrap_err();
        assert_eq!(failed.raw_os_error(), error.raw_os_error());
        assert!(sofi_fs::is_symlink(&output));
    }

    #[test]
    fn reuse_requires_matching_inputs_selection_module_and_complete_outputs() {
        let mentions = UsedMentions::default();
        let inputs = || ReuseInputs {
            fingerprint_key: "key",
            bindings_module: Path::new("ui.rs"),
            mentions: &mentions,
            artifacts: ArtifactState::Complete,
        };
        let state = BundleState {
            inputs: "key".into(),
            components: Vec::new(),
            selected: BTreeSet::new(),
            outputs: [PathBuf::from("ui.rs")].into(),
        };
        assert_eq!(bundle_decision(Some(&state), inputs()), BundleDecision::Reuse);
        assert_eq!(bundle_decision(None, inputs()), BundleDecision::Rebuild);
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
            bundle_decision(
                Some(&state),
                ReuseInputs { artifacts: ArtifactState::Incomplete, ..inputs() }
            ),
            BundleDecision::Rebuild
        );
        let changed = BundleState {
            selected: serde_json::from_str(r#"[["x-button","kit/button.js"]]"#).unwrap(),
            ..state
        };
        assert_eq!(bundle_decision(Some(&changed), inputs()), BundleDecision::Rebuild);
    }
}
