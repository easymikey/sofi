//! Shell execution for `--used` / `--bundle` vendoring and `sofi sync`.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use sha2::Digest as _;
use sofi::{
    Cache, PackageName,
    build::bundle::{self, BundleError, PackageRegistry},
    used::UsedMentions,
};
use sofi_core::{
    command::VendorError,
    config::AssetPath,
    exchange::{
        CodegenRequest, CustomDataOutputs, VENDORED_FILE_MODE, VendorOutcome, VendorRequest,
        VendorWrite, VendorWriteSource,
    },
    file::{Cause, CopyPair, CopyStatus, Error as FileError},
    package_json::{PackageJson, ordinary_package_file, shipped_browser_plan},
    report::Format,
};

use crate::{
    generate::{configured, report},
    render::GenerationError,
    shell::{filesystem, listing},
};

// The shell exchange carries rendered stderr lines. Resolve typed diagnostics here,
// before returning those lines to either vendor or sync.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
enum PlanningError {
    #[error("{0}")]
    #[diagnostic(code(SOFI0810))]
    Registry(#[source] BundleError),
    #[error("{0}")]
    #[diagnostic(code(SOFI0811))]
    Trace(#[source] BundleError),
    #[error(transparent)]
    #[diagnostic(code(SOFI0812))]
    Destination(std::io::Error),
    #[error("{0}")]
    #[diagnostic(code(SOFI0822))]
    Bundle(#[source] BundleError),
}

fn lines(error: impl miette::Diagnostic) -> Vec<String> {
    report::render_errors([error], Format::Text).stderr
}

fn generator_lines(errors: sofi::Errors) -> Vec<String> {
    errors.into_iter().flat_map(|error| lines(GenerationError(&error))).collect()
}

/// Plans vendoring or bundling for `request`, reading manifests/ESM graphs from disk and `cache`.
pub(crate) fn plan(
    request: &VendorRequest,
    cache: Option<&Cache>,
) -> Result<VendorOutcome, Vec<String>> {
    let registry = PackageRegistry::new(&request.packages, &request.libraries)
        .map_err(|err| lines(PlanningError::Registry(err)))?;
    let entry_specifiers = collect_entry_specifiers(request, cache)?;
    let targets = collect_package_targets(request)?;
    let stale = stale_bundles(&request.dir);

    if request.bundle {
        return plan_bundled(request, &registry, &entry_specifiers, (&targets, stale));
    }
    plan_unbundled(request, &registry, &entry_specifiers, (&targets, stale))
}

fn canonicalize_or_keep(path: &Path) -> PathBuf {
    sofi_fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn collect_entry_specifiers(
    request: &VendorRequest,
    cache: Option<&Cache>,
) -> Result<Vec<String>, Vec<String>> {
    let scan = || {
        Arc::new(UsedMentions::scan_project_paths(
            Path::new("."),
            Some(&request.dir),
            &request.scan,
        ))
    };
    if let Some(manifest) = &request.manifest {
        return sofi::html::Elements::new(manifest)
            .cache(cache.cloned())
            .used_in(request.used.then(scan))
            .selected_module_specifiers()
            .map_err(generator_lines);
    }
    let generated_roots: BTreeSet<PathBuf> =
        request.jobs.iter().map(|job| canonicalize_or_keep(&job.dir)).collect();
    let codegen_request = CodegenRequest {
        config: request.config.clone(),
        jobs: request.jobs.clone(),
        custom_data: CustomDataOutputs::default(),
        format: Format::Text,
        used: request.used,
        // An explicit CLI output is relative to the process, not the config directory.
        skip_vendor_dir: Some(
            sofi_fs::absolute(&request.dir)
                .map_err(|err| lines(PlanningError::Destination(err)))?,
        ),
        scan: request.scan.clone(),
        data_attributes: None,
        bundle_url: None,
        stylesheet_urls: None,
    };
    let prepared = configured::jobs(&codegen_request, cache)
        .map_err(|problems| report::render_errors(problems, Format::Text).stderr)?;
    let job_specifiers = prepared
        .iter()
        .flat_map(|(_, job)| job.vendor_elements())
        .map(|elements| elements.selected_module_specifiers().map_err(generator_lines))
        .collect::<Result<Vec<_>, _>>()?;
    let vendor_only = (!request.used)
        .then(|| vendor_only_specifiers(request, &generated_roots))
        .transpose()?
        .into_iter()
        .flatten();
    Ok(job_specifiers
        .into_iter()
        .flatten()
        .chain(vendor_only)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

fn vendor_only_specifiers(
    request: &VendorRequest,
    generated_roots: &BTreeSet<PathBuf>,
) -> Result<Vec<String>, Vec<String>> {
    let packages = request.packages.iter().map(|(id, dir)| (Some(&id.name), dir.as_path()));
    let libraries = request.libraries.iter().map(|dir| (None, dir.as_path()));
    let batches = packages
        .chain(libraries)
        .map(|(name, dir)| package_entry_specifiers(name, dir, generated_roots))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(batches.into_iter().flatten().collect())
}

fn package_entry_specifiers(
    name: Option<&PackageName>,
    pkg_dir: &Path,
    generated_roots: &BTreeSet<PathBuf>,
) -> Result<Vec<String>, Vec<String>> {
    if generated_roots.contains(&canonicalize_or_keep(pkg_dir)) {
        return Ok(Vec::new());
    }
    let Ok(text) = filesystem::read_text(pkg_dir.join("package.json")) else {
        return Ok(Vec::new());
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Ok(Vec::new());
    };
    let Some(name) = name
        .cloned()
        .or_else(|| json.get("name").and_then(serde_json::Value::as_str)?.parse().ok())
    else {
        return Ok(Vec::new());
    };
    if let Some(raw_cem) = json.get("customElements").and_then(serde_json::Value::as_str) {
        return match raw_cem.parse::<sofi::PackagePath>() {
            Ok(target) => sofi::html::Elements::new(target.join_under(pkg_dir))
                .selected_module_specifiers()
                .map_err(generator_lines),
            Err(_) => Ok(Vec::new()),
        };
    }
    Ok(has_root_entry(&json, pkg_dir).then(|| name.to_string()).into_iter().collect())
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

#[derive(Debug)]
pub(crate) struct PackageTarget {
    pub(crate) name: Option<PackageName>,
    pub(crate) root: PathBuf,
    pub(crate) dest_subdir: PathBuf,
}

#[derive(Debug, Clone)]
struct OrderedAsset {
    pair: CopyPair,
    url: Option<String>,
}

#[derive(Debug)]
struct CssBundle {
    dest: PathBuf,
    url: String,
    bytes: Vec<u8>,
}

fn collect_package_targets(request: &VendorRequest) -> Result<Vec<PackageTarget>, Vec<String>> {
    let cached = request.packages.iter().map(|(id, root)| PackageTarget {
        name: Some(id.name.clone()),
        root: root.clone(),
        dest_subdir: PathBuf::from(id.to_string()),
    });
    let lib_targets = request
        .libraries
        .iter()
        .filter_map(|root| library_target(root).transpose())
        .collect::<Result<Vec<_>, VendorError>>()
        .map_err(lines)?;
    Ok(cached.chain(lib_targets).collect())
}

pub(crate) fn library_target(root: &Path) -> Result<Option<PackageTarget>, VendorError> {
    let pkg_json_path = root.join("package.json");
    let Ok(text) = filesystem::read_text(&pkg_json_path) else {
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
        .map_err(|err| VendorError::Library { path: root.to_owned(), source: err })?;
    let version = json
        .get("version")
        .and_then(serde_json::Value::as_str)
        .map(|ver| {
            sofi_core::range::Version::parse(ver)
                .map_err(|_| VendorError::NotAVersion { text: ver.to_owned(), path: pkg_json_path })
        })
        .transpose()?;
    let subdir = match version {
        Some(version) => PathBuf::from(format!("{name}@{version}")),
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
    let bundled = bundle::bundle_esm(registry, entry_specifiers)
        .map_err(|err| lines(PlanningError::Bundle(err)))?;
    let file_name = format!("bundle.{}.js", bundled.hash);
    let js_dest = request.dir.join(&file_name);
    let url_prefix = request.url_prefix.trim_end_matches('/');
    let bundle_url = format!("{url_prefix}/{file_name}");
    let ordered_assets = collect_ordered_assets(request, targets)?;
    let css_assets: Vec<&OrderedAsset> =
        ordered_assets.iter().filter(|asset| is_css_file(&asset.pair.to)).collect();
    let css_bundle = bundle_css(&request.dir, url_prefix, &css_assets)?;
    let stylesheet_urls: Vec<String> = css_bundle.iter().map(|css| css.url.clone()).collect();
    let asset_pairs = CopyPair::vendor_copies(ordered_assets.into_iter().map(|asset| asset.pair))
        .map_err(lines)?;
    let kept: BTreeSet<&Path> = asset_pairs.iter().map(|pair| pair.to.as_path()).collect();
    let is_current_css = |path: &Path| css_bundle.as_ref().is_some_and(|css| path == css.dest);
    let removals: Vec<PathBuf> = stale
        .into_iter()
        .chain(unbundled_files(request, targets))
        .filter(|path| *path != js_dest && !is_current_css(path) && !kept.contains(path.as_path()))
        .collect();

    let js_matches =
        filesystem::guarded_output_matches(&request.dir, &js_dest, bundled.code.as_bytes())
            .map_err(lines)?;
    let css_matches = css_bundle
        .as_ref()
        .map(|css| filesystem::guarded_output_matches(&request.dir, &css.dest, &css.bytes))
        .transpose()
        .map_err(lines)?;
    if request.check {
        return bundled_check_outcome(
            (bundle_url, stylesheet_urls),
            (js_dest, js_matches),
            (css_bundle, css_matches),
            (removals, &asset_pairs),
        );
    }

    let code_len = bundled.code.len();
    let css_line = css_bundle
        .as_ref()
        .map(|css| format!("bundled {} ({} bytes)", css.dest.display(), css.bytes.len()));
    let writes = bundled_writes(
        (js_dest.clone(), bundled.code, js_matches),
        (css_bundle, css_matches),
        &asset_pairs,
    )?;
    let lines = std::iter::once(format!("bundled {} ({code_len} bytes)", js_dest.display()))
        .chain(css_line)
        .collect();
    Ok(VendorOutcome {
        writes,
        removals,
        drift: Vec::new(),
        bundle_url: Some(bundle_url),
        stylesheet_urls,
        lines,
    })
}

fn bundled_check_outcome(
    (bundle_url, stylesheet_urls): (String, Vec<String>),
    (js_dest, js_matches): (PathBuf, bool),
    (css_bundle, css_matches): (Option<CssBundle>, Option<bool>),
    (removals, asset_pairs): (Vec<PathBuf>, &[CopyPair]),
) -> Result<VendorOutcome, Vec<String>> {
    let asset_drift = changed_copy_pairs(asset_pairs)?.into_iter().map(|pair| pair.to.clone());
    let missing_js = (!js_matches).then_some(js_dest);
    let missing_css = css_bundle.filter(|_| css_matches == Some(false)).map(|css| css.dest);
    let drift: Vec<PathBuf> =
        missing_js.into_iter().chain(missing_css).chain(removals).chain(asset_drift).collect();
    Ok(VendorOutcome {
        bundle_url: Some(bundle_url),
        stylesheet_urls,
        drift,
        ..VendorOutcome::default()
    })
}

fn bundled_writes(
    (js_dest, code, js_matches): (PathBuf, String, bool),
    (css_bundle, css_matches): (Option<CssBundle>, Option<bool>),
    asset_pairs: &[CopyPair],
) -> Result<Vec<VendorWrite>, Vec<String>> {
    let js_write = (!js_matches).then(|| VendorWrite {
        destination: js_dest,
        source: VendorWriteSource::Bytes(code.into_bytes()),
    });
    let css_write = css_bundle.filter(|_| css_matches == Some(false)).map(|css| VendorWrite {
        destination: css.dest,
        source: VendorWriteSource::Bytes(css.bytes),
    });
    let asset_writes = changed_copy_pairs(asset_pairs)?.into_iter().map(copy_write);
    Ok(js_write.into_iter().chain(css_write).chain(asset_writes).collect())
}

fn plan_unbundled(
    request: &VendorRequest,
    registry: &PackageRegistry,
    entry_specifiers: &[String],
    (targets, stale): (&[PackageTarget], Vec<PathBuf>),
) -> Result<VendorOutcome, Vec<String>> {
    let reachable = if request.used {
        Some(
            bundle::reachable_package_files(registry, entry_specifiers)
                .map_err(|err| lines(PlanningError::Trace(err)))?,
        )
    } else {
        None
    };
    let target_pairs = targets
        .iter()
        .map(|target| target_pairs(request, target, reachable.as_ref()))
        .collect::<Result<Vec<_>, _>>()?;
    let ordered_assets = collect_ordered_assets(request, targets)?;
    let stylesheet_urls = css_urls_for(&ordered_assets)?;
    let asset_pairs = ordered_assets.into_iter().map(|asset| asset.pair);
    let pairs = CopyPair::vendor_copies(target_pairs.into_iter().flatten().chain(asset_pairs))
        .map_err(lines)?;

    if request.check {
        let changed = changed_copy_pairs(&pairs)?.into_iter().map(|pair| pair.to.clone());
        let drift: Vec<PathBuf> = stale.into_iter().chain(changed).collect();
        return Ok(VendorOutcome { drift, stylesheet_urls, ..VendorOutcome::default() });
    }
    let writes: Vec<VendorWrite> =
        changed_copy_pairs(&pairs)?.into_iter().map(copy_write).collect();
    let lines = if writes.is_empty() && stale.is_empty() {
        Vec::new()
    } else {
        vec![format!("vendored {} file(s) into {}", writes.len(), request.dir.display())]
    };
    Ok(VendorOutcome {
        writes,
        removals: stale,
        drift: Vec::new(),
        bundle_url: None,
        stylesheet_urls,
        lines,
    })
}

fn target_pairs(
    request: &VendorRequest,
    target: &PackageTarget,
    reachable: Option<&BTreeMap<PathBuf, BTreeSet<PathBuf>>>,
) -> Result<Vec<CopyPair>, Vec<String>> {
    let files = select_target_files(request, target, reachable)?;
    Ok(files
        .into_iter()
        .map(|rel| CopyPair {
            from: target.root.join(&rel),
            to: request.dir.join(&target.dest_subdir).join(&rel),
        })
        .collect())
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
    let all_files =
        listing::package_files(&target.root, Some(&request.dir), None).map_err(lines)?;
    let Ok(text) = filesystem::read_text(target.root.join("package.json")) else {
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
    let listed =
        listing::package_files(&target.root, Some(&request.dir), Some(&selected)).map_err(lines)?;
    if !listed.iter().any(|file| file == bundle_path) {
        return Err(lines(VendorError::MissingBundle {
            name: name.clone(),
            path: bundle_path.to_owned(),
        }));
    }
    Ok(selected)
}

pub(crate) fn url_path(path: &Path) -> Option<String> {
    path.components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => Some(part.to_str().map(str::to_owned)),
            std::path::Component::Prefix(_)
            | std::path::Component::RootDir
            | std::path::Component::CurDir
            | std::path::Component::ParentDir => None,
        })
        .collect::<Option<Vec<_>>>()
        .map(|parts| parts.join("/"))
}

pub(crate) fn is_css_file(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("css"))
}

pub(crate) fn unique_in_order<T, K>(items: impl Iterator<Item = T>, key: impl Fn(&T) -> K) -> Vec<T>
where
    K: Ord,
{
    let mut seen = BTreeMap::new();
    items
        .filter(|item| {
            let next = seen.len();
            *seen.entry(key(item)).or_insert(next) == next
        })
        .collect()
}

pub(crate) fn package_css_urls(
    root: &Path,
    dest_subdir: &Path,
    url_prefix: &str,
    assets: &[AssetPath],
) -> Option<Vec<String>> {
    let all_files = listing::package_files(root, None, None).ok()?;
    let mut ordinary: Vec<PathBuf> =
        all_files.into_iter().filter(|file| ordinary_package_file(file)).collect();
    ordinary.sort();
    let prefix = url_prefix.trim_end_matches('/');
    let subdir = url_path(dest_subdir)?;
    let urls = assets
        .iter()
        .flat_map(|asset| {
            ordinary
                .iter()
                .filter(|rel| sofi_core::paths::inside(rel, asset.as_path()))
                .filter(|rel| is_css_file(rel))
                .filter_map(|rel| url_path(rel).map(|path| format!("{prefix}/{subdir}/{path}")))
                .collect::<Vec<_>>()
        })
        .collect();
    Some(urls)
}

fn invalid_css_path_error(path: &Path) -> Vec<String> {
    lines(VendorError::File(FileError::Read {
        path: path.to_path_buf(),
        cause: Cause::from(std::io::ErrorKind::InvalidData),
    }))
}

fn css_urls_for(ordered_assets: &[OrderedAsset]) -> Result<Vec<String>, Vec<String>> {
    ordered_assets
        .iter()
        .filter(|asset| is_css_file(&asset.pair.to))
        .map(|asset| asset.url.clone().ok_or_else(|| invalid_css_path_error(&asset.pair.from)))
        .collect()
}

fn concat_css(chunks: &[Vec<u8>]) -> Vec<u8> {
    let sep = *b"\n";
    let parts: Vec<&[u8]> = chunks
        .iter()
        .enumerate()
        .flat_map(|(idx, chunk)| {
            let needs_newline = idx > 0
                && chunks
                    .get(idx.saturating_sub(1))
                    .is_some_and(|prev| !prev.is_empty() && !prev.ends_with(b"\n"));
            needs_newline.then_some(&sep[..]).into_iter().chain([chunk.as_slice()])
        })
        .collect();
    parts.concat()
}

fn read_css_bytes(path: &Path) -> Result<Vec<u8>, Vec<String>> {
    sofi_fs::read_text_bytes(path).map_err(|err| {
        lines(VendorError::File(FileError::Read {
            path: path.to_path_buf(),
            cause: Cause::from(&err),
        }))
    })
}

fn bundle_css(
    dir: &Path,
    url_prefix: &str,
    css_assets: &[&OrderedAsset],
) -> Result<Option<CssBundle>, Vec<String>> {
    if css_assets.is_empty() {
        return Ok(None);
    }
    let chunks = css_assets
        .iter()
        .map(|asset| read_css_bytes(&asset.pair.from))
        .collect::<Result<Vec<_>, _>>()?;
    let bytes = concat_css(&chunks);
    let mut hash = format!("{:x}", sha2::Sha256::digest(&bytes));
    hash.truncate(12);
    let file_name = format!("bundle.{hash}.css");
    let dest = dir.join(&file_name);
    let url = format!("{}/{file_name}", url_prefix.trim_end_matches('/'));
    Ok(Some(CssBundle { dest, url, bytes }))
}

fn collect_ordered_assets(
    request: &VendorRequest,
    targets: &[PackageTarget],
) -> Result<Vec<OrderedAsset>, Vec<String>> {
    let targets_by_name: BTreeMap<&PackageName, &PackageTarget> = targets
        .iter()
        .filter_map(|target| target.name.as_ref().map(|name| (name, target)))
        .collect();
    let ordered_names =
        unique_in_order(request.asset_order.iter().chain(request.assets.keys()), |name| {
            (*name).clone()
        });
    let url_prefix = request.url_prefix.trim_end_matches('/');
    let batches = ordered_names
        .into_iter()
        .filter_map(|name| {
            let assets = request.assets.get(name).filter(|list| !list.is_empty())?;
            let target = targets_by_name.get(name)?;
            Some(target_ordered_assets(request, url_prefix, (name, target, assets)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(unique_in_order(batches.into_iter().flatten(), |asset| asset.pair.to.clone()))
}

fn target_ordered_assets(
    request: &VendorRequest,
    url_prefix: &str,
    (name, target, assets): (&PackageName, &PackageTarget, &[AssetPath]),
) -> Result<Vec<OrderedAsset>, Vec<String>> {
    let all_files =
        listing::package_files(&target.root, Some(&request.dir), None).map_err(lines)?;
    let mut ordinary: Vec<PathBuf> =
        all_files.into_iter().filter(|file| ordinary_package_file(file)).collect();
    ordinary.sort();
    let batches = assets
        .iter()
        .map(|asset| {
            matched_asset_pairs(
                (name, target, asset.as_path(), &request.dir, url_prefix),
                &ordinary,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(batches.into_iter().flatten().collect())
}

fn matched_asset_pairs(
    (name, target, asset_path, out_dir, url_prefix): (
        &PackageName,
        &PackageTarget,
        &Path,
        &Path,
        &str,
    ),
    ordinary: &[PathBuf],
) -> Result<Vec<OrderedAsset>, Vec<String>> {
    let subdir = url_path(&target.dest_subdir);
    let matched: Vec<OrderedAsset> = ordinary
        .iter()
        .filter(|rel| sofi_core::paths::inside(rel, asset_path))
        .map(|rel| OrderedAsset {
            pair: CopyPair {
                from: target.root.join(rel),
                to: out_dir.join(&target.dest_subdir).join(rel),
            },
            url: subdir
                .as_ref()
                .zip(url_path(rel))
                .map(|(dir, file)| format!("{url_prefix}/{dir}/{file}")),
        })
        .collect();
    if matched.is_empty() {
        return Err(lines(VendorError::NoAsset {
            name: name.clone(),
            path: asset_path.to_owned(),
        }));
    }
    Ok(matched)
}

fn copy_write(pair: &CopyPair) -> VendorWrite {
    VendorWrite { destination: pair.to.clone(), source: VendorWriteSource::Copy(pair.from.clone()) }
}

fn changed_copy_pairs(pairs: &[CopyPair]) -> Result<Vec<&CopyPair>, Vec<String>> {
    pairs
        .iter()
        .filter_map(|pair| match filesystem::check_copy_with_mode(pair, |_| VENDORED_FILE_MODE) {
            Ok(CopyStatus::Unchanged) => None,
            Ok(CopyStatus::Copy { .. }) => Some(Ok(pair)),
            Err(err) => Some(Err(lines(err))),
        })
        .collect()
}

/// The files an earlier unbundled run left under each package's folder.
fn unbundled_files<'a>(
    request: &'a VendorRequest,
    targets: &'a [PackageTarget],
) -> impl Iterator<Item = PathBuf> + 'a {
    targets.iter().flat_map(|target| files_below(&request.dir.join(&target.dest_subdir)))
}

fn files_below(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .flat_map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => files_below(&entry.path()),
            Ok(kind) if kind.is_file() => vec![entry.path()],
            Ok(_) | Err(_) => Vec::new(),
        })
        .collect()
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
    name.strip_prefix("bundle.")
        .and_then(|rest| rest.strip_suffix(".js").or_else(|| rest.strip_suffix(".css")))
        .is_some_and(|stem| stem.len() == 12 && stem.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use clap::Parser as _;
    use sofi::build::bundle::{BundleError, PackageRegistry};
    use sofi_core::{
        Cli, Request, Responses, Round,
        exchange::{InCache, VendorWrite, VendorWriteSource},
        execute,
    };
    use sofi_test_common::fixture::{canonicalize, write};

    use crate::{
        shell::filesystem::read_file,
        vendor_exec::{PlanningError, library_target, lines, plan},
    };

    #[rstest::rstest]
    #[case::path(&["vendor"], None, ", output = 'ui.rs', only = ['x-button']", false)]
    #[case::cached(&["vendor"], Some("^1"), ", output = 'ui.rs', only = ['x-button']", false)]
    #[case::vendor_only(&["vendor"], None, "", true)]
    #[case::sync_without_outputs(&["sync", "--offline"], None, "", true)]
    fn vendor_uses_the_planned_selection_after_a_config_edit(
        #[case] command: &[&str],
        #[case] version: Option<&str>,
        #[case] selection: &str,
        #[case] includes_card: bool,
    ) {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("sofi.toml");
        let kit = canonicalize("../../tests/fixtures/sync-kit").unwrap();
        let digest = "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
        let (dependency, pins) = match version {
            Some(range) => (
                ["version = '", range, "'"].concat(),
                ["[pins]\n'@acme/kit' = { version = '1.0.0', integrity = '", digest, "' }"]
                    .concat(),
            ),
            None => (["path = '", kit.to_str().unwrap(), "'"].concat(), String::new()),
        };
        let project = |options: &str| {
            [
                "[vendor]\ndir = 'vendor'\n[dependencies]\n'@acme/kit' = { ",
                &dependency,
                options,
                " }\n",
                &pins,
            ]
            .concat()
        };
        write(&config, project(selection)).unwrap();
        let args =
            [&["sofi"], command, &["--bundle", "--config", config.to_str().unwrap()]].concat();
        let cli = Cli::try_parse_from(args).unwrap();
        let answers = Responses {
            read: [config.clone(), root.path().join("Cargo.toml"), kit.join("package.json")]
                .into_iter()
                .map(|path| (path.clone(), read_file(&path)))
                .collect(),
            cached: [(digest.parse().unwrap(), InCache::Dir(kit))].into_iter().collect(),
            ..Responses::default()
        };
        let Round::Requests { requests, .. } = execute(cli, &answers).unwrap() else {
            panic!("expected a vendor request");
        };
        let Some(Request::Vendor(request)) = requests.first() else {
            panic!("expected a vendor request, got {requests:?}");
        };

        write(config, project(", output = 'ui.rs', only = ['x-card']")).unwrap();
        let outcome = plan(request, None).unwrap();
        let [VendorWrite { source: VendorWriteSource::Bytes(code), .. }] =
            outcome.writes.as_slice()
        else {
            panic!("expected a bundle");
        };
        let bundle = std::str::from_utf8(code).unwrap();
        assert!(bundle.contains("x-button-v1"), "{bundle}");
        assert_eq!(bundle.contains("x-card"), includes_card, "{bundle}");
    }

    #[test]
    fn registry_error_does_not_repeat_raw_credentials_from_an_invalid_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"https://user:do-not-print@example.com/kit?token=do-not-print"}"#,
        )
        .unwrap();
        let error = PackageRegistry::new(&[], &[dir.path().to_owned()]).unwrap_err();
        assert!(matches!(error, BundleError::InvalidPackageName { .. }));
        let planning = PlanningError::Registry(error);
        let bundle = planning.source().unwrap();
        assert!(
            [bundle, bundle.source().unwrap(), &planning]
                .into_iter()
                .all(|cause| !format!("{cause} {cause:?}").contains("do-not-print"))
        );
        let output = lines(planning).join("\n");
        assert!(output.contains("SOFI0810"));
        assert!(!output.contains("do-not-print"));
    }

    #[test]
    fn library_target_rejects_traversal_version() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"evil","version":"../../escaped"}"#,
        )
        .unwrap();
        let err = library_target(dir.path()).unwrap_err();
        assert!(err.to_string().contains("is not a version"), "{err}");
        assert!(lines(err).join("\n").contains("SOFI0801"));
    }
}
