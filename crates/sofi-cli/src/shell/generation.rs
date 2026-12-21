//! Bridge manifest comparison and markup lint requests to the generator.

use std::path::PathBuf;

use sofi::Cache;
use sofi_core::{
    elements::{
        self, FileFinding, Kept, LintRequest, Manifest, ManifestComparison, ManifestDiff, Selection,
    },
    exchange::InCache,
    file::{self, Cause},
    package_json::PackageJson,
};

use crate::shell::{filesystem::read_text, registry::in_cache};

/// Compares the selected elements of the two manifests as the generated Rust sees them.
pub(crate) fn compare_manifests(
    cache: Option<&Cache>,
    comparison: &ManifestComparison,
) -> Result<ManifestDiff, elements::Error> {
    let old = generate_selection(cache, &comparison.before, &comparison.selection)?;
    let new = generate_selection(cache, &comparison.after, &comparison.selection)?;
    let kept = old.as_ref().or(new.as_ref()).map(|_| Kept::Elements).unwrap_or(Kept::Nothing);
    let changes = sofi::diff::diff(old.as_ref(), new.as_ref());
    Ok(ManifestDiff { after: comparison.after.clone(), changes, kept })
}

/// The `custom-elements.json` of `manifest`, and the cache the generator
/// needs for it: a file is its own path; a cached manifest is found through
/// the `customElements` of its package.json, in the cache only when it holds
/// the directory the integrity `manifest` names.
fn resolve_manifest<'cache>(
    cache: Option<&'cache Cache>,
    manifest: &Manifest,
) -> Result<(PathBuf, Option<&'cache Cache>), elements::Error> {
    let unreadable = |source| elements::Error::Unreadable { manifest: manifest.clone(), source };
    let (id, integrity) = match manifest {
        Manifest::File(path) => return Ok((path.clone(), None)),
        Manifest::Cached(release) => (&release.0, &release.1),
    };
    let uncached = || unreadable(file::Error::Uncached(id.clone()));
    let package_cache = cache.ok_or_else(uncached)?;
    let InCache::Dir(package_dir) = in_cache(Some(package_cache), integrity) else {
        return Err(uncached());
    };
    let package_json = package_dir.join("package.json");
    let text = read_text(&package_json).map_err(|error| {
        unreadable(file::Error::Read { path: package_json.clone(), cause: Cause::from(&error) })
    })?;
    let path = serde_json::from_str::<PackageJson>(&text)
        .ok()
        .and_then(|package| package.custom_elements_target())
        .map(|target| target.join_under(&package_dir))
        .ok_or_else(|| elements::Error::NoElements { manifest: manifest.clone() })?;
    Ok((path, Some(package_cache)))
}

/// Generates the selected elements of one manifest. An empty selection returns `None`.
fn generate_selection(
    cache: Option<&Cache>,
    manifest: &Manifest,
    selection: &Selection,
) -> Result<Option<sofi::GeneratedModule>, elements::Error> {
    let (path, manifest_cache) = resolve_manifest(cache, manifest)?;
    let selected = sofi::html::Elements::new(&path)
        .only(selection.only.iter().cloned())
        .except(selection.except.iter().cloned());
    let typed = selection.types.iter().fold(selected, sofi::Elements::types);
    let elements = manifest_cache
        .into_iter()
        .fold(typed, |builder, package_cache| builder.cache(package_cache.clone()));
    let is_empty_selection = |error: &sofi::Error| {
        matches!(error, sofi::Error::NothingSelected { .. } | sofi::Error::NoElements { .. })
    };
    elements.generate().map(Some).or_else(|errors| {
        let errors: Vec<sofi::Error> = errors.into_iter().collect();
        let reasons = errors.iter().map(error_chain).collect();
        errors
            .iter()
            .all(is_empty_selection)
            .then_some(None)
            .ok_or_else(|| elements::Error::Generator { manifest: manifest.clone(), reasons })
    })
}

/// What the generator said of the manifest `manifest`: no element, or each
/// of its errors.
fn manifest_error(manifest: &Manifest, errors: sofi::Errors) -> elements::Error {
    let errors: Vec<sofi::Error> = errors.into_iter().collect();
    if errors.iter().all(|error| matches!(error, sofi::Error::NoElements { .. })) {
        return elements::Error::NoElements { manifest: manifest.clone() };
    }
    elements::Error::Generator {
        manifest: manifest.clone(),
        reasons: errors.iter().map(error_chain).collect(),
    }
}

/// The text of `error` and of each error under it, as `a: b: c`.
fn error_chain(error: &sofi::Error) -> String {
    let error: &(dyn core::error::Error + 'static) = error;
    core::iter::successors(Some(error), |error| error.source())
        .map(crate::render::cause_message)
        .collect::<Vec<_>>()
        .join(": ")
}

/// Finds mistakes in each markup source under the tags the generator emits for the manifest(s).
pub(crate) fn lint_markup(
    cache: Option<&Cache>,
    request: &LintRequest,
) -> Result<Vec<FileFinding>, elements::Error> {
    let generated: Vec<_> =
        request
            .targets
            .iter()
            .map(|target| {
                let elements = sofi::html::Elements::new(&target.manifest)
                    .only(target.only.iter().cloned())
                    .except(target.except.iter().cloned())
                    .rename(target.rename.iter().cloned())
                    .cache(cache.cloned())
                    .pins(request.pins.clone());
                target.types.iter().fold(elements, sofi::Elements::types).generate().map_err(
                    |errors| manifest_error(&Manifest::File(target.manifest.clone()), errors),
                )
            })
            .collect::<Result<_, _>>()?;
    let linter = sofi::lint::Linter::from_modules(&generated);
    Ok(request
        .sources
        .iter()
        .flat_map(|source| {
            linter
                .check(&source.text, source.syntax)
                .into_iter()
                .map(|finding| FileFinding { file: source.path.clone(), finding })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use sofi_core::elements::{self, LintRequest};

    use crate::shell::generation::lint_markup;

    #[test]
    fn each_tag_a_rename_breaks_is_its_own_reason() {
        let request = LintRequest {
            targets: vec![elements::LintTarget {
                manifest: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../tests/fixtures/diff-old.json"),
                types: None,
                only: Vec::new(),
                except: Vec::new(),
                rename: vec!["x-*=*".parse().unwrap()],
            }],
            pins: None,
            sources: Vec::new(),
        };
        let message =
            lint_markup(None, &request).err().ok_or("the rename was accepted").unwrap().to_string();
        assert!(
            message.ends_with(
                r#": renaming <x-button> with "x-*" = "*" gives "button", which is not a custom element name; renaming <x-old> with "x-*" = "*" gives "old", which is not a custom element name"#
            ),
            "{message}"
        );
    }
}
