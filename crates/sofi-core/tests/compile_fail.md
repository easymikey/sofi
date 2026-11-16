# What a plan refuses to compile

Run by `cargo test --doc`, through `src/lib.rs`. An effect out of order, or
twice, is a type error with a sentence, and an answer of the world cannot be
made by hand.

## Answers

A `Routed` or a `Resolved` cannot be made by hand, so `resolve` cannot be
reached without the `.npmrc` being read:

```compile_fail,E0451
use sofi_core::{Plan, Project, npmrc::Routing, plan::{answer::{Resolved, Routed}, stage}, plan::Resolvable};
fn forged<R: Resolvable>(project: Project, roots: R) -> Plan<Resolved<R>, stage::Resolved> {
    project.ready(Routed { value: roots, routing: Routing::default() }).resolve()
}
```

```compile_fail,E0599
use sofi_core::{Plan, Project, plan::{answer::Resolved, stage, Resolvable}, resolve::Resolution};
fn forged<R: Resolvable>(project: Project, roots: R, found: Resolution) -> Plan<Resolved<R>, stage::Resolved> {
    project.ready(Resolved::of(roots, found)).resolve()
}
```

```compile_fail,E0451
use sofi_core::{Plan, npmrc::Routing, plan::{answer::{Resolved, Routed}, stage}, plan::Resolvable};
fn forged<R: Resolvable>(plan: Plan<R, stage::Loaded>) -> Plan<Resolved<R>, stage::Resolved> {
    plan.map(|roots| Routed { value: roots, routing: Routing::default() }).resolve()
}
```

## Order

`config` (and `lock`, `ready`): twice, and after another effect.

```compile_fail,E0277
use sofi_core::Project;
fn twice(project: Project) {
    let _plan = project.config("sofi.toml".as_ref()).config("sofi.toml".as_ref());
}
```

```compile_fail,E0277
use sofi_core::Project;
fn late(project: Project) {
    let _plan = project.config("sofi.toml".as_ref()).routes().config("sofi.toml".as_ref());
}
```

`or_default`: straight after `config`, and once.

```
use sofi_core::{Plan, Project, config::Config, plan::stage};
fn added(project: Project) -> Plan<Config, stage::Loaded> {
    project.config("sofi.toml".as_ref()).or_default()
}
```

```compile_fail,E0599
use sofi_core::Project;
fn unread(project: Project) {
    let _plan = project.or_default();
}
```

```compile_fail,E0599
use sofi_core::Project;
fn twice(project: Project) {
    let _plan = project.config("sofi.toml".as_ref()).or_default().or_default();
}
```

```compile_fail,E0599
use sofi_core::Project;
fn late(project: Project) {
    let _plan = project.config("sofi.toml".as_ref()).map(|config| config).or_default();
}
```

`routes`: twice, and after `resolve`.

```compile_fail,E0277
use sofi_core::Project;
fn twice(project: Project) {
    let _plan = project.config("sofi.toml".as_ref()).routes().routes();
}
```

```compile_fail,E0277
use sofi_core::{Plan, config::Config, plan::{answer::Resolved, stage}};
fn late(resolved: Plan<Resolved<Config>, stage::Resolved>) {
    let _plan = resolved.map(|resolved| resolved.into_parts().0).routes();
}
```

`resolve`: twice ("too late for `resolve`"), and before `routes`
("`resolve` needs the routes `.routes()` reads").

```compile_fail,E0277
use sofi_core::{Plan, Project, config::Config, plan::{answer::Resolved, stage}};
fn twice(project: Project) -> Plan<Resolved<Config>, stage::Resolved> {
    project.config("sofi.toml".as_ref()).routes().resolve().resolve()
}
```

```compile_fail,E0277
use sofi_core::{Plan, Project, config::Config, plan::{answer::Resolved, stage}};
fn early(project: Project) -> Plan<Resolved<Config>, stage::Resolved> {
    project.config("sofi.toml".as_ref()).resolve()
}
```

`audit`: before `resolve` ("`audit` needs the packages `.resolve()`
picked"), and twice ("no `audit` at `Audited`").

```compile_fail,E0277
use sofi_core::Project;
fn early(project: Project) {
    let _plan = project.config("sofi.toml".as_ref()).routes().audit();
}
```

```compile_fail,E0277
use sofi_core::{Plan, config::Config, plan::{answer::Resolved, stage}};
fn twice(resolved: Plan<Resolved<Config>, stage::Resolved>) {
    let _plan = resolved.audit().map(|audited| audited.into_parts().0).audit();
}
```

`fetch`: twice, and after `describe`.

```compile_fail,E0277
use sofi_core::{Plan, fetch::Packages, plan::stage};
fn twice<P: Packages>(routed: Plan<P, stage::Routed>) {
    let _plan = routed.fetch().map(|fetched| fetched.into_value()).fetch();
}
```

```compile_fail,E0277
use sofi_core::{Plan, fetch::Packages, plan::stage};
fn late<P: Packages>(described: Plan<P, stage::Described>) {
    let _plan = described.fetch();
}
```

`describe`: twice, and straight after an effect whose answer is unused.

```compile_fail,E0277
use sofi_core::{Plan, elements::Manifests, plan::stage};
fn twice<M: Manifests>(diff: Plan<M, stage::Loaded>) {
    let _plan = diff.describe().map(|described| described.into_value()).describe();
}
```

```compile_fail,E0277
use sofi_core::{Plan, ask::Prompt, elements::Manifests, plan::stage};
fn early<M: Manifests>(diff: Plan<M, stage::Loaded>) {
    let _plan = diff.ask(|_| Prompt::Given(())).describe();
}
```

`read`, `list`, `ask`: twice in a row, and after the plan is over.

```compile_fail,E0277
use sofi_core::{Plan, file::Paths, plan::stage};
fn twice<P: Paths>(folder: Plan<P, stage::Loaded>) {
    let _plan = folder.read().read();
}
```

```compile_fail,E0277
use sofi_core::{Plan, file::Dirs, plan::stage};
fn twice<D: Dirs>(locked: Plan<D, stage::Loaded>) {
    let _plan = locked.list().list();
}
```

```compile_fail,E0277
use sofi_core::{Plan, ask::Prompt, plan::stage};
fn twice(locked: Plan<(), stage::Loaded>) {
    let _plan = locked.ask(|_| Prompt::Given(())).ask(|_| Prompt::Given(()));
}
```

```compile_fail,E0277
use sofi_core::{Plan, ask::Prompt, plan::stage, report::IntoReport};
fn late<P: IntoReport>(pruned: Plan<P, stage::Resolved>) {
    let _plan = pruned.report().ask(|_| Prompt::Given(()));
}
```

`then` and `report`: twice, and before the plan holds anything.

```compile_fail,E0277
use sofi_core::{Command, Plan, plan::stage};
fn twice<C: Command>(add: Plan<C, stage::Loaded>) {
    let _plan = add.then::<C>().report();
}
```

```compile_fail,E0277
use sofi_core::Project;
fn early(project: Project) {
    let _plan = project.report();
}
```

A plan is consumed by the step that follows it:

```compile_fail,E0382
use sofi_core::{Plan, config::Config, plan::stage};
fn twice(plan: Plan<Config, stage::Loaded>) {
    let _first = plan.routes();
    let _second = plan.routes();
}
```

And a plan cannot be reported from a value that is no `IntoReport`:

```compile_fail,E0277
use sofi_core::{Plan, config::Config, plan::stage};
fn silent(removal: Plan<Config, stage::Loaded>) {
    let _plan = removal.report();
}
```
