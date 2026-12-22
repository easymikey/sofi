//! Plans Rust modules and custom data for the libraries in the config file.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use sofi::{Cache, PackageName, used::UsedMentions};
use sofi_core::{
    codegen::Diagnostic,
    config::{AssetPath, ConfigEntries, Source},
    exchange::{CodegenRequest, CodegenResponse, GenerationJob},
    package_name::PackageId,
    validated::{self, NonEmptyVec},
};

use crate::{
    error::{Error, Nested},
    generate::{
        CheckedEditorPaths, changes, check_editor_paths, editor_files,
        job::{self, Job},
        output_path_errors, read_module_name, report,
    },
    shell::filesystem,
    vendor_exec,
};

/// What the generator makes of the jobs of `request`, reading dependency types from `cache`;
/// the lines of every problem of the shell's own when the jobs cannot be run.
pub(crate) fn plan(
    request: &CodegenRequest,
    cache: Option<&Cache>,
) -> Result<CodegenResponse, Vec<String>> {
    let format = request.format;
    let error_lines = |problems: Vec<Error>| report::render_errors(problems, format).stderr;
    let mentions = scan_request_mentions(request);
    let diagnostics = unused_data_diagnostics(request, mentions.as_deref());
    match jobs_with_mentions(request, cache, mentions.as_ref()) {
        Err(problems) => Err(error_lines(problems)),
        Ok(named_jobs) => match output_path_errors(&request.config, &named_jobs) {
            path_errors if path_errors.is_empty() => {
                let editor_paths = check_editor_paths(
                    named_jobs.iter().map(|(name, job)| (name.as_str(), job)),
                    &request.custom_data,
                )
                .map_err(|problems| error_lines(problems.into_vec()))?;
                Ok(CodegenResponse { diagnostics, ..plan_outputs(&named_jobs, editor_paths) })
            }
            path_errors => Err(error_lines(path_errors)),
        },
    }
}

/// Plans custom data files once all Rust outputs have been planned.
pub(in crate::generate) fn plan_outputs(
    named_jobs: &[(String, Job)],
    editor_paths: Option<CheckedEditorPaths<'_>>,
) -> CodegenResponse {
    let outputs = sofi::Codegen::outputs(
        named_jobs.iter().map(|(_, job)| job.plan()),
        editor_paths.is_some(),
    );
    let (job_results, element_batches): (Vec<_>, Vec<_>) = named_jobs
        .iter()
        .zip(outputs)
        .map(|((_, job), output)| match output {
            Ok((files, data)) => (changes::plan(job, files).map_err(Arc::new), data.0),
            Err(errors) => (Err(Arc::new(errors)), Vec::new()),
        })
        .unzip();
    let files = editor_paths
        .filter(|_| job_results.iter().all(Result::is_ok))
        .map(|checked| editor_files(checked.paths, &element_batches))
        .unwrap_or_default();
    CodegenResponse { jobs: job_results, custom_data_files: Ok(files), diagnostics: Vec::new() }
}

fn scan_request_mentions(request: &CodegenRequest) -> Option<Arc<UsedMentions>> {
    let needs_used = request.used || request.jobs.iter().any(|entry| entry.settings.used);
    let checks_data = !request.scan.is_empty()
        && request.data_attributes.as_ref().is_some_and(|names| !names.is_empty());
    (needs_used || checks_data).then(|| {
        let root = request
            .config
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        Arc::new(UsedMentions::scan_project_paths(
            root,
            request.skip_vendor_dir.as_deref(),
            &request.scan,
        ))
    })
}

fn unused_data_diagnostics(
    request: &CodegenRequest,
    mentions: Option<&UsedMentions>,
) -> Vec<(PathBuf, Diagnostic)> {
    if request.scan.is_empty() {
        return Vec::new();
    }
    let Some(mentions) = mentions else {
        return Vec::new();
    };
    request
        .data_attributes
        .as_ref()
        .into_iter()
        .flat_map(|names| sofi::used::unused_data_attributes(names, mentions))
        .map(|diagnostic| (request.config.clone(), diagnostic))
        .collect()
}

/// Builds one job per configured library and collects dependency errors.
pub(crate) fn jobs(
    request: &CodegenRequest,
    cache: Option<&Cache>,
) -> Result<Vec<(String, Job)>, Vec<Error>> {
    let mentions = (request.used || request.jobs.iter().any(|entry| entry.settings.used))
        .then(|| scan_request_mentions(request))
        .flatten();
    jobs_with_mentions(request, cache, mentions.as_ref())
}

fn jobs_with_mentions(
    request: &CodegenRequest,
    cache: Option<&Cache>,
    mentions: Option<&Arc<UsedMentions>>,
) -> Result<Vec<(String, Job)>, Vec<Error>> {
    let stylesheet_urls = match &request.stylesheet_urls {
        Some(urls) => urls.clone(),
        None => resolve_config_stylesheet_urls(&request.config, cache),
    };
    validated::collect(
        request
            .jobs
            .iter()
            .map(|entry| configure_job(request, entry, cache, (mentions, &stylesheet_urls))),
    )
    .map_err(NonEmptyVec::into_vec)
}

fn resolve_config_stylesheet_urls(config_path: &Path, cache: Option<&Cache>) -> Vec<String> {
    filesystem::read_text(config_path)
        .ok()
        .and_then(|text| sofi_core::config::read_file(config_path, &text).ok())
        .map(|(config_dir, config)| collect_stylesheet_urls(&config_dir, &config, cache))
        .unwrap_or_default()
}

fn collect_stylesheet_urls(
    config_dir: &Path,
    config: &ConfigEntries,
    cache: Option<&Cache>,
) -> Vec<String> {
    let url_prefix = config
        .vendor
        .as_ref()
        .and_then(|vendor| vendor.url_prefix.as_ref())
        .map(sofi::ImportBase::as_str)
        .unwrap_or("/vendor")
        .trim_end_matches('/');
    let urls = config.ordered_assets().flat_map(|(name, assets)| {
        package_stylesheet_urls(config_dir, config, cache, (url_prefix, name, assets))
    });
    vendor_exec::unique_in_order(urls, String::clone)
}

fn resolve_package_location(
    config_dir: &Path,
    config: &ConfigEntries,
    cache: Option<&Cache>,
    name: &PackageName,
) -> Option<(Option<PathBuf>, PathBuf)> {
    let dep = config.dependencies.get(name)?;
    match dep.clone().into_source() {
        Source::Path(rel) => {
            let target = vendor_exec::library_target(&config_dir.join(rel)).ok().flatten()?;
            Some((Some(target.root), target.dest_subdir))
        }
        Source::Registry(_) => {
            let pin = config.pins.get(name)?;
            let id = PackageId::from((name, pin));
            let root = cache.map(|store| store.package(&pin.integrity).path().to_path_buf());
            Some((root, PathBuf::from(id.to_string())))
        }
    }
}

fn package_stylesheet_urls(
    config_dir: &Path,
    config: &ConfigEntries,
    cache: Option<&Cache>,
    (url_prefix, name, assets): (&str, &PackageName, &[AssetPath]),
) -> Vec<String> {
    resolve_package_location(config_dir, config, cache, name)
        .map(|(root, dest_subdir)| {
            resolve_urls_for_location(root.as_deref(), &dest_subdir, url_prefix, assets)
        })
        .unwrap_or_default()
}

fn resolve_urls_for_location(
    root: Option<&Path>,
    dest_subdir: &Path,
    url_prefix: &str,
    assets: &[AssetPath],
) -> Vec<String> {
    root.and_then(|dir| vendor_exec::package_css_urls(dir, dest_subdir, url_prefix, assets))
        .unwrap_or_else(|| fallback_css_urls(url_prefix, dest_subdir, assets))
}

fn fallback_css_urls(url_prefix: &str, dest_subdir: &Path, assets: &[AssetPath]) -> Vec<String> {
    vendor_exec::url_path(dest_subdir)
        .map(|subdir| fallback_css_urls_for_subdir(url_prefix, &subdir, assets))
        .unwrap_or_default()
}

fn fallback_css_urls_for_subdir(
    url_prefix: &str,
    subdir: &str,
    assets: &[AssetPath],
) -> Vec<String> {
    assets
        .iter()
        .filter(|asset| vendor_exec::is_css_file(asset.as_path()))
        .filter_map(|asset| vendor_exec::url_path(asset.as_path()))
        .map(|path| format!("{url_prefix}/{subdir}/{path}"))
        .collect()
}

fn configure_job(
    request: &CodegenRequest,
    entry: &GenerationJob,
    cache: Option<&Cache>,
    (mentions, stylesheet_urls): (Option<&Arc<UsedMentions>>, &[String]),
) -> Result<(String, Job), NonEmptyVec<Error>> {
    let job = manifest_job(entry)
        .map_err(|problems| entry_errors(&request.config, &entry.name, problems))?
        .cache(cache.cloned())
        .used_in(mentions.filter(|_| request.used || entry.settings.used).cloned())
        .bundle_url(request.bundle_url.clone())
        .stylesheet_urls(stylesheet_urls.to_vec());
    Ok((entry.name.clone(), job))
}

/// Builds a job from the manifest named by the library’s `customElements` field.
fn manifest_job(entry: &GenerationJob) -> Result<Job, NonEmptyVec<Error>> {
    let manifest = entry
        .custom_elements
        .parse::<sofi::PackagePath>()
        .ok()
        .map(|target| target.join_under(&entry.dir))
        .ok_or_else(|| {
            NonEmptyVec::from(Error::NoCustomElements { path: entry.dir.join("package.json") })
        })?;
    Job::prepare(
        job::Inputs {
            manifests: vec![manifest],
            settings: entry.settings.clone(),
            pins: Some(entry.pins.clone()),
        },
        read_module_name,
    )
    .map_err(|problems| {
        NonEmptyVec::try_from_iter(problems)
            .unwrap_or_else(|| NonEmptyVec::from(Error::MissingOutput))
    })
}

/// Attach the config path and dependency name to each project diagnostic.
fn entry_errors(config: &Path, name: &str, problems: NonEmptyVec<Error>) -> NonEmptyVec<Error> {
    problems.map(|problem| Error::Entry {
        path: config.to_path_buf(),
        name: name.to_owned(),
        problem: Nested(Box::new(problem)),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sofi::used::{SourceFile, SourceKind, UsedMentions};
    use sofi_core::{
        codegen::{Backend, CodegenSettings, Layout},
        exchange::{CodegenRequest, CustomDataOutputs, GenerationJob},
        report::Format,
    };

    use crate::generate::{
        check_editor_paths,
        configured::{manifest_job, plan, plan_outputs},
    };

    /// A configured library whose package.json points to `custom_elements`.
    fn library(name: &str, lib: &str, custom_elements: &str) -> GenerationJob {
        GenerationJob {
            name: name.into(),
            dir: lib.into(),
            custom_elements: custom_elements.into(),
            settings: CodegenSettings {
                output: "out.rs".into(),
                types: None,
                backend: Backend::Html,
                loader: sofi::Loader::ImportMap,
                layout: Layout::File,
                only: Vec::new(),
                except: Vec::new(),
                rename: Vec::new(),
                strip_prefix: None,
                meta: false,
                serde: false,
                tokens: Vec::new(),
                used: false,
                import_base: None,
            },
            pins: sofi_core::pin::Pins::default(),
        }
    }

    fn request(jobs: Vec<GenerationJob>) -> CodegenRequest {
        let (config, custom_data, format) =
            ("sofi.toml".into(), CustomDataOutputs::default(), Format::Text);
        CodegenRequest {
            config,
            jobs,
            custom_data,
            format,
            used: false,
            skip_vendor_dir: None,
            scan: Vec::new(),
            data_attributes: None,
            bundle_url: None,
            stylesheet_urls: None,
        }
    }

    #[rstest::rstest]
    #[case::single_file(Layout::File, "kit.rs")]
    #[case::split_modules(Layout::Modules, "kit")]
    fn editor_data_uses_emitted_tags_without_script_only_dependencies(
        #[case] layout: Layout,
        #[case] output: &str,
    ) {
        let mut job = library("kit", "../../tests/fixtures/sync-kit", "dist/custom-elements.json");
        job.settings.layout = layout;
        job.settings.output = output.into();
        job.settings.only = vec!["x-button".parse().unwrap()];
        job.settings.rename = vec!["x-*=app-*".parse().unwrap()];
        let mut request = request(vec![job]);
        request.custom_data.html = Some("editor.json".into());
        let response = plan(&request, None).unwrap();
        assert!(response.jobs[0].is_ok(), "{:?}", response.jobs);
        let files = response.custom_data_files.unwrap();
        let data: serde_json::Value = serde_json::from_str(&files[0].1).unwrap();
        assert_eq!(
            data["tags"],
            serde_json::json!([{"name":"app-button", "description":"", "attributes":[]}])
        );
    }

    #[rstest::rstest]
    #[case::html_short_name(Backend::Html, &["ui-listeners"])]
    #[case::dioxus_reserves_listeners(Backend::Dioxus, &[])]
    fn editor_data_follows_backend_specific_used_selection(
        #[case] backend: Backend,
        #[case] expected: &[&str],
    ) {
        let mut entry = library("kit", "../../tests/fixtures", "stripped-helpers.json");
        entry.settings.backend = backend;
        entry.settings.strip_prefix = Some("ui-".into());
        let mentions =
            UsedMentions::scan(&[SourceFile { kind: SourceKind::Rust, text: "Listeners".into() }]);
        let job = manifest_job(&entry).unwrap().used_in(Some(Arc::new(mentions)));
        let paths = CustomDataOutputs { html: Some("tags.json".into()), css: None };
        let outputs =
            check_editor_paths(std::iter::once((entry.name.as_str(), &job)), &paths).unwrap();
        let response = plan_outputs(&[(entry.name, job)], outputs);
        assert!(response.jobs[0].is_ok(), "{:?}", response.jobs);
        let files = response.custom_data_files.unwrap();
        let data: serde_json::Value = serde_json::from_str(&files[0].1).unwrap();
        let tags: Vec<_> = data["tags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tag| tag["name"].as_str().unwrap())
            .collect();
        assert_eq!(tags, expected);
    }

    #[test]
    fn a_failed_job_suppresses_editor_data_for_the_entire_batch() {
        let mut missing = library("missing", "../../tests/fixtures", "missing.json");
        missing.settings.output = "missing.rs".into();
        let mut request =
            request(vec![library("button", "../../tests/fixtures", "button.json"), missing]);
        request.custom_data.css = Some("editor.json".into());
        let response = plan(&request, None).unwrap();
        assert!(matches!(response.jobs.as_slice(), [Ok(_), Err(_)]));
        assert_eq!(response.custom_data_files.unwrap(), []);
    }

    #[test]
    fn a_manifest_field_that_leaves_the_package_is_a_problem_of_the_entry() {
        let response = plan(&request(vec![library("a", "lib/a", "../b/cem.json")]), None);

        assert_eq!(
            response.err(),
            Some(vec![
                "  × cannot use the entry a of sofi.toml".into(),
                "  ╰─▶   × lib/a/package.json has no customElements field inside the package"
                    .into(),
                "        help: Set customElements in package.json to a manifest inside the package."
                    .into(),
                "              Run `sofi explain SOFI0528` for details.".into(),
                String::new(),
            ])
        );
    }

    #[test]
    fn entries_that_write_the_same_file_are_refused_together() {
        let jobs = vec![library("a", "lib/a", "cem.json"), library("b", "lib/b", "cem.json")];
        let response = plan(&request(jobs), None);

        assert_eq!(
            response.err(),
            Some(vec![
                "  × the entries a and b both write out.rs".into(),
                "  help: give each entry its own output".into(),
                "        Run `sofi explain SOFI0517` for details.".into(),
            ])
        );
    }

    #[test]
    fn unused_data_attributes_require_scan_and_do_not_force_used_pruning() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("views")).unwrap();
        std::fs::write(root.join("views/page.html"), "<x-button data-id=\"1\"></x-button>")
            .unwrap();

        let job = library("kit", "../../tests/fixtures/sync-kit", "dist/custom-elements.json");
        let mut req = request(vec![job]);
        req.config = root.join("sofi.toml");
        req.data_attributes =
            Some(["data-id", "data-unused"].into_iter().map(|s| s.parse().unwrap()).collect());

        // No scan paths configured: no diagnostics emitted.
        let without_scan = plan(&req, None).unwrap();
        assert_eq!(without_scan.diagnostics, Vec::new());

        // With scan configured (even with used = false): emits SOFI0622 for data-unused only
        // and still generates all elements rather than pruning.
        req.scan = vec!["views".into()];
        let with_scan = plan(&req, None).unwrap();
        assert_eq!(
            with_scan.diagnostics,
            vec![(
                req.config,
                sofi_core::codegen::Diagnostic::UnusedDataAttribute {
                    name: "data-unused".parse().unwrap(),
                },
            )]
        );
        let changes = with_scan.jobs[0].as_ref().unwrap();
        let (_, code) = changes.write.values().next().unwrap();
        assert!(code.contains("pub struct XCard"), "{code}");
    }
}
