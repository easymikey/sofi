use sofi_core::{Command, Plan, Project, config::Config, fetch::Packages, file::{Dirs, Paths}, elements::Manifests, plan::{answer::Resolved, stage}};

fn config_twice(project: Project) {
    let _plan = project.config("sofi.toml".as_ref()).config("sofi.toml".as_ref());
}

fn config_late(project: Project) {
    let _plan = project.config("sofi.toml".as_ref()).resolve().config("sofi.toml".as_ref());
}

fn or_default_unread(project: Project) {
    let _plan = project.or_default();
}

fn or_default_twice(project: Project) {
    let _plan = project.config("sofi.toml".as_ref()).or_default().or_default();
}

fn or_default_late(project: Project) {
    let _plan = project.config("sofi.toml".as_ref()).map(|config| config).or_default();
}

fn resolve_twice(resolved: Plan<Resolved<Config>, stage::Resolved>) {
    let _plan = resolved.map(|resolved| resolved.into_parts().0).resolve();
}

fn audit_early(project: Project) {
    let _plan = project.config("sofi.toml".as_ref()).audit();
}

fn audit_twice(resolved: Plan<Resolved<Config>, stage::Resolved>) {
    let _plan = resolved.audit().map(|audited| audited.into_parts().0).audit();
}

fn fetch_twice<P: Packages>(loaded: Plan<P, stage::Loaded>) {
    let _plan = loaded.fetch().map(|fetched| fetched.into_value()).fetch();
}

fn fetch_late<P: Packages>(described: Plan<P, stage::Described>) {
    let _plan = described.fetch();
}

fn describe_twice<M: Manifests>(diff: Plan<M, stage::Loaded>) {
    let _plan = diff.describe().map(|described| described.into_value()).describe();
}

fn read_twice<P: Paths>(folder: Plan<P, stage::Loaded>) {
    let _plan = folder.read().read();
}

fn list_twice<D: Dirs>(locked: Plan<D, stage::Loaded>) {
    let _plan = locked.list().list();
}

fn then_twice<C: Command>(add: Plan<C, stage::Loaded>) {
    let _plan = add.then::<C>().report();
}

fn report_early(project: Project) {
    let _plan = project.report();
}

fn main() {}
