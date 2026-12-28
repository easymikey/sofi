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
    config::{AssetPath, BundleBudget},
    exchange::{
        CodegenRequest, CustomDataOutputs, VENDORED_FILE_MODE, VendorOutcome, VendorRequest,
        VendorWrite, VendorWriteSource,
    },
    file::{Cause, CopyPair, CopyStatus, Error as FileError},
    package_json::{PackageJson, ordinary_package_file, shipped_browser_plan},
    report::Format,
};

use crate::{
    generate::{configured, report, resolved_output},
    render::{GenerationError, render},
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
    #[error("vendor cleanup at {} overlaps local library {}", output.display(), library.display())]
    #[diagnostic(code(SOFI0812), help("choose a separate vendor directory"))]
    SourceOverlap { output: PathBuf, library: PathBuf },
    #[error("{0}")]
    #[diagnostic(code(SOFI0822))]
    Bundle(#[source] BundleError),
}

fn lines(error: &impl miette::Diagnostic) -> Vec<String> {
    render(error, Format::Text)
}

fn core_lines(error: &impl sofi_core::diagnostics::Diagnostic) -> Vec<String> {
    lines(&crate::render::CoreNode::new(error))
}

fn generator_lines(errors: sofi::Errors) -> Vec<String> {
    errors.into_iter().flat_map(|error| lines(&GenerationError(&error))).collect()
}

/// Plans vendoring or bundling for `request`, reading manifests/ESM graphs from disk and `cache`.
pub(crate) fn plan(
    request: &VendorRequest,
    cache: Option<&Cache>,
) -> Result<VendorOutcome, Vec<String>> {
    listing::real_directory(&request.dir).map_err(|error| core_lines(&error))?;
    let registry = PackageRegistry::new(&request.packages, &request.libraries)
        .map_err(|err| lines(&PlanningError::Registry(err)))?;
    let entry_specifiers = collect_entry_specifiers(request, cache)?;
    let targets = collect_package_targets(request)?;
    let stale = stale_bundles(request)?;

    if request.bundle {
        return plan_bundled(request, &registry, &entry_specifiers, (&targets, stale));
    }
    plan_unbundled(request, &registry, &entry_specifiers, (&targets, stale))
}

fn canonicalize_or_keep(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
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
            std::path::absolute(&request.dir)
                .map_err(|err| lines(&PlanningError::Destination(err)))?,
        ),
        scan: request.scan.clone(),
        data_attributes: None,
        bundle_url: None,
        stylesheets: sofi_core::exchange::Stylesheets::Resolved(Vec::new()),
    };
    let prepared = configured::jobs(&codegen_request, cache)
        .map_err(|problems| report::error_lines(problems, Format::Text))?;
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
struct PackageTarget {
    name: PackageName,
    root: PathBuf,
    dest_subdir: PathBuf,
}

#[derive(Debug, Clone)]
struct OrderedAsset {
    pair: CopyPair,
    url: Option<String>,
}

#[derive(Debug)]
struct JsBundle {
    dest: PathBuf,
    code: String,
}

#[derive(Debug)]
struct CssBundle {
    dest: PathBuf,
    url: String,
    bytes: Vec<u8>,
}

fn collect_package_targets(request: &VendorRequest) -> Result<Vec<PackageTarget>, Vec<String>> {
    let cached = request.packages.iter().map(|(id, root)| PackageTarget {
        name: id.name.clone(),
        root: root.clone(),
        dest_subdir: PathBuf::from(id.to_string()),
    });
    // Unidentified libraries are optional during discovery, but cannot silently
    // account for a missing package with explicitly requested assets.
    let evaluated: Vec<_> = request.libraries.iter().map(|root| library_target(root)).collect();
    let unidentified = evaluated.iter().find_map(|result| match result {
        Err(VendorError::File(error)) => Some(error.clone()),
        Ok(_) | Err(_) => None,
    });
    let lib_targets = evaluated
        .into_iter()
        .filter(|result| !matches!(result, Err(VendorError::File(_))))
        .collect::<Result<Vec<_>, VendorError>>()
        .map_err(|error| core_lines(&error))?;
    let targets: Vec<_> = cached.chain(lib_targets).collect();
    if let Some(error) = unidentified
        && request.assets.iter().any(|(name, paths)| {
            !paths.is_empty() && !targets.iter().any(|target| &target.name == name)
        })
    {
        return Err(core_lines(&error));
    }
    Ok(targets)
}

pub(crate) fn stylesheet_destination(root: &Path) -> Result<PathBuf, FileError> {
    match library_target(root) {
        Ok(target) => Ok(target.dest_subdir),
        Err(VendorError::File(source)) => Err(source),
        Err(_) => Err(invalid_asset(&root.join("package.json"))),
    }
}

fn library_target(root: &Path) -> Result<PackageTarget, VendorError> {
    let path = root.join("package.json");
    let text = filesystem::read_text(&path)
        .map_err(|error| FileError::Read { path: path.clone(), cause: Cause::from(&error) })?;
    let invalid = || invalid_asset(&path);
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|_| invalid())?;
    if json.get("version").is_some_and(|version| !version.is_string()) {
        return Err(invalid().into());
    }
    let raw_name = json.get("name").and_then(serde_json::Value::as_str).ok_or_else(invalid)?;
    let name: PackageName = raw_name
        .parse()
        .map_err(|err| VendorError::Library { path: root.to_owned(), source: err })?;
    let version = json
        .get("version")
        .and_then(serde_json::Value::as_str)
        .map(|ver| {
            ver.parse::<sofi_core::range::Version>().map_err(|_| VendorError::NotAVersion {
                text: ver.to_owned(),
                path: root.join("package.json"),
            })
        })
        .transpose()?;
    let subdir = match version {
        Some(version) => PathBuf::from(format!("{name}@{version}")),
        None => PathBuf::from(name.as_str()),
    };
    Ok(PackageTarget { name, root: root.to_path_buf(), dest_subdir: subdir })
}

fn plan_bundled(
    request: &VendorRequest,
    registry: &PackageRegistry,
    entry_specifiers: &[String],
    (targets, stale): (&[PackageTarget], Vec<PathBuf>),
) -> Result<VendorOutcome, Vec<String>> {
    let cleanup = cleanup_directories(request, targets)?;
    let bundled = bundle::bundle_esm(registry, entry_specifiers)
        .map_err(|err| lines(&PlanningError::Bundle(err)))?;
    let file_name = format!("bundle.{}.js", bundled.hash);
    let js_dest = request.dir.join(&file_name);
    let url_prefix = request.url_prefix.trim_end_matches('/');
    let bundle_url = format!("{url_prefix}/{file_name}");
    let ordered_assets = collect_ordered_assets(request, targets)?;
    let css_assets: Vec<&OrderedAsset> =
        ordered_assets.iter().filter(|asset| is_css_file(&asset.pair.to)).collect();
    let (css_bundle, sizes) = finish_bundles(request, &css_assets, bundled.code.len())?;
    let stylesheet_urls: Vec<String> = css_bundle.iter().map(|css| css.url.clone()).collect();
    let asset_pairs = CopyPair::vendor_copies(ordered_assets.into_iter().map(|asset| asset.pair))
        .map_err(|error| core_lines(&error))?;
    let kept: BTreeSet<&Path> = asset_pairs.iter().map(|pair| pair.to.as_path()).collect();
    let is_current_css = |path: &Path| css_bundle.as_ref().is_some_and(|css| path == css.dest);
    let files = cleanup.iter().map(|dir| files_below(dir)).collect::<Result<Vec<_>, _>>()?;
    let removals: Vec<PathBuf> = stale
        .into_iter()
        .chain(files.into_iter().flatten())
        .filter(|path| *path != js_dest && !is_current_css(path) && !kept.contains(path.as_path()))
        .collect();

    let code_len = bundled.code.len();
    let js_line =
        (!request.check).then(|| format!("bundled {} ({code_len} bytes)", js_dest.display()));
    let changed_js =
        match filesystem::guarded_output_matches(&request.dir, &js_dest, bundled.code.as_bytes())
            .map_err(|error| core_lines(&error))?
        {
            filesystem::OutputMatch::Matches => None,
            filesystem::OutputMatch::Differs => {
                Some(JsBundle { dest: js_dest, code: bundled.code })
            }
        };
    let css_line = css_bundle
        .as_ref()
        .filter(|_| !request.check)
        .map(|css| format!("bundled {} ({} bytes)", css.dest.display(), css.bytes.len()));
    let changed_css = changed_stylesheet(&request.dir, css_bundle)?;
    if request.check {
        let outcome = bundled_check_outcome(
            (bundle_url, stylesheet_urls),
            changed_js,
            changed_css,
            (removals, &asset_pairs),
        )?;
        return Ok(VendorOutcome { lines: sizes.into_iter().collect(), ..outcome });
    }

    let writes = bundled_writes(changed_js, changed_css, &asset_pairs)?;
    let lines = js_line.into_iter().chain(css_line).chain(sizes).collect();
    Ok(VendorOutcome {
        writes,
        removals,
        drift: Vec::new(),
        bundle_url: Some(bundle_url),
        stylesheet_urls,
        lines,
    })
}

// The same comparison determines drift and the bytes to publish.
fn changed_stylesheet(
    dir: &Path,
    bundle: Option<CssBundle>,
) -> Result<Option<CssBundle>, Vec<String>> {
    let Some(css) = bundle else { return Ok(None) };
    match filesystem::guarded_output_matches(dir, &css.dest, &css.bytes)
        .map_err(|error| core_lines(&error))?
    {
        filesystem::OutputMatch::Matches => Ok(None),
        filesystem::OutputMatch::Differs => Ok(Some(css)),
    }
}

fn bundled_check_outcome(
    (bundle_url, stylesheet_urls): (String, Vec<String>),
    changed_js: Option<JsBundle>,
    changed_css: Option<CssBundle>,
    (removals, asset_pairs): (Vec<PathBuf>, &[CopyPair]),
) -> Result<VendorOutcome, Vec<String>> {
    let asset_drift = changed_copy_pairs(asset_pairs)?.into_iter().map(|pair| pair.to.clone());
    let missing_js = changed_js.map(|js| js.dest);
    let missing_css = changed_css.map(|css| css.dest);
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
    changed_js: Option<JsBundle>,
    changed_css: Option<CssBundle>,
    asset_pairs: &[CopyPair],
) -> Result<Vec<VendorWrite>, Vec<String>> {
    let js_write = changed_js.map(|js| VendorWrite {
        destination: js.dest,
        source: VendorWriteSource::Bytes(js.code.into_bytes()),
    });
    let css_write = changed_css.map(|css| VendorWrite {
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
                .map_err(|err| lines(&PlanningError::Trace(err)))?,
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
        .map_err(|error| core_lines(&error))?;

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
    if let Some(bundle_path) = request.bundle_file(&target.name) {
        return verify_bundle_file(request, target, bundle_path);
    }
    let all_files = listing::package_files(&target.root, Some(&request.dir), None)
        .map_err(|error| core_lines(&error))?;
    let Ok(text) = filesystem::read_text(target.root.join("package.json")) else {
        return Ok(Vec::new());
    };
    let browser: PackageJson = text.parse().unwrap_or_default();
    let asset_paths: Vec<PathBuf> = request
        .assets
        .get(&target.name)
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
    bundle_path: &Path,
) -> Result<Vec<PathBuf>, Vec<String>> {
    let selected = vec![bundle_path.to_path_buf()];
    let listed = listing::package_files(&target.root, Some(&request.dir), Some(&selected))
        .map_err(|error| core_lines(&error))?;
    if !listed.iter().any(|file| file == bundle_path) {
        return Err(core_lines(&VendorError::MissingBundle {
            name: target.name.clone(),
            path: bundle_path.to_owned(),
        }));
    }
    Ok(selected)
}

// Paths name literal files, not URL references. Encode each UTF-8 segment
// once, never the configured URL prefix or the copy destination.
fn url_path(path: &Path) -> Option<String> {
    path.components().map(url_segment).collect::<Option<Vec<_>>>().map(|parts| parts.join("/"))
}

fn url_segment(component: std::path::Component<'_>) -> Option<String> {
    let std::path::Component::Normal(part) = component else { return None };
    let text = part.to_str()?;
    text.bytes().try_fold(String::with_capacity(text.len()), encode_url_byte)
}

fn encode_url_byte(mut text: String, byte: u8) -> Option<String> {
    use core::fmt::Write as _;
    if byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&byte) {
        text.write_char(char::from(byte))
    } else {
        write!(text, "%{byte:02X}")
    }
    .ok()?;
    Some(text)
}

pub(crate) fn is_css_file(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("css"))
}

pub(crate) fn unique_in_order<T, K>(items: impl Iterator<Item = T>, key: impl Fn(&T) -> K) -> Vec<T>
where
    K: Ord,
{
    let mut seen = BTreeSet::new();
    items.filter(|item| seen.replace(key(item)).is_none()).collect()
}

fn ordinary_files(root: &Path, vendor: Option<&Path>) -> Result<Vec<PathBuf>, FileError> {
    let mut files = listing::package_files(root, vendor, None)?;
    files.retain(|file| ordinary_package_file(file));
    files.sort();
    Ok(files)
}

pub(crate) fn package_css_urls(
    root: Option<&Path>,
    dest_subdir: &Path,
    url_prefix: &str,
    assets: &[AssetPath],
) -> Result<Vec<String>, FileError> {
    let prefix = url_prefix.trim_end_matches('/');
    let subdir = url_path(dest_subdir).ok_or_else(|| invalid_asset(dest_subdir))?;
    let css_url = |rel: &Path| {
        let path = url_path(rel).ok_or_else(|| invalid_asset(rel))?;
        Ok(format!("{prefix}/{subdir}/{path}"))
    };
    let Some(root) = root else {
        return assets
            .iter()
            .map(AssetPath::as_path)
            .filter(|path| is_css_file(path))
            .map(css_url)
            .collect();
    };
    let files = ordinary_files(root, None)?;
    let batches = assets
        .iter()
        .map(|asset| {
            asset_matches(&files, asset.as_path())
                .ok_or_else(|| FileError::Missing { path: root.join(asset.as_path()) })
        })
        .collect::<Result<Vec<_>, _>>()?;
    batches.into_iter().flatten().filter(|path| is_css_file(path)).map(css_url).collect()
}

fn asset_matches<'a>(
    files: &'a [PathBuf],
    path: &'a Path,
) -> Option<impl Iterator<Item = &'a Path>> {
    let mut matches = files
        .iter()
        .map(PathBuf::as_path)
        .filter(move |rel| sofi_core::paths::inside(rel, path))
        .peekable();
    matches.peek()?;
    Some(matches)
}

fn invalid_asset(path: &Path) -> FileError {
    FileError::Read { path: path.to_owned(), cause: Cause::from(std::io::ErrorKind::InvalidData) }
}

fn css_urls_for(ordered_assets: &[OrderedAsset]) -> Result<Vec<String>, Vec<String>> {
    ordered_assets
        .iter()
        .filter(|asset| is_css_file(&asset.pair.to))
        .map(|asset| asset.url.clone().ok_or_else(|| core_lines(&invalid_asset(&asset.pair.from))))
        .collect()
}

fn concat_css(mut chunks: Vec<Vec<u8>>) -> Vec<u8> {
    if chunks.len() <= 1 {
        return chunks.pop().unwrap_or_default();
    }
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
    sofi::cli_files::read_text_bytes(path).map_err(|err| {
        core_lines(&VendorError::File(FileError::Read {
            path: path.to_path_buf(),
            cause: Cause::from(&err),
        }))
    })
}

fn size(bytes: usize) -> String {
    if bytes < 1_000 {
        format!("{bytes} bytes")
    } else {
        format!("{bytes} bytes ({}.{:03} KB)", bytes / 1_000, bytes % 1_000)
    }
}

fn bundle_sizes(js: usize, original: Option<usize>, css: usize, total: usize) -> String {
    let stylesheet = match original {
        Some(before) => format!("CSS {} input, {} output", size(before), size(css)),
        None => format!("CSS {}", size(css)),
    };
    format!("bundle sizes: JS {}, {stylesheet}, total {}", size(js), size(total))
}

fn finish_bundles(
    request: &VendorRequest,
    css_assets: &[&OrderedAsset],
    js: usize,
) -> Result<(Option<CssBundle>, Option<String>), Vec<String>> {
    let chunks = css_assets
        .iter()
        .map(|asset| read_css_bytes(&asset.pair.from))
        .collect::<Result<Vec<_>, _>>()?;
    let bytes = concat_css(chunks);
    let original = bytes.len();
    let minify = request.minify_css() && !css_assets.is_empty();
    let bytes =
        if minify { crate::css::minify(&bytes).map_err(|error| lines(&error))? } else { bytes };
    let css = bytes.len();
    let budget = request.budget();
    let total = budget.check(js, css).map_err(|error| core_lines(&error))?;
    let sizes = (minify || budget != BundleBudget::default())
        .then(|| bundle_sizes(js, minify.then_some(original), css, total));
    if css_assets.is_empty() {
        return Ok((None, sizes));
    }
    let full_hash = format!("{:x}", sha2::Sha256::digest(&bytes));
    let file_name = format!("bundle.{full_hash:.12}.css");
    let dest = request.dir.join(&file_name);
    let url = format!("{}/{file_name}", request.url_prefix.trim_end_matches('/'));
    Ok((Some(CssBundle { dest, url, bytes }), sizes))
}

fn collect_ordered_assets(
    request: &VendorRequest,
    targets: &[PackageTarget],
) -> Result<Vec<OrderedAsset>, Vec<String>> {
    let targets_by_name: BTreeMap<&PackageName, &PackageTarget> =
        targets.iter().map(|target| (&target.name, target)).collect();
    let ordered_names =
        unique_in_order(request.asset_order.iter().chain(request.assets.keys()), |name| {
            (*name).clone()
        });
    let url_prefix = request.url_prefix.trim_end_matches('/');
    let batches = ordered_names
        .into_iter()
        .filter_map(|name| {
            request.assets.get(name).filter(|list| !list.is_empty()).map(|assets| (name, assets))
        })
        .map(|(name, assets)| {
            let target = targets_by_name
                .get(name)
                .ok_or_else(|| core_lines(&VendorError::BundlePackage(name.clone())))?;
            target_ordered_assets(request, url_prefix, (name, target, assets))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(unique_in_order(batches.into_iter().flatten(), |asset| asset.pair.to.clone()))
}

fn target_ordered_assets(
    request: &VendorRequest,
    url_prefix: &str,
    (name, target, assets): (&PackageName, &PackageTarget, &[AssetPath]),
) -> Result<Vec<OrderedAsset>, Vec<String>> {
    let ordinary =
        ordinary_files(&target.root, Some(&request.dir)).map_err(|error| core_lines(&error))?;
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
    let matched = asset_matches(ordinary, asset_path).ok_or_else(|| {
        core_lines(&VendorError::NoAsset { name: name.clone(), path: asset_path.to_owned() })
    })?;
    Ok(matched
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
        .collect())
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
            Err(err) => Some(Err(core_lines(&err))),
        })
        .collect()
}

// A package directory can contain a different library's sources. Check all
// local roots before walking any output, keeping the original paths for I/O.
fn cleanup_directories(
    request: &VendorRequest,
    targets: &[PackageTarget],
) -> Result<Vec<PathBuf>, Vec<String>> {
    let vendor = resolved_output(&request.dir).map_err(|error| lines(&error))?;
    let libraries = request
        .libraries
        .iter()
        .map(|path| resolved_output(path))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| lines(&error))?;
    let nearby: Vec<_> =
        libraries.into_iter().filter(|root| sofi_core::paths::overlap(&vendor, root)).collect();
    targets
        .iter()
        .map(|target| {
            let output = request.dir.join(&target.dest_subdir);
            filesystem::reject_output_symlinks(&request.dir, &output)
                .map_err(|error| core_lines(&error))?;
            let resolved = vendor.join(&target.dest_subdir);
            let overlap = nearby.iter().find(|root| sofi_core::paths::overlap(&resolved, root));
            match overlap.cloned() {
                Some(library) => Err(lines(&PlanningError::SourceOverlap { output, library })),
                None => Ok(output),
            }
        })
        .collect()
}

fn read_error(path: &Path, error: &std::io::Error) -> Vec<String> {
    core_lines(&FileError::Read { path: path.to_owned(), cause: Cause::from(error) })
}

fn entries(
    dir: &Path,
) -> Result<impl Iterator<Item = std::io::Result<std::fs::DirEntry>>, Vec<String>> {
    match std::fs::read_dir(dir) {
        Ok(iter) => Ok(Some(iter).into_iter().flatten()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(None.into_iter().flatten())
        }
        Err(error) => Err(read_error(dir, &error)),
    }
}

fn files_below(dir: &Path) -> Result<Vec<PathBuf>, Vec<String>> {
    let groups = entries(dir)?
        .map(|entry| {
            let entry = entry.map_err(|error| read_error(dir, &error))?;
            package_files(&entry)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(groups.into_iter().flatten().collect())
}

fn package_files(entry: &std::fs::DirEntry) -> Result<Vec<PathBuf>, Vec<String>> {
    let path = entry.path();
    let kind = entry.file_type().map_err(|error| read_error(&path, &error))?;
    if kind.is_dir() {
        return files_below(&path);
    }
    regular_file(path, kind).map(|path| vec![path])
}

fn regular_file(path: PathBuf, kind: std::fs::FileType) -> Result<PathBuf, Vec<String>> {
    if kind.is_symlink() {
        return Err(core_lines(&FileError::Symlink { link: path }));
    }
    if !kind.is_file() {
        return Err(core_lines(&VendorError::Stale { path }));
    }
    Ok(path)
}

fn stale_bundles(request: &VendorRequest) -> Result<Vec<PathBuf>, Vec<String>> {
    let paths = entries(&request.dir)?
        .filter(|entry| match entry {
            Ok(entry) => entry.file_name().to_str().is_some_and(is_bundle_filename),
            Err(_) => true,
        })
        .map(|entry| {
            let entry = entry.map_err(|error| read_error(&request.dir, &error))?;
            let kind = entry.file_type().map_err(|error| read_error(&entry.path(), &error))?;
            regular_file(entry.path(), kind)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if !paths.is_empty() {
        reject_library_root(request)?;
    }
    Ok(paths)
}

fn reject_library_root(request: &VendorRequest) -> Result<(), Vec<String>> {
    let output = resolved_output(&request.dir).map_err(|error| lines(&error))?;
    let libraries = request
        .libraries
        .iter()
        .map(|path| resolved_output(path))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| lines(&error))?;
    if let Some(library) =
        libraries.into_iter().find(|root| sofi_core::paths::inside(&output, root))
    {
        return Err(lines(&PlanningError::SourceOverlap { output, library }));
    }
    Ok(())
}

fn is_bundle_filename(name: &str) -> bool {
    name.strip_prefix("bundle.")
        .and_then(|rest| rest.strip_suffix(".js").or_else(|| rest.strip_suffix(".css")))
        .is_some_and(|stem| stem.len() == 12 && stem.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use crate::{Cli, Subcommand};
    use clap::Parser as _;
    use sofi::build::bundle::{BundleError, PackageRegistry};
    use sofi_core::{
        Request, Responses, Round,
        exchange::{InCache, VendorWrite, VendorWriteSource},
        execute,
    };
    use sofi_test_common::fixture::{canonicalize, write};

    use crate::{
        shell::filesystem::read_file,
        vendor_exec::{PlanningError, core_lines, library_target, lines, plan},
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
        let verbosity = sofi_core::event::Verbosity::Normal;
        let round = if let Subcommand::Vendor(vendor) = cli.command {
            execute(sofi_core::cli::Vendor::from(vendor), &answers, verbosity)
        } else if let Subcommand::Sync(sync) = cli.command {
            execute(sofi_core::cli::Sync::from(sync), &answers, verbosity)
        } else {
            panic!("expected sync or vendor")
        };
        let Round::Requests { requests, .. } = round else {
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
        let output = lines(&planning).join("\n");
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
        assert!(core_lines(&err).join("\n").contains("SOFI0801"));
    }
}
