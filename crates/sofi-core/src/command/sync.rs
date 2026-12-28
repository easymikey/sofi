//! `sofi sync`: unified fetch -> `--used` scan -> vendor/bundle -> `sofi gen` command.

use std::path::PathBuf;

use sofi_types::integrity::Integrity;

use crate::{
    command::{
        Command,
        fetch::{self, Fetch, FetchList},
        generate::{
            self, GenerationMode, RunOptions,
            libraries::{JobRequest, PlannedJobs, generation_jobs_at},
        },
        vendor::{self, VendorPlans, VendorRequest},
    },
    exchange::CacheKeys,
    plan::{
        Plan, Project,
        answer::{Cached, Generated, Vendored},
        stage,
    },
    report::{ExitStatus, FileChanges, Format, Report},
};

/// Fetches packages, runs `--used` tree-shaking, vendors or bundles JS assets, and generates Rust bindings.
#[derive(Debug, Clone)]
pub struct Sync {
    /// Path to `sofi.toml`
    pub config: PathBuf,
    /// Write nothing; exit 1 with drift if vendored outputs or generated Rust files differ
    pub check: bool,
    /// Asset selection and bundling for `sofi sync`.
    pub assets: SyncAssets,
    /// Skip fetching packages from the network and use only the local cache
    pub offline: bool,
    /// The package cache to read/fill; for tests
    pub cache: Option<PathBuf>,
}

/// Asset selection and bundling for `sofi sync`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SyncAssets {
    /// Tree-shake generated Rust bindings and vendored JS to components used in project sources
    pub used: bool,
    /// Bundle and minify reachable ESM modules into `<vendor.dir>/bundle.<hash>.js`
    pub bundle: bool,
}

/// Why `sofi sync` cannot proceed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// `--bundle` requires `[vendor]` with `dir` in `sofi.toml`.
    #[error("`--bundle` requires `[vendor]` with `dir` configured in sofi.toml")]
    MissingVendor,
    /// Vendor step failure during sync.
    #[error(transparent)]
    Vendor(#[from] vendor::Error),
}

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::MissingVendor => Details::registered("SOFI0809"),
            Self::Vendor(inner) => inner.details(),
        }
    }
}

impl Command for Sync {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        plan_sync(self, project)
    }
}

fn plan_sync(flags: Sync, project: Project<'_>) -> Plan<'_, Report> {
    let jobs = JobRequest { config: flags.config.clone(), print_features: false };
    if flags.offline {
        return finish_sync_plan(generation_jobs_at(project.ready(jobs)), flags);
    }
    let fetch_args =
        Fetch { manifest: None, config: flags.config.clone(), cache: flags.cache.clone() };
    let fetched = fetch::config_packages(project, fetch_args).read().map(FetchList::from).fetch();
    finish_sync_plan(generation_jobs_at(fetched.map(|_| jobs)), flags)
}

impl CacheKeys for PlannedJobs {
    fn cache_keys(&self) -> Vec<Integrity> {
        let project = &self.project;
        project
            .vendor
            .iter()
            .flat_map(|_| project.config.pins.iter().map(|(_, pin)| pin.integrity.clone()))
            .collect()
    }
}

struct PendingVendor {
    planned: PlannedJobs,
    flags: Sync,
    vendor_request: Option<VendorRequest>,
}

impl VendorPlans for PendingVendor {
    fn vendor_request(&self) -> Option<VendorRequest> {
        self.vendor_request.clone()
    }
}

struct SyncReports {
    vendor_report: Report,
    run: RunOptions,
}

fn finish_sync_plan<S: stage::Settled + stage::BeforeGenerator + stage::Stage<Settled = S>>(
    plan: Plan<'_, PlannedJobs, S>,
    flags: Sync,
) -> Plan<'_, Report> {
    plan.cached()
        .try_map(move |cached| prepare_vendor_step(cached, flags))
        .vendor()
        .and_then(prepare_generate_step)
}

fn prepare_vendor_step(cached: Cached<PlannedJobs>, flags: Sync) -> Result<PendingVendor, Error> {
    let (planned, found) = cached.into_parts();
    let project = &planned.project;
    let Some(vendor) = &project.vendor else {
        return (!flags.assets.bundle)
            .then_some(PendingVendor { planned, flags, vendor_request: None })
            .ok_or(Error::MissingVendor);
    };
    let packages = vendor::collect_cached_packages(&project.config.pins, found)?;
    let vendor_request = VendorRequest {
        config: project.config.path.clone(),
        manifest: None,
        dir: project.config.dir.join(&vendor.dir),
        url_prefix: generate::url_prefix(Some(vendor)),
        used: flags.assets.used || vendor.used,
        bundle: flags.assets.bundle || vendor.bundle,
        check: flags.check,
        jobs: planned.jobs.clone(),
        libraries: project.libraries.values().cloned().collect(),
        packages,
        assets: project.assets.clone(),
        asset_order: project.asset_order.clone(),
        scan: vendor.scan.clone(),
        bundles: project.bundles.clone(),
    };
    Ok(PendingVendor { planned, flags, vendor_request: Some(vendor_request) })
}

fn prepare_generate_step<S: stage::Settled + stage::BeforeGenerator + stage::Stage<Settled = S>>(
    vendored: Vendored<PendingVendor>,
    rest: Plan<'_, (), S>,
) -> Plan<'_, Report> {
    let (PendingVendor { planned, flags, vendor_request }, response) = vendored.into_parts();
    let vendor_dir = vendor_request.as_ref().map(|request| request.dir.as_path());
    // Without a successful bundle plan the generator would report spurious unbundled drift.
    let outcome = match response.transpose() {
        Ok(outcome) => outcome,
        Err(lines) => {
            return rest.map(|()| vendor::outcome_report(vendor_dir, Some(Err(lines)))).report();
        }
    };
    let request = planned.into_request(flags.assets.used, GenerationMode::Sync(outcome.as_ref()));
    let vendor_report = vendor::outcome_report(vendor_dir, outcome.map(Ok));
    let run = RunOptions { check: flags.check, features: false, format: Format::Text };
    rest.map(|()| (request, SyncReports { vendor_report, run }))
        .generate()
        .map(sync_report)
        .report()
}

fn sync_report(generated: Generated<SyncReports>) -> Report {
    let (SyncReports { vendor_report, run }, response) = generated.into_parts();
    let generation_report = run.report_result(response);
    let report = generate::combine_reports([vendor_report, generation_report], Format::Text);
    if report.status == ExitStatus::Error {
        Report { changes: FileChanges::new(), ..report }
    } else {
        report
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rstest::{fixture, rstest};
    use sofi_types::integrity::Integrity;

    use crate::{
        cli::{pending_requests, round_error, run, sofi_toml_only},
        command::sync::{Error, Sync, SyncAssets},
        event::Verbosity,
        exchange::{InCache, Request, Requests, Responses},
        file::File,
        secret::Text,
    };

    const DIGEST: &str = "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";

    #[fixture]
    fn answers() -> Responses {
        let toml = format!(
            r#"[vendor]
dir = "vendor"
[dependencies]
"@acme/ui" = {{ version = "^1", output = "src/ui.rs" }}
[pins]
"@acme/ui" = {{ version = "1.0.0", integrity = "{DIGEST}" }}
"#
        );
        let path = PathBuf::from("sofi.toml");
        Responses {
            read: sofi_toml_only([(
                path.clone(),
                Ok(File::Found { path, bytes: toml.into_bytes(), mode: None }),
            )]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            ..Responses::default()
        }
    }

    #[fixture]
    fn offline() -> Sync {
        Sync {
            config: "sofi.toml".into(),
            check: false,
            assets: SyncAssets::default(),
            offline: true,
            cache: Some("custom-cache".into()),
        }
    }

    #[rstest]
    #[case::vendor("[package.metadata.sofi.vendor]\ndir='vendor'\n")]
    #[case::generate("")]
    fn sync_uses_the_selected_config(offline: Sync, #[case] vendor: &str) {
        let path = PathBuf::from("Cargo.toml");
        let bytes =
            format!("{vendor}[package.metadata.sofi.dependencies]\nui={{path='ui'}}").into_bytes();
        let answers = Responses {
            read: [
                (offline.config.clone(), Ok(File::Missing { path: offline.config.clone() })),
                (path.clone(), Ok(File::Found { path: path.clone(), bytes, mode: None })),
                (PathBuf::from("sofi.lock"), Ok(File::Missing { path: "sofi.lock".into() })),
            ]
            .into(),
            ..Responses::default()
        };
        let (requests, _) = pending_requests(run(offline, &answers, Verbosity::Normal)).unwrap();
        match requests.first() {
            Some(Request::Vendor(request)) if !vendor.is_empty() => {
                assert_eq!(request.config, path);
            }
            Some(Request::Generate(request)) if vendor.is_empty() => {
                assert_eq!(request.config, path);
            }
            other => panic!("unexpected request {other:?}"),
        }
    }

    #[test]
    fn missing_vendor_help_shows_a_multiline_table() {
        assert_eq!(
            crate::diagnostics::Diagnostic::code(&Error::MissingVendor).unwrap(),
            "SOFI0809"
        );
        let help = crate::diagnostics::Diagnostic::help(&Error::MissingVendor).unwrap().to_string();
        assert!(help.contains("[vendor]\ndir = \"public/vendor\""));
    }

    #[rstest]
    fn check_fetches_pinned_packages(answers: Responses, offline: Sync) {
        let check = Sync { check: true, offline: false, ..offline };
        let (requests, _) = pending_requests(run(check, &answers, Verbosity::Normal)).unwrap();
        assert!(
            matches!(requests.first(), Some(Request::Fetch { package, .. }) if package.id.name.as_str() == "@acme/ui")
        );
    }

    #[rstest]
    #[case::offline(false)]
    #[case::offline_check(true)]
    fn sync_offline_skips_fetch_and_checks_cache_directly(
        answers: Responses,
        offline: Sync,
        #[case] check: bool,
    ) {
        let offline = Sync { check, ..offline };
        let round = run(offline.clone(), &answers, Verbosity::Normal);
        let requests = pending_requests(round).map(|(reqs, _)| reqs);
        let digest: Integrity = DIGEST.parse().unwrap();
        assert_eq!(requests, Some(Requests::from([Request::Cached(digest.clone())])));

        let absent =
            Responses { cached: [(digest, InCache::Absent)].into_iter().collect(), ..answers };
        let offline_err = round_error(run(offline, &absent, Verbosity::Normal))
            .expect("uncached package should fail offline");
        assert!(offline_err.to_string().contains("cannot generate"), "{offline_err}");
    }
}
