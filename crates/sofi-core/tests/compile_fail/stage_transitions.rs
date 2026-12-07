use sofi_core::{
    Plan, Project,
    exchange::CacheKeys,
    fetch::Packages,
    file::Paths,
    plan::{Resolvable, answer::Resolved, stage},
    report::IntoReport,
};

fn double_config(project: Project<'_>) {
    let _plan = project.config("sofi.toml".as_ref()).config("sofi.toml".as_ref());
}

fn double_resolve<R: Resolvable>(resolved: Plan<'_, Resolved<R>, stage::Resolved>) {
    let _plan = resolved.map(|resolved| resolved.into_parts().0).resolve();
}

fn audit_before_resolve<R: Resolvable>(project: Project<'_>, value: R) {
    let _plan = project.ready(value).audit();
}

fn read_without_settle_resolve<P: Paths + Resolvable>(loaded: Plan<'_, P, stage::Loaded>) {
    let _plan = loaded.read().resolve();
}

fn read_without_settle_report<P: Paths + IntoReport>(loaded: Plan<'_, P, stage::Loaded>) {
    let _plan = loaded.read().report();
}

fn fetch_at_start(project: Project<'_>) {
    let _plan = project.fetch();
}

fn resolve_after_fetch<P: Packages + Resolvable>(loaded: Plan<'_, P, stage::Loaded>) {
    let _plan = loaded.fetch().map(|fetched| fetched.into_value()).resolve();
}

fn fetch_without_settle<K: CacheKeys + Packages>(
    loaded: Plan<'_, K, stage::Loaded>,
) {
    let _plan = loaded.cached().fetch();
}

fn main() {}
