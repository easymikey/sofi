//! Cargo-driven bindings and self-contained browser assets. No CLI, Node, or network.

#![expect(
    clippy::disallowed_methods,
    reason = "the build-script adapter owns project and OUT_DIR I/O"
)]

pub mod bundle;
mod catalog;
mod emit;
mod error;
pub use error::BuildError;
mod project;

use crate::{Cache, used::UsedMentions};
use catalog::Component;
use project::Project;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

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
    let mut cargo = io::stdout().lock();
    let (cache, inputs) = cache_inputs(crate::packages::env_path);
    for key in inputs {
        writeln!(cargo, "cargo:rerun-if-env-changed={key}")?;
    }
    let watches = sync_used_bundle_to_out_dir(&root, &out, cache.as_ref())?;
    for path in watches {
        let value = path
            .to_str()
            .filter(|s| !s.contains(['\n', '\r']))
            .ok_or_else(|| invalid("Cargo watch paths must be single-line UTF-8"))?;
        writeln!(cargo, "cargo:rerun-if-changed={value}")?;
    }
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
    let at = |path: &Path, source| BuildError::Path { path: path.into(), source };
    fs::create_dir_all(out).map_err(|e| at(out, e))?;
    let out = fs::canonicalize(out).map_err(|e| at(out, e))?;
    let root = fs::canonicalize(root).map_err(|e| at(root, e))?;
    let project = project::load(&root, &out, cache)?;
    let mentions = project::mentions(&project)?;
    let state_path = out.join("sofi-fingerprint.txt");
    let mut previous: Option<State> =
        fs::read(&state_path).ok().and_then(|b| serde_json::from_slice(&b).ok());
    if previous.as_ref().is_some_and(|s| s.current(&project, &out, &mentions)) {
        return Ok(project.watches);
    }
    let generated = catalog::generate(&project, cache)?;
    let selected = catalog::select(&generated.components, &mentions);
    let registry = bundle::PackageRegistry::new(&project.cached, &project.local)
        .map_err(BuildError::Bundle)?
        .locked(project.entry_files.clone());
    let entries: BTreeSet<_> = selected.iter().map(|(_, module)| module.clone()).collect();
    let js = bundle::bundle_esm(&registry, &entries.into_iter().collect::<Vec<_>>())
        .map_err(BuildError::Bundle)?;
    // A failed publish must not leave the old fingerprint certifying partly replaced files.
    if let Some(old) = &mut previous {
        old.inputs.clear();
        write_changed(&state_path, &serde_json::to_vec(old)?)?;
    }
    let outputs = emit::write(&out, &project, &generated, &js)?;
    let state = State { inputs: project.key, components: generated.components, selected, outputs };
    for path in previous
        .iter()
        .flat_map(|old| old.outputs.difference(&state.outputs))
        .filter(|p| p.starts_with("sofi-assets"))
    {
        remove_stale(&out, path)?;
    }
    write_changed(&state_path, &serde_json::to_vec(&state)?)?;
    Ok(project.watches)
}

#[derive(Serialize, Deserialize)]
struct State {
    inputs: String,
    components: Vec<Component>,
    selected: BTreeSet<(String, String)>,
    outputs: BTreeSet<PathBuf>,
}

impl State {
    fn current(&self, project: &Project, out: &Path, mentions: &UsedMentions) -> bool {
        self.inputs == project.key
            && self.outputs.contains(Path::new(&project.module))
            && self.selected == catalog::select(&self.components, mentions)
            && self.outputs.iter().all(|p| safe_destination(out, p).is_ok_and(|f| f.is_file()))
    }
}

fn remove_stale(out: &Path, path: &Path) -> io::Result<()> {
    let dest = safe_destination(out, path)?;
    if dest.is_file() {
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

fn write_changed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    let parent = path.parent().ok_or_else(|| invalid("output has no directory"))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.persist(path)?;
    Ok(())
}

fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn cache_inputs(
    mut var: impl FnMut(&'static str) -> Option<PathBuf>,
) -> (Option<Cache>, BTreeSet<&'static str>) {
    let mut inputs = BTreeSet::new();
    let cache = Cache::from_env(|key| {
        inputs.insert(key);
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
