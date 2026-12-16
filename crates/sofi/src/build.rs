//! Cargo-driven bindings and self-contained browser assets. No CLI, Node, or network.

pub mod bundle;
mod catalog;
mod digests;
mod emit;
mod error;
pub use error::BuildError;
mod project;
mod render;

use crate::{Cache, used::UsedMentions};
use catalog::Component;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use sofi_io as fs;
use std::{
    collections::BTreeSet,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug)]
enum OutputMode {
    Plain,
    Axum,
}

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
pub fn configured_elements<B: crate::Backend + Default>(
    elements: crate::Elements<B>,
    settings: &sofi_core::codegen::CodegenSettings,
) -> crate::Elements<B> {
    let elements = elements
        .only(settings.only.iter().cloned())
        .except(settings.except.iter().cloned())
        .rename(settings.rename.iter().cloned())
        .meta(settings.meta)
        .serde(settings.serde)
        .loader(settings.loader)
        .import_base(settings.import_base.clone());
    let elements = settings.types.iter().fold(elements, crate::Elements::types);
    let elements = settings.tokens.iter().fold(elements, crate::Elements::tokens_from);
    settings.strip_prefix.iter().fold(elements, crate::Elements::strip_prefix)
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
    let root = crate::packages::env_path("CARGO_MANIFEST_DIR")
        .ok_or(BuildError::Environment("CARGO_MANIFEST_DIR"))?;
    let out = crate::packages::env_path("OUT_DIR").ok_or(BuildError::Environment("OUT_DIR"))?;
    let mut cargo = sofi_io::stdout().lock();
    let (cache, inputs) = cache_inputs(crate::packages::env_path);
    inputs.into_iter().try_for_each(|key| writeln!(cargo, "cargo:rerun-if-env-changed={key}"))?;
    let result = sync_project(&root, &out, cache.as_ref())?;
    if let Some(warning) = result.warning {
        writeln!(cargo, "cargo:warning=[SOFI0701] {warning}")?;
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
    warning: Option<String>,
}

fn sync_project(root: &Path, out: &Path, cache: Option<&Cache>) -> Result<SyncResult, BuildError> {
    let at = |path: &Path, source| BuildError::Path { path: path.into(), source };
    fs::create_dir_all(out).map_err(|e| at(out, e))?;
    let out = fs::canonicalize(out).map_err(|e| at(out, e))?;
    let root = fs::canonicalize(root).map_err(|e| at(root, e))?;
    let (mut project, fingerprint) =
        project::load(&root, &out, cache, &project::ToolIdentity::current()?)?;
    let mentions = project::mentions(&project)?;
    let state_path = safe_destination(&out, Path::new("sofi-fingerprint.txt"))?;
    let mut previous: Option<State> = match crate::files::read::text_bytes(&state_path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        result => serde_json::from_slice(&result.map_err(|e| at(&state_path, e))?).ok(),
    };
    let inputs = PlanInputs {
        key: &fingerprint.key,
        module: Path::new(&project.module),
        mentions: &mentions,
        outputs: output_status(previous.as_ref(), &out),
    };
    if plan(previous.as_ref(), inputs) == Plan::Reuse {
        let warning = previous.as_ref().and_then(|s| s.warning(&mentions));
        return Ok(SyncResult { watches: fingerprint.watches, warning });
    }
    let generated = catalog::generate(&project, cache)?;
    let selected = catalog::select(&generated.components, &mentions);
    let js = {
        let registry = bundle::preloaded(
            std::mem::take(&mut project.cached),
            std::mem::take(&mut project.packages),
            std::mem::take(&mut project.entry_files),
        )?;
        let mut entries: Vec<_> = selected.iter().map(catalog::Selected::module).collect();
        entries.sort_unstable();
        entries.dedup();
        bundle::bundle_entries(&registry, entries.into_iter()).map_err(BuildError::Bundle)?
    };
    // A failed publish must not leave the old fingerprint certifying partly replaced files.
    if let Some(old) = &mut previous {
        old.inputs.clear();
        write_changed(&state_path, &serde_json::to_vec(old)?)?;
    }
    let outputs = emit::write(&out, &project, &generated, &js)?;
    let warning = selection_warning(selected.is_empty(), &generated.components, &mentions);
    let state =
        State { inputs: fingerprint.key, components: generated.components, selected, outputs };
    previous
        .iter()
        .flat_map(|old| old.outputs.difference(&state.outputs))
        .filter(|p| p.starts_with("sofi-assets"))
        .try_for_each(|path| remove_stale(&out, path))?;
    write_changed(&state_path, &serde_json::to_vec(&state)?)?;
    Ok(SyncResult { watches: fingerprint.watches, warning })
}

#[derive(Serialize, Deserialize)]
struct State {
    inputs: String,
    components: Vec<Component>,
    selected: BTreeSet<catalog::Selected>,
    outputs: BTreeSet<PathBuf>,
}

impl State {
    fn warning(&self, mentions: &UsedMentions) -> Option<String> {
        selection_warning(self.selected.is_empty(), &self.components, mentions)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputStatus {
    Complete,
    Incomplete,
}

fn output_status(previous: Option<&State>, out: &Path) -> OutputStatus {
    let complete = previous.is_some_and(|s| {
        s.outputs.iter().all(|p| safe_destination(out, p).is_ok_and(|f| fs::is_file(&f)))
    });
    if complete { OutputStatus::Complete } else { OutputStatus::Incomplete }
}

#[derive(Clone, Copy)]
struct PlanInputs<'a> {
    key: &'a str,
    module: &'a Path,
    mentions: &'a UsedMentions,
    outputs: OutputStatus,
}

#[derive(Debug, PartialEq, Eq)]
enum Plan {
    Reuse,
    Rebuild,
}

fn plan(previous: Option<&State>, inputs: PlanInputs<'_>) -> Plan {
    if previous.is_some_and(|state| {
        state.inputs == inputs.key
            && state.outputs.contains(inputs.module)
            && inputs.outputs == OutputStatus::Complete
            && state.selected == catalog::select(&state.components, inputs.mentions)
    }) {
        Plan::Reuse
    } else {
        Plan::Rebuild
    }
}

fn selection_warning(
    empty: bool,
    components: &[Component],
    mentions: &UsedMentions,
) -> Option<String> {
    if empty { catalog::unknown_warning(components, mentions) } else { None }
}

fn remove_stale(out: &Path, path: &Path) -> io::Result<()> {
    let dest = safe_destination(out, path)?;
    if fs::is_file(&dest) {
        fs::remove_file(dest)?;
    }
    Ok(())
}

fn safe_destination(out: &Path, path: &Path) -> io::Result<PathBuf> {
    let destination = out.join(path);
    if crate::link_under(out, &destination)?.is_some() {
        return Err(invalid(format!("output is a symlink: {}", destination.display())));
    }
    Ok(destination)
}

fn at_path(path: &Path, err: &io::Error) -> io::Error {
    io::Error::new(err.kind(), format!("{}: {err}", path.display()))
}

/// Reads a text input as bytes before decoding or parsing it.
///
/// # Errors
/// Returns an I/O error if the file is unreadable or larger than 64 MiB.
///
/// # Examples
/// ```
/// let bytes = sofi::build::read_text_bytes(std::path::Path::new("Cargo.toml"))?;
/// assert!(!bytes.is_empty());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn read_text_bytes(path: &Path) -> io::Result<Vec<u8>> {
    crate::files::read::text_bytes(path)
}

fn text_bytes(path: &Path) -> io::Result<Vec<u8>> {
    read_text_bytes(path).map_err(|err| at_path(path, &err))
}

fn write_changed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match fs::unchanged(path, bytes) {
        Ok(true) => Ok(()),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        Ok(false) | Err(_) => fs::replace(path, bytes),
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
    use super::*;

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
    use super::*;

    #[test]
    fn no_selection_only_warns_about_markup_tags_on_cold_and_warm_builds() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let out = root.join("out");
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sync-kit");
        let config =
            format!("[dependencies]\n'@acme/kit'={{path={:?}}}\n", project.to_str().unwrap());
        sofi_io::fixtures::write(root.join("sofi.toml"), config).unwrap();
        sofi_io::fixtures::create_dir(root.join("src")).unwrap();
        let source = root.join("src/lib.rs");
        sofi_io::fixtures::write(&source, "fn page() { html! { other-notice {} } }").unwrap();
        let cold = sync_project(root, &out, None).unwrap().warning.unwrap();
        assert!(cold.contains("<other-notice>") && cold.contains("Check the tag spelling"));
        assert_eq!(sync_project(root, &out, None).unwrap().warning, Some(cold));
        sofi_io::fixtures::write(&source, r#"const SLUG: &str = "non-ui-slug";"#).unwrap();
        assert!(sync_project(root, &out, None).unwrap().warning.is_none());
        sofi_io::fixtures::write(&source, "fn page() { html! { x-button {} other-notice {} } }")
            .unwrap();
        assert!(sync_project(root, &out, None).unwrap().warning.is_none());
        sofi_io::fixtures::write(source, "").unwrap();
        assert!(sync_project(root, &out, None).unwrap().warning.is_none());
    }
}

#[cfg(test)]
mod plan_tests {
    use super::*;

    fn unpack_ui(dir: &Path) -> io::Result<()> {
        fs::fixtures::write(
            dir.join("package.json"),
            r#"{"name":"ui","version":"1.0.0","customElements":"cem.json"}"#,
        )?;
        fs::fixtures::write(
            dir.join("cem.json"),
            r#"{"modules":[{"path":"button.js","declarations":[
                    {"name":"Button","customElement":true,"tagName":"x-button"}
                ]}]}"#,
        )?;
        fs::fixtures::write(dir.join("ui.min.js"), "import 'base';")
    }

    fn unpack_base(dir: &Path) -> io::Result<()> {
        fs::fixtures::write(dir.join("package.json"), r#"{"name":"base","version":"1.0.0"}"#)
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
        fs::fixtures::write(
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
        fs::fixtures::create_dir(root.join("src")).unwrap();
        fs::fixtures::write(root.join("src/lib.rs"), "fn page() { html! { x-button {} } }")
            .unwrap();
        let error = sync().unwrap_err();
        assert!(format!("{error:?}").contains("SOFI0822"));
        assert!(
            matches!(&error, BuildError::Bundle(message) if message.contains("index.js")),
            "{error}"
        );
        fs::fixtures::write(package.path().join("index.js"), "globalThis.loaded();").unwrap();
        drop(sync().unwrap());
    }

    #[test]
    fn retrying_original_inputs_repairs_a_partially_published_build() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        let kit = root.join("kit");
        fs::fixtures::create_dir(&kit).unwrap();
        fs::fixtures::write(kit.join("package.json"), r#"{"name":"kit"}"#).unwrap();
        let config = root.join("sofi.toml");
        let original = "[dependencies]\nkit={path='kit', assets=['icon.svg']}\n";
        let source = kit.join("icon.svg");
        let published = out.join("sofi-assets/kit/icon.svg");
        let sync = || sync_used_bundle_to_out_dir(root, &out, None);
        fs::fixtures::write(&config, original).unwrap();
        fs::fixtures::write(&source, "original").unwrap();
        let watches = sync().unwrap();
        assert_eq!(fs::read(&published).unwrap(), b"original");

        // Fail after replacing the asset, leaving every original output present.
        fs::fixtures::create_dir(out.join("blocked.rs")).unwrap();
        fs::fixtures::write(&config, format!("{original}[build]\nmodule='blocked.rs'\n")).unwrap();
        fs::fixtures::write(&source, "replacement").unwrap();
        assert!(matches!(sync(), Err(BuildError::Io(_))));
        assert_eq!(fs::read(&published).unwrap(), b"replacement");

        fs::fixtures::write(config, original).unwrap();
        fs::fixtures::write(source, "original").unwrap();
        assert_eq!(sync().unwrap(), watches);
        assert_eq!(fs::read(published).unwrap(), b"original");
    }

    #[cfg(unix)]
    #[test]
    fn failed_comparison_does_not_replace_the_output() {
        let tmp = tempfile::tempdir().unwrap();
        let output = tmp.path().join("ui.rs");
        fs::fixtures::symlink("ui.rs", &output).unwrap();
        let error = fs::open(&output).unwrap_err();
        let failed = write_changed(&output, b"new").unwrap_err();
        assert_eq!(failed.raw_os_error(), error.raw_os_error());
        assert!(fs::is_symlink(&output));
    }

    #[test]
    fn reuse_requires_matching_inputs_selection_module_and_complete_outputs() {
        let mentions = UsedMentions::default();
        let inputs = || PlanInputs {
            key: "key",
            module: Path::new("ui.rs"),
            mentions: &mentions,
            outputs: OutputStatus::Complete,
        };
        let state = State {
            inputs: "key".into(),
            components: Vec::new(),
            selected: BTreeSet::new(),
            outputs: [PathBuf::from("ui.rs")].into(),
        };
        assert_eq!(plan(Some(&state), inputs()), Plan::Reuse);
        assert_eq!(plan(None, inputs()), Plan::Rebuild);
        assert_eq!(plan(Some(&state), PlanInputs { key: "other", ..inputs() }), Plan::Rebuild);
        assert_eq!(
            plan(Some(&state), PlanInputs { module: Path::new("other.rs"), ..inputs() }),
            Plan::Rebuild
        );
        assert_eq!(
            plan(Some(&state), PlanInputs { outputs: OutputStatus::Incomplete, ..inputs() }),
            Plan::Rebuild
        );
        let changed = State {
            selected: serde_json::from_str(r#"[["x-button","kit/button.js"]]"#).unwrap(),
            ..state
        };
        assert_eq!(plan(Some(&changed), inputs()), Plan::Rebuild);
    }
}
