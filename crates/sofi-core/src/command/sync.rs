//! `sofi sync`: unified fetch -> `--used` scan -> vendor/bundle -> `sofi gen` command.

use alloc::collections::BTreeSet;
use std::path::PathBuf;

use crate::{
    command::{
        Command,
        fetch::{self, Fetch, FetchList},
        generate::{
            self, Generate, GenerationPlan, RunOptions,
            libraries::{PlannedJobs, generation_jobs_at},
            work::{CodegenRequest, CustomDataOutputs, Generations},
        },
        vendor::{self, VendorPlans, VendorRequest},
    },
    exchange::CacheKeys,
    integrity::Integrity,
    plan::{
        Plan, Project,
        answer::{Cached, Generated, Vendored},
        stage,
    },
    report::{ExitStatus, Format, Report},
};

/// Fetches packages, runs `--used` tree-shaking, vendors or bundles JS assets, and generates Rust bindings.
#[derive(Debug, Clone, clap::Args)]
#[expect(clippy::struct_excessive_bools, reason = "clap CLI flags map directly to Sync booleans")]
pub struct Sync {
    /// Path to `sofi.toml`
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// Write nothing; exit 1 with drift if vendored outputs or generated Rust files differ
    #[arg(long)]
    pub check: bool,
    /// Tree-shake generated Rust bindings and vendored JS to components used in project sources
    #[arg(long)]
    pub used: bool,
    /// Bundle and minify reachable ESM modules into `<vendor.dir>/bundle.<hash>.js`
    #[arg(long)]
    pub bundle: bool,
    /// Skip fetching packages from the network and use only the local cache
    #[arg(long)]
    pub offline: bool,
    /// The package cache to read/fill; for tests
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

/// Why `sofi sync` cannot proceed.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// `--bundle` requires `[vendor]` with `dir` in `sofi.toml`.
    #[error("`--bundle` requires `[vendor]` with `dir` configured in sofi.toml")]
    #[diagnostic(help("add `[vendor]\ndir = \"public/vendor\"` to sofi.toml"))]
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

fn plan_sync(args: Sync, project: Project<'_>) -> Plan<'_, Report> {
    let flags = SyncFlags {
        config: args.config.clone(),
        check: args.check,
        used: args.used,
        bundle: args.bundle,
        cache: args.cache.clone(),
    };
    if args.offline {
        let gen_plan = generation_jobs_at(project.ready(flags.as_generate()));
        return finish_sync_plan(gen_plan, flags);
    }
    let fetch_args = Fetch { manifest: None, config: args.config, cache: args.cache };
    let fetched =
        fetch::config_packages(project, fetch_args).read().map(FetchList::from_config).fetch();
    let gen_flags = flags.as_generate();
    let gen_plan = generation_jobs_at(fetched.map(move |_| gen_flags));
    finish_sync_plan(gen_plan, flags)
}

#[derive(Debug, Clone)]
struct SyncFlags {
    config: PathBuf,
    check: bool,
    used: bool,
    bundle: bool,
    cache: Option<PathBuf>,
}

impl SyncFlags {
    fn as_generate(&self) -> Generate {
        Generate {
            manifests: Vec::new(),
            output: None,
            backend: None,
            layout: None,
            loader: None,
            print_features: false,
            types: None,
            meta: false,
            serde: false,
            tokens: Vec::new(),
            only: Vec::new(),
            except: Vec::new(),
            rename: Vec::new(),
            strip_prefix: None,
            used: self.used,
            config: self.config.clone(),
            check: self.check,
            format: Format::Text,
            vscode_data: None,
            css_data: None,
            cache: self.cache.clone(),
        }
    }
}

struct PendingSyncPins {
    planned: PlannedJobs,
    flags: SyncFlags,
}

impl CacheKeys for PendingSyncPins {
    fn cache_keys(&self) -> Vec<Integrity> {
        self.planned
            .vendor
            .iter()
            .flat_map(|_| self.planned.pins.iter().map(|pin| pin.1.integrity.clone()))
            .collect()
    }
}

struct SyncVendorStep {
    planned: PlannedJobs,
    flags: SyncFlags,
    vendor_request: Option<VendorRequest>,
}

impl VendorPlans for SyncVendorStep {
    fn vendor_request(&self) -> Option<VendorRequest> {
        self.vendor_request.clone()
    }
}

struct SyncGenerateStep {
    vendor_report: Report,
    generation: GenerationPlan,
}

impl Generations for SyncGenerateStep {
    fn request(&self) -> CodegenRequest {
        self.generation.request()
    }
}

fn finish_sync_plan<S: stage::Settled + stage::BeforeGenerator + stage::Stage<Settled = S>>(
    plan: Plan<'_, PlannedJobs, S>,
    flags: SyncFlags,
) -> Plan<'_, Report> {
    plan.map(move |planned| PendingSyncPins { planned, flags })
        .cached()
        .try_map(prepare_vendor_step)
        .vendor()
        .map(prepare_generate_step)
        .generate()
        .map(sync_report)
        .report()
}

fn prepare_vendor_step(cached: Cached<PendingSyncPins>) -> Result<SyncVendorStep, Error> {
    let (PendingSyncPins { planned, flags }, found) = cached.into_parts();
    let Some(vendor) = &planned.vendor else {
        return (!flags.bundle)
            .then_some(SyncVendorStep { planned, flags, vendor_request: None })
            .ok_or(Error::MissingVendor);
    };
    let packages = vendor::collect_cached_packages(&planned.pins, found)?;
    let dir = planned.config_dir.join(&vendor.dir);
    let url_prefix = vendor
        .url_prefix
        .as_ref()
        .map(|b| b.as_str().to_owned())
        .unwrap_or_else(|| "/vendor".to_owned());
    let used = flags.used || vendor.used;
    let bundle = flags.bundle || vendor.bundle;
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
        scan: vendor.scan.clone(),
        bundles: planned.bundles.clone(),
    };
    Ok(SyncVendorStep { planned, flags, vendor_request: Some(vendor_request) })
}

fn prepare_generate_step(vendored: Vendored<SyncVendorStep>) -> SyncGenerateStep {
    let (SyncVendorStep { planned, flags, vendor_request }, response) = vendored.into_parts();
    let vendor_dir = vendor_request.as_ref().map(|req| req.dir.as_path());
    let bundle_url = response
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .and_then(|outcome| outcome.bundle_url.clone());
    let vendor_report = vendor::outcome_report(vendor_dir, response);
    let generation = GenerationPlan {
        request: CodegenRequest {
            config: flags.config,
            jobs: planned.jobs,
            custom_data: CustomDataOutputs::default(),
            format: Format::Text,
            used: flags.used || planned.vendor_used,
            skip_vendor_dir: planned.vendor_dir,
            scan: planned.vendor_scan,
            bundle_url,
        },
        run: RunOptions { check: flags.check, features: false, format: Format::Text },
    };
    SyncGenerateStep { vendor_report, generation }
}

fn sync_report(generated: Generated<SyncGenerateStep>) -> Report {
    let (SyncGenerateStep { vendor_report, generation }, gen_response) = generated.into_parts();
    let gen_report = match gen_response {
        Err(lines) => Report { stderr: lines, status: ExitStatus::Error, ..Report::default() },
        Ok(response) => generation.run.report_response(response),
    };
    let mut report =
        generate::merge_report_pair((vendor_report, BTreeSet::new()), gen_report, Format::Text).0;
    if report.status == ExitStatus::Error {
        report.effects = crate::report::FileChanges::new();
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::{pending_requests, round_error, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Request, Requests, Responses},
        file::File,
        secret::Text,
    };
    use rstest::{fixture, rstest};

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
            used: false,
            bundle: false,
            offline: true,
            cache: Some("custom-cache".into()),
        }
    }

    #[test]
    fn missing_vendor_help_shows_a_multiline_table() {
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

        let absent = Responses {
            cached: [(digest, crate::exchange::InCache::Absent)].into_iter().collect(),
            ..answers
        };
        let offline_err = round_error(run(offline, &absent, Verbosity::Normal))
            .expect("uncached package should fail offline");
        assert!(offline_err.to_string().contains("cannot generate"), "{offline_err}");
    }
}
