//! Plans Rust modules and custom data for the libraries in the config file.

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::Arc,
};

use sofi::{Cache, used::UsedMentions};
use sofi_core::{
    codegen::Diagnostic,
    config::AssetPath,
    exchange::{AssetSource, CodegenRequest, CodegenResponse, GenerationJob, Stylesheets},
    file::{Cause, Error as FileError},
    validated::{self, NonEmptyVec},
};

use crate::{
    error::{Error, Nested},
    generate::{
        CheckedEditorPaths, changes, check_editor_paths, editor_files,
        job::{self, Job},
        output_path_errors, read_module_name, report,
    },
    shell::{filesystem, listing},
    vendor_exec,
};

/// What the generator makes of the jobs of `request`, reading dependency types from `cache`;
/// the lines of every problem of the shell's own when the jobs cannot be run.
pub(crate) fn plan(
    request: &CodegenRequest,
    cache: Option<&Cache>,
) -> Result<CodegenResponse, Vec<String>> {
    let error_lines = |problems: Vec<Error>| report::error_lines(problems, request.format);
    let mentions = scan_request_mentions(request);
    let named_jobs = jobs_with_mentions(request, cache, mentions.as_ref()).map_err(error_lines)?;
    let path_errors = output_path_errors(&request.config, &named_jobs);
    if !path_errors.is_empty() {
        return Err(error_lines(path_errors));
    }
    let editor_paths = check_editor_paths(
        named_jobs.iter().map(|(name, job)| (name.as_str(), job)),
        &request.custom_data,
    )
    .map_err(|problems| error_lines(problems.into_vec()))?;
    let diagnostics = unused_data_diagnostics(request, mentions.as_deref());
    Ok(CodegenResponse { diagnostics, ..plan_outputs(&named_jobs, editor_paths) })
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
    if !request.scan.is_empty()
        && let Some(mentions) = mentions
        && let Some(names) = request.data_attributes.as_ref()
    {
        sofi::used::unused_data_attributes(names, mentions)
            .into_iter()
            .map(|diagnostic| (request.config.clone(), diagnostic))
            .collect()
    } else {
        Vec::new()
    }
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
    let stylesheet_urls = resolve_stylesheets(&request.stylesheets, cache)
        .map_err(|error| vec![Error::from(error)])?;
    validated::collect(
        request
            .jobs
            .iter()
            .map(|entry| configure_job(request, entry, cache, (mentions, &stylesheet_urls))),
    )
    .map_err(NonEmptyVec::into_vec)
}

fn resolve_stylesheets<'a>(
    stylesheets: &'a Stylesheets,
    cache: Option<&Cache>,
) -> Result<Cow<'a, [String]>, FileError> {
    let (url_prefix, packages) = match stylesheets {
        Stylesheets::Resolved(urls) => return Ok(Cow::Borrowed(urls)),
        Stylesheets::Configured { url_prefix, packages } => (url_prefix, packages),
    };
    let batches = packages
        .iter()
        .filter(|(_, paths)| !paths.is_empty())
        .map(|(source, paths)| package_stylesheet_urls(source, cache, url_prefix, paths))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Cow::Owned(vendor_exec::unique_in_order(batches.into_iter().flatten(), String::clone)))
}

fn package_stylesheet_urls(
    source: &AssetSource,
    cache: Option<&Cache>,
    url_prefix: &str,
    assets: &[AssetPath],
) -> Result<Vec<String>, FileError> {
    match source {
        AssetSource::Directory(dir) => {
            let dest = vendor_exec::stylesheet_destination(dir)?;
            vendor_exec::package_css_urls(Some(dir), &dest, url_prefix, assets)
        }
        AssetSource::Registry(id, integrity) => {
            let package = cache.map(|store| store.package(integrity));
            let root = package.as_ref().map(sofi::PackageDir::path);
            let available = root.map(cached_root).transpose()?.flatten();
            vendor_exec::package_css_urls(available, Path::new(&id.to_string()), url_prefix, assets)
        }
    }
}

// Only a cold cache permits deriving explicit stylesheet URLs without a listing.
fn cached_root(root: &Path) -> Result<Option<&Path>, FileError> {
    let algorithm = root.parent().ok_or_else(|| FileError::Read {
        path: root.to_owned(),
        cause: Cause::from(std::io::ErrorKind::InvalidInput),
    })?;
    if listing::real_directory(algorithm)? == listing::DirPresence::Missing
        || listing::real_directory(root)? == listing::DirPresence::Missing
    {
        return Ok(None);
    }
    filesystem::regular_metadata(&root.join("package.json"))?;
    Ok(Some(root))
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
        .map(|target| target.join_under(&entry.dir))
        .map_err(|_| {
            NonEmptyVec::from(Error::NoCustomElements { path: entry.dir.join("package.json") })
        })?;
    Job::prepare(
        job::Inputs {
            manifests: NonEmptyVec::from(manifest),
            settings: entry.settings.clone(),
            pins: Some(entry.pins.clone()),
        },
        read_module_name,
    )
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
            stylesheets: sofi_core::exchange::Stylesheets::Resolved(Vec::new()),
        }
    }

    #[rstest::rstest]
    #[case::cargo("Cargo.toml", "package.metadata.sofi.", false)]
    #[case::edited("sofi.toml", "", true)]
    #[case::standalone("sofi.toml", "", false)]
    fn configured_css_uses_the_planned_config(
        #[case] filename: &str,
        #[case] prefix: &str,
        #[case] edit: bool,
    ) {
        use crate::shell::filesystem::read_file;
        use sofi_core::{Responses, Round, cli::Generate, event::Verbosity, execute};

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let kit = root.join("kit");
        let fixture = std::path::Path::new("../../tests/fixtures/sync-kit");
        std::fs::create_dir_all(kit.join("dist")).unwrap();
        for file in ["package.json", "dist/custom-elements.json", "dist/theme.css"] {
            std::fs::copy(fixture.join(file), kit.join(file)).unwrap();
        }
        let selected = root.join(filename);
        let text = format!(
            "[{prefix}vendor]\n\
             dir='public'\n\
             url-prefix='/styles/'\n\
             [{prefix}dependencies]\n\
             tokens={{version='^1', assets=['tokens.css']}}\n\
             '@acme/kit'={{path='kit', output='ui.rs', assets=['dist']}}\n\
             [{prefix}pins]\n\
             tokens={{version='1.0.0', integrity='sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=='}}\n"
        );
        std::fs::write(&selected, text).unwrap();
        let args = Generate { config: root.join("sofi.toml"), ..Generate::default() };
        let responses = Responses {
            read: [args.config.clone(), root.join("Cargo.toml"), kit.join("package.json")]
                .into_iter()
                .map(|path| {
                    let file = read_file(&path);
                    (path, file)
                })
                .collect(),
            ..Responses::default()
        };
        let round = execute(args, &responses, Verbosity::Normal);
        let Round::Requests { requests, .. } = round else { panic!("{round:?}") };
        let request = crate::sole_codegen_request(&requests).expect("generate request");
        if edit {
            std::fs::write(&selected, "[dependencies]\n").unwrap();
        }
        let response = plan(request, None).unwrap();
        let (_, code) = response.jobs[0].as_ref().unwrap().write.values().next().unwrap();
        let tokens = code.find("/styles/tokens@1.0.0/tokens.css").expect("pinned stylesheet");
        let theme = code.find("/styles/@acme/kit@1.0.0/dist/theme.css").expect("local stylesheet");
        assert!(tokens < theme, "stylesheets must follow dependency declaration order");
        assert_eq!(request.config, selected);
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
        let changes = response.jobs[0].as_ref().unwrap();
        assert!(
            changes.write.values().any(|(_, code)| code.contains("app-button")),
            "{:?}",
            changes.write.keys().collect::<Vec<_>>()
        );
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
