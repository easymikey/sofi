//! `sofi sync`: unified fetch -> `--used` scan -> vendor/bundle -> `sofi gen` command.

use std::path::PathBuf;

use sofi_types::integrity::Integrity;

use crate::{
    command::{
        Command,
        fetch::{self, Fetch, FetchList},
        generate::{
            self, GenerationPlan, RunOptions,
            libraries::{JobRequest, PlannedJobs, generation_jobs_at},
            work::{CodegenRequest, CustomDataOutputs, Generations},
        },
        vendor::{self, VendorPlans, VendorRequest},
    },
    diagnostics,
    exchange::CacheKeys,
    plan::{
        Plan, Project,
        answer::{Cached, Generated, Vendored},
        stage,
    },
    report::{ExitStatus, FileChanges, Format, Report},
};

/// Fetches packages, runs `--used` tree-shaking, vendors or bundles JS assets, and generates Rust bindings.
#[derive(Debug, Clone, clap::Args)]
pub struct Sync {
    /// Path to `sofi.toml`
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// Write nothing; exit 1 with drift if vendored outputs or generated Rust files differ
    #[arg(long)]
    pub check: bool,
    /// Asset selection and bundling for `sofi sync`.
    #[command(flatten)]
    pub assets: SyncAssets,
    /// Skip fetching packages from the network and use only the local cache
    #[arg(long)]
    pub offline: bool,
    /// The package cache to read/fill; for tests
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

/// Asset selection and bundling for `sofi sync`.
#[derive(Debug, Clone, Copy, Default, clap::Args)]
pub struct SyncAssets {
    /// Tree-shake generated Rust bindings and vendored JS to components used in project sources
    #[arg(long)]
    pub used: bool,
    /// Bundle and minify reachable ESM modules into `<vendor.dir>/bundle.<hash>.js`
    #[arg(long)]
    pub bundle: bool,
}

/// Why `sofi sync` cannot proceed.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// `--bundle` requires `[vendor]` with `dir` in `sofi.toml`.
    #[error("`--bundle` requires `[vendor]` with `dir` configured in sofi.toml")]
    #[diagnostic(code(SOFI0809), help("{}", diagnostics::native_help(self)))]
    MissingVendor,
    /// Vendor step failure during sync.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Vendor(#[from] vendor::Error),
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
    let fetched =
        fetch::config_packages(project, fetch_args).read().map(FetchList::from_config).fetch();
    finish_sync_plan(generation_jobs_at(fetched.map(|_| jobs)), flags)
}

struct SyncInputs {
    planned: PlannedJobs,
    flags: Sync,
}

impl CacheKeys for SyncInputs {
    fn cache_keys(&self) -> Vec<Integrity> {
        self.planned
            .vendor
            .iter()
            .flat_map(|_| self.planned.pins.iter().map(|(_, pin)| pin.integrity.clone()))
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

struct PendingGeneration {
    vendor_report: Report,
    generation: GenerationPlan,
}

impl Generations for PendingGeneration {
    fn request(&self) -> CodegenRequest {
        self.generation.request()
    }
}

fn finish_sync_plan<S: stage::Settled + stage::BeforeGenerator + stage::Stage<Settled = S>>(
    plan: Plan<'_, PlannedJobs, S>,
    flags: Sync,
) -> Plan<'_, Report> {
    plan.map(move |planned| SyncInputs { planned, flags })
        .cached()
        .try_map(prepare_vendor_step)
        .vendor()
        .map(prepare_generate_step)
        .generate()
        .map(sync_report)
        .report()
}

fn prepare_vendor_step(cached: Cached<SyncInputs>) -> Result<PendingVendor, Error> {
    let (SyncInputs { planned, flags }, found) = cached.into_parts();
    let Some(vendor) = &planned.vendor else {
        return (!flags.assets.bundle)
            .then_some(PendingVendor { planned, flags, vendor_request: None })
            .ok_or(Error::MissingVendor);
    };
    let packages = vendor::collect_cached_packages(&planned.pins, found)?;
    let dir = planned.config_dir.join(&vendor.dir);
    let url_prefix = vendor
        .url_prefix
        .as_ref()
        .map(|base| base.as_str().to_owned())
        .unwrap_or_else(|| "/vendor".to_owned());
    let used = flags.assets.used || vendor.used;
    let bundle = flags.assets.bundle || vendor.bundle;
    let vendor_request = VendorRequest {
        config: flags.config.clone(),
        manifest: None,
        dir,
        url_prefix,
        used,
        bundle,
        check: flags.check,
        jobs: planned.jobs.clone(),
        libraries: planned.libraries.clone(),
        packages,
        assets: planned.assets.clone(),
        asset_order: planned.asset_order.clone(),
        scan: vendor.scan.clone(),
        bundles: planned.bundles.clone(),
    };
    Ok(PendingVendor { planned, flags, vendor_request: Some(vendor_request) })
}

fn prepare_generate_step(vendored: Vendored<PendingVendor>) -> PendingGeneration {
    let (PendingVendor { planned, flags, vendor_request }, response) = vendored.into_parts();
    let vendor_dir = vendor_request.as_ref().map(|request| request.dir.as_path());
    let (bundle_url, stylesheet_urls) = response
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .map(|outcome| {
            (
                outcome.bundle_url.clone(),
                planned.vendor.is_some().then(|| outcome.stylesheet_urls.clone()),
            )
        })
        .unwrap_or((None, None));
    let vendor_report = vendor::outcome_report(vendor_dir, response);
    let generation = GenerationPlan {
        request: CodegenRequest {
            config: flags.config,
            jobs: planned.jobs,
            custom_data: CustomDataOutputs::default(),
            format: Format::Text,
            used: flags.assets.used || planned.vendor_used,
            skip_vendor_dir: planned.vendor_dir,
            scan: planned.vendor_scan,
            data_attributes: planned.data_attributes,
            bundle_url,
            stylesheet_urls,
        },
        run: RunOptions { check: flags.check, features: false, format: Format::Text },
    };
    PendingGeneration { vendor_report, generation }
}

fn sync_report(generated: Generated<PendingGeneration>) -> Report {
    let (PendingGeneration { vendor_report, generation }, response) = generated.into_parts();
    let generation_report = generation.report(response);
    let mut report = generate::combine_reports([vendor_report, generation_report], Format::Text);
    if report.status == ExitStatus::Error {
        report.changes = FileChanges::new();
    }
    report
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

    #[test]
    fn missing_vendor_help_shows_a_multiline_table() {
        assert_eq!(
            miette::Diagnostic::code(&Error::MissingVendor).unwrap().to_string(),
            "SOFI0809"
        );
        let help = miette::Diagnostic::help(&Error::MissingVendor).unwrap().to_string();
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
