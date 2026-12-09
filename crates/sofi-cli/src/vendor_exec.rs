//! Shell execution for `--used` / `--bundle` vendoring and `sofi sync`.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use sofi::{Cache, PackageName, used::UsedMentions};
use sofi_core::{
    config::{Dependency, Source},
    exchange::{
        CodegenRequest, CustomDataOutputs, GenerationJob, VendorOutcome, VendorRequest,
        VendorWrite, VendorWriteSource,
    },
    file::{CopyPair, CopyStatus},
    package_json::{PackageJson, shipped_browser_plan},
    report::Format,
};

use crate::{
    bundle::{self, PackageRegistry},
    generate::{configured, report},
    shell,
};

/// Plans vendoring or bundling for `request`, reading manifests/ESM graphs from disk and `cache`.
pub(crate) fn plan(
    request: &VendorRequest,
    cache: Option<&Cache>,
) -> Result<VendorOutcome, Vec<String>> {
    let project_root = project_root(request);
    let registry =
        PackageRegistry::new(&request.packages, &request.libraries).map_err(|err| vec![err])?;
    let entry_specifiers = collect_entry_specifiers(request, project_root, cache)?;
    let targets = collect_package_targets(request)?;
    let stale = stale_bundles(&request.dir);

    if request.bundle {
        return plan_bundled(request, &registry, &entry_specifiers, (&targets, stale));
    }
    plan_unbundled(request, &registry, &entry_specifiers, (&targets, stale))
}

fn project_root(request: &VendorRequest) -> &Path {
    if request.manifest.is_some() {
        return Path::new(".");
    }
    request
        .config
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn collect_entry_specifiers(
    request: &VendorRequest,
    project_root: &Path,
    cache: Option<&Cache>,
) -> Result<Vec<String>, Vec<String>> {
    let mentions = request
        .used
        .then(|| Arc::new(UsedMentions::scan_project(project_root, Some(&request.dir))));
    if let Some(manifest) = &request.manifest {
        return manifest_specifiers(manifest, cache, mentions);
    }
    let jobs =
        if request.jobs.is_empty() { jobs_from_config(request)? } else { request.jobs.clone() };
    let generated_roots: BTreeSet<PathBuf> =
        jobs.iter().map(|job| bundle::canonical_or(&job.dir)).collect();
    let codegen_request = CodegenRequest {
        config: request.config.clone(),
        jobs,
        custom_data: CustomDataOutputs::default(),
        format: Format::Text,
        used: request.used,
        skip_vendor_dir: Some(request.dir.clone()),
        bundle_url: None,
    };
    let prepared = configured::jobs(&codegen_request, cache)
        .map_err(|problems| report::render_errors(problems, Format::Text).stderr)?;
    let mut specifiers = collect_job_specifiers(prepared)?;
    if !request.used {
        extend_vendor_only_roots(request, &generated_roots, &mut specifiers)?;
    }
    Ok(specifiers.into_iter().collect())
}

fn manifest_specifiers(
    manifest: &Path,
    cache: Option<&Cache>,
    mentions: Option<Arc<UsedMentions>>,
) -> Result<Vec<String>, Vec<String>> {
    let mut elements = sofi::html::Elements::new(manifest);
    if let Some(cache) = cache {
        elements = elements.cache(cache.clone());
    }
    if let Some(mentions) = mentions {
        elements = elements.used_in(mentions);
    }
    elements.selected_module_specifiers().map_err(|err| vec![err.to_string()])
}

fn collect_job_specifiers(
    prepared: Vec<(String, crate::generate::job::Job)>,
) -> Result<BTreeSet<String>, Vec<String>> {
    let mut specifiers = BTreeSet::new();
    for (_, job) in prepared {
        extend_single_job_specifiers(&job, &mut specifiers)?;
    }
    Ok(specifiers)
}

fn extend_single_job_specifiers(
    job: &crate::generate::job::Job,
    specifiers: &mut BTreeSet<String>,
) -> Result<(), Vec<String>> {
    for elements in job.custom_data_elements() {
        let selected =
            elements.selected_module_specifiers().map_err(|err| vec![err.to_string()])?;
        specifiers.extend(selected);
    }
    Ok(())
}

fn jobs_from_config(request: &VendorRequest) -> Result<Vec<GenerationJob>, Vec<String>> {
    let Ok(text) = std::fs::read_to_string(&request.config) else {
        return Ok(Vec::new());
    };
    let (dir, entries) = sofi_core::config::read_file(&request.config, &text)
        .map_err(|problems| problems.into_iter().map(|err| err.to_string()).collect::<Vec<_>>())?;
    let cached_by_name: BTreeMap<&PackageName, &PathBuf> =
        request.packages.iter().map(|(id, path)| (&id.name, path)).collect();
    Ok(entries
        .dependencies
        .into_iter()
        .filter_map(|(name, dep)| {
            config_dep_job(&name, dep, &dir, (&cached_by_name, &entries.pins))
        })
        .collect())
}

fn config_dep_job(
    name: &PackageName,
    dep: Dependency,
    config_dir: &Path,
    (cached_by_name, pins): (&BTreeMap<&PackageName, &PathBuf>, &sofi::Pins),
) -> Option<GenerationJob> {
    let Dependency::WithOutput(lib) = dep else {
        return None;
    };
    let pkg_dir = match &lib.source {
        Source::Path(rel) => Some(config_dir.join(rel)),
        Source::Registry(_) => cached_by_name.get(name).map(|p| (*p).clone()),
    }?;
    let custom_elements = read_custom_elements(&pkg_dir)?;
    let mut settings = lib.settings;
    settings.output = config_dir.join(&settings.output);
    settings.types = settings.types.map(|path| config_dir.join(path));
    settings.tokens = settings.tokens.into_iter().map(|path| config_dir.join(path)).collect();
    Some(GenerationJob {
        name: name.to_string(),
        dir: pkg_dir,
        custom_elements,
        settings,
        pins: pins.clone(),
    })
}

fn read_custom_elements(pkg_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(pkg_dir.join("package.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    json.get("customElements").and_then(serde_json::Value::as_str).map(str::to_owned)
}

fn extend_vendor_only_roots(
    request: &VendorRequest,
    generated_roots: &BTreeSet<PathBuf>,
    specifiers: &mut BTreeSet<String>,
) -> Result<(), Vec<String>> {
    for (id, pkg_dir) in &request.packages {
        add_package_entry_specifier(&id.name, pkg_dir, generated_roots, specifiers)?;
    }
    for lib_dir in &request.libraries {
        add_library_entry_specifier(lib_dir, generated_roots, specifiers)?;
    }
    Ok(())
}

fn add_library_entry_specifier(
    lib_dir: &Path,
    generated_roots: &BTreeSet<PathBuf>,
    specifiers: &mut BTreeSet<String>,
) -> Result<(), Vec<String>> {
    if let Some(name) = read_package_name(lib_dir) {
        add_package_entry_specifier(&name, lib_dir, generated_roots, specifiers)?;
    }
    Ok(())
}

fn add_package_entry_specifier(
    name: &PackageName,
    pkg_dir: &Path,
    generated_roots: &BTreeSet<PathBuf>,
    specifiers: &mut BTreeSet<String>,
) -> Result<(), Vec<String>> {
    if generated_roots.contains(&bundle::canonical_or(pkg_dir)) {
        return Ok(());
    }
    let Ok(text) = std::fs::read_to_string(pkg_dir.join("package.json")) else {
        return Ok(());
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Ok(());
    };
    if let Some(raw_cem) = json.get("customElements").and_then(serde_json::Value::as_str) {
        return collect_cem_specifiers(raw_cem, pkg_dir, specifiers);
    }
    if has_root_entry(&json, pkg_dir) {
        let _: bool = specifiers.insert(name.to_string());
    }
    Ok(())
}

fn collect_cem_specifiers(
    raw_cem: &str,
    pkg_dir: &Path,
    specifiers: &mut BTreeSet<String>,
) -> Result<(), Vec<String>> {
    let Ok(target) = raw_cem.parse::<sofi::PackagePath>() else {
        return Ok(());
    };
    let selected = sofi::html::Elements::new(target.join_under(pkg_dir))
        .selected_module_specifiers()
        .map_err(|err| vec![err.to_string()])?;
    specifiers.extend(selected);
    Ok(())
}

fn has_root_entry(json: &serde_json::Value, pkg_dir: &Path) -> bool {
    let exported = json
        .get("exports")
        .and_then(|exports| {
            sofi_core::exports::export_target(exports, ".", sofi_core::exports::BROWSER)
        })
        .is_some();
    let legacy = ["module", "main"].into_iter().any(|key| {
        json.get(key).and_then(serde_json::Value::as_str).is_some_and(|s| !s.is_empty())
    });
    exported || legacy || pkg_dir.join("index.js").is_file()
}

fn read_package_name(pkg_dir: &Path) -> Option<PackageName> {
    let text = std::fs::read_to_string(pkg_dir.join("package.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    json.get("name").and_then(serde_json::Value::as_str)?.parse().ok()
}

#[derive(Debug)]
struct PackageTarget {
    name: Option<PackageName>,
    root: PathBuf,
    dest_subdir: PathBuf,
}

fn collect_package_targets(request: &VendorRequest) -> Result<Vec<PackageTarget>, Vec<String>> {
    let mut targets: Vec<PackageTarget> = request
        .packages
        .iter()
        .map(|(id, root)| PackageTarget {
            name: Some(id.name.clone()),
            root: root.clone(),
            dest_subdir: PathBuf::from(id.to_string()),
        })
        .collect();
    let lib_targets = request
        .libraries
        .iter()
        .filter_map(|root| library_target(root).transpose())
        .collect::<Result<Vec<_>, String>>()
        .map_err(|err| vec![err])?;
    targets.extend(lib_targets);
    Ok(targets)
}

fn library_target(root: &Path) -> Result<Option<PackageTarget>, String> {
    let pkg_json_path = root.join("package.json");
    let Ok(text) = std::fs::read_to_string(&pkg_json_path) else {
        return Ok(None);
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Ok(None);
    };
    let Some(raw_name) = json.get("name").and_then(serde_json::Value::as_str) else {
        return Ok(None);
    };
    let name: PackageName = raw_name
        .parse()
        .map_err(|err| format!("cannot vendor the library at {}: {err}", root.display()))?;
    let subdir = match json.get("version").and_then(serde_json::Value::as_str) {
        Some(ver) => {
            let version = sofi_core::range::Version::parse(ver)
                .map_err(|_| format!("{ver} in {} is not a version", pkg_json_path.display()))?;
            PathBuf::from(format!("{name}@{version}"))
        }
        None => PathBuf::from(name.as_str()),
    };
    Ok(Some(PackageTarget { name: Some(name), root: root.to_path_buf(), dest_subdir: subdir }))
}

fn plan_bundled(
    request: &VendorRequest,
    registry: &PackageRegistry,
    entry_specifiers: &[String],
    (targets, stale): (&[PackageTarget], Vec<PathBuf>),
) -> Result<VendorOutcome, Vec<String>> {
    let bundled = bundle::bundle_esm(registry, entry_specifiers).map_err(|err| vec![err])?;
    let file_name = format!("bundle.{}.js", bundled.hash);
    let dest = request.dir.join(&file_name);
    let url_prefix = request.url_prefix.trim_end_matches('/');
    let bundle_url = format!("{url_prefix}/{file_name}");
    let removals: Vec<PathBuf> = stale.into_iter().filter(|path| *path != dest).collect();
    let asset_pairs = collect_asset_pairs(request, targets)?;

    let bundle_matches =
        std::fs::read(&dest).is_ok_and(|existing| existing == bundled.code.as_bytes());
    if request.check {
        return bundled_check_outcome(bundle_url, dest, bundle_matches, (removals, &asset_pairs));
    }

    let code_len = bundled.code.len();
    let writes = bundled_writes(dest.clone(), bundled.code, bundle_matches, &asset_pairs)?;
    let lines = vec![format!("bundled {} ({code_len} bytes)", dest.display())];
    Ok(VendorOutcome { writes, removals, drift: Vec::new(), bundle_url: Some(bundle_url), lines })
}

fn bundled_check_outcome(
    bundle_url: String,
    dest: PathBuf,
    bundle_matches: bool,
    (removals, asset_pairs): (Vec<PathBuf>, &[CopyPair]),
) -> Result<VendorOutcome, Vec<String>> {
    let asset_drift = changed_copy_pairs(asset_pairs)?.into_iter().map(|pair| pair.to.clone());
    let missing_bundle = (!bundle_matches).then_some(dest);
    let drift: Vec<PathBuf> =
        missing_bundle.into_iter().chain(removals).chain(asset_drift).collect();
    Ok(VendorOutcome { bundle_url: Some(bundle_url), drift, ..VendorOutcome::default() })
}

fn bundled_writes(
    dest: PathBuf,
    code: String,
    bundle_matches: bool,
    asset_pairs: &[CopyPair],
) -> Result<Vec<VendorWrite>, Vec<String>> {
    let bundle_write = (!bundle_matches).then(|| VendorWrite {
        destination: dest,
        source: VendorWriteSource::Bytes(code.into_bytes()),
    });
    let asset_writes = changed_copy_pairs(asset_pairs)?.into_iter().map(copy_write);
    Ok(bundle_write.into_iter().chain(asset_writes).collect())
}

fn plan_unbundled(
    request: &VendorRequest,
    registry: &PackageRegistry,
    entry_specifiers: &[String],
    (targets, stale): (&[PackageTarget], Vec<PathBuf>),
) -> Result<VendorOutcome, Vec<String>> {
    let reachable = if request.used {
        Some(bundle::reachable_package_files(registry, entry_specifiers).map_err(|err| vec![err])?)
    } else {
        None
    };
    let mut pairs = Vec::new();
    for target in targets {
        append_target_pairs(request, target, reachable.as_ref(), &mut pairs)?;
    }
    pairs.extend(collect_asset_pairs(request, targets)?);
    let pairs = dedup_copy_pairs(pairs);

    if request.check {
        let changed = changed_copy_pairs(&pairs)?.into_iter().map(|pair| pair.to.clone());
        let drift: Vec<PathBuf> = stale.into_iter().chain(changed).collect();
        return Ok(VendorOutcome { drift, ..VendorOutcome::default() });
    }
    let writes: Vec<VendorWrite> =
        changed_copy_pairs(&pairs)?.into_iter().map(copy_write).collect();
    let lines = unbundled_lines(writes.len(), stale.is_empty(), &request.dir);
    Ok(VendorOutcome { writes, removals: stale, drift: Vec::new(), bundle_url: None, lines })
}

fn append_target_pairs(
    request: &VendorRequest,
    target: &PackageTarget,
    reachable: Option<&BTreeMap<PathBuf, BTreeSet<PathBuf>>>,
    pairs: &mut Vec<CopyPair>,
) -> Result<(), Vec<String>> {
    let files = select_target_files(request, target, reachable)?;
    for rel in files {
        pairs.push(CopyPair {
            from: target.root.join(&rel),
            to: request.dir.join(&target.dest_subdir).join(&rel),
        });
    }
    Ok(())
}

fn unbundled_lines(written: usize, stale_empty: bool, dir: &Path) -> Vec<String> {
    if written == 0 && stale_empty {
        Vec::new()
    } else {
        vec![format!("vendored {written} file(s) into {}", dir.display())]
    }
}

fn select_target_files(
    request: &VendorRequest,
    target: &PackageTarget,
    reachable: Option<&BTreeMap<PathBuf, BTreeSet<PathBuf>>>,
) -> Result<Vec<PathBuf>, Vec<String>> {
    if let Some(map) = reachable {
        let canonical = std::fs::canonicalize(&target.root).unwrap_or_else(|_| target.root.clone());
        let files = map
            .get(&target.root)
            .or_else(|| map.get(&canonical))
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default();
        return Ok(files);
    }
    if let Some((name, bundle_path)) =
        target.name.as_ref().and_then(|name| request.bundle_file(name).map(|b| (name, b)))
    {
        return verify_bundle_file(request, target, name, bundle_path);
    }
    let all_files = shell::list_package_files(&target.root, Some(&request.dir), None)
        .map_err(|err| vec![err.to_string()])?;
    let Ok(text) = std::fs::read_to_string(target.root.join("package.json")) else {
        return Ok(Vec::new());
    };
    let browser: PackageJson = serde_json::from_str(&text).unwrap_or_default();
    let asset_paths: Vec<PathBuf> = target
        .name
        .as_ref()
        .and_then(|name| request.assets.get(name))
        .into_iter()
        .flatten()
        .map(|a| a.as_path().to_path_buf())
        .collect();
    let plan = shipped_browser_plan(&browser, &all_files, &asset_paths);
    Ok(plan.shipped_files.into_iter().map(|p| PathBuf::from(p.as_str())).collect())
}

fn verify_bundle_file(
    request: &VendorRequest,
    target: &PackageTarget,
    name: &PackageName,
    bundle_path: &Path,
) -> Result<Vec<PathBuf>, Vec<String>> {
    let selected = vec![bundle_path.to_path_buf()];
    let listed = shell::list_package_files(&target.root, Some(&request.dir), Some(&selected))
        .map_err(|err| vec![err.to_string()])?;
    if !listed.iter().any(|file| file == bundle_path) {
        return Err(vec![format!(
            "{name} does not contain the configured bundle {}",
            bundle_path.display()
        )]);
    }
    Ok(selected)
}

fn collect_asset_pairs(
    request: &VendorRequest,
    targets: &[PackageTarget],
) -> Result<Vec<CopyPair>, Vec<String>> {
    let mut pairs = Vec::new();
    for target in targets {
        extend_target_asset_pairs(request, target, &mut pairs)?;
    }
    Ok(dedup_copy_pairs(pairs))
}

fn extend_target_asset_pairs(
    request: &VendorRequest,
    target: &PackageTarget,
    pairs: &mut Vec<CopyPair>,
) -> Result<(), Vec<String>> {
    let Some(name) = target.name.as_ref() else {
        return Ok(());
    };
    let Some(assets) = request.assets.get(name).filter(|list| !list.is_empty()) else {
        return Ok(());
    };
    let all_files = shell::list_package_files(&target.root, Some(&request.dir), None)
        .map_err(|err| vec![err.to_string()])?;
    let ordinary: Vec<&PathBuf> = all_files
        .iter()
        .filter(|file| sofi_core::package_json::ordinary_package_file(file))
        .collect();
    for asset in assets {
        extend_matched_asset((name, target, asset.as_path(), &request.dir), &ordinary, pairs)?;
    }
    Ok(())
}

fn extend_matched_asset(
    (name, target, asset_path, out_dir): (&PackageName, &PackageTarget, &Path, &Path),
    ordinary: &[&PathBuf],
    pairs: &mut Vec<CopyPair>,
) -> Result<(), Vec<String>> {
    let matched: Vec<CopyPair> = ordinary
        .iter()
        .filter(|rel| sofi_core::paths::inside(rel, asset_path))
        .map(|rel| CopyPair {
            from: target.root.join(rel),
            to: out_dir.join(&target.dest_subdir).join(rel),
        })
        .collect();
    if matched.is_empty() {
        return Err(vec![format!(
            "{name} lists the asset {} and the package has no such file",
            asset_path.display()
        )]);
    }
    pairs.extend(matched);
    Ok(())
}

fn dedup_copy_pairs(pairs: Vec<CopyPair>) -> Vec<CopyPair> {
    let by_dest: BTreeMap<PathBuf, PathBuf> =
        pairs.into_iter().map(|pair| (pair.to, pair.from)).collect();
    by_dest.into_iter().map(|(to, from)| CopyPair { from, to }).collect()
}

fn copy_write(pair: &CopyPair) -> VendorWrite {
    VendorWrite { destination: pair.to.clone(), source: VendorWriteSource::Copy(pair.from.clone()) }
}

fn changed_copy_pairs(pairs: &[CopyPair]) -> Result<Vec<&CopyPair>, Vec<String>> {
    let mut changed = Vec::new();
    for pair in pairs {
        push_if_changed(pair, &mut changed)?;
    }
    Ok(changed)
}

fn push_if_changed<'a>(pair: &'a CopyPair, out: &mut Vec<&'a CopyPair>) -> Result<(), Vec<String>> {
    match shell::check_copy(pair) {
        Ok(CopyStatus::Unchanged) => Ok(()),
        Ok(CopyStatus::Copy { .. }) => {
            out.push(pair);
            Ok(())
        }
        Err(err) => Err(vec![err.to_string()]),
    }
}

fn stale_bundles(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|ft| ft.is_file()))
        .filter(|entry| entry.file_name().to_str().is_some_and(is_bundle_filename))
        .map(|entry| entry.path())
        .collect()
}

fn is_bundle_filename(name: &str) -> bool {
    let Some(stem) = name.strip_prefix("bundle.").and_then(|s| s.strip_suffix(".js")) else {
        return false;
    };
    stem.len() == 12 && stem.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_target_rejects_traversal_version() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"evil","version":"../../escaped"}"#,
        )
        .unwrap();
        let err = library_target(dir.path()).unwrap_err();
        assert!(err.contains("is not a version"), "{err}");
    }
}
