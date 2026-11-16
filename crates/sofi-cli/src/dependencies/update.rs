//! `sofi update` as a pure core: pins moved to the newest versions their
//! ranges allow, without rewriting a range, through the shell's requests.

use core::ops::ControlFlow;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use super::{
    config_file::{ConfigDoc, Pin},
    fetch::{self, Installs, Label, Tally},
    npmrc::Routes,
    program::{Cmd, Error, Failure, Msg, Next, Outcome, Program, Uncompared, Write},
    project::{self, Asked, Gathering, Resolving, TarballChange, config_dir},
    registry::{self, Packument},
    resolve::{self, Packuments, Resolution, Roots},
    types::PackageName,
};
use crate::render::{self, Format};

/// A run of `sofi update`: the flags, checked.
#[derive(Debug)]
pub(crate) struct Input {
    /// The packages whose trees move; none moves every pin.
    pub(crate) names: Vec<PackageName>,
    pub(crate) config: PathBuf,
    pub(crate) change: TarballChange,
}

/// `sofi update`.
pub(crate) struct Update;

/// Where a run of `sofi update` is.
#[derive(Debug)]
pub(crate) enum Model {
    /// Reading the config file.
    Config(Input),
    Gathering {
        plan: Plan,
        gathering: Gathering,
    },
    /// Walking the trees of the named packages through the old pins, which
    /// `walk.prefer` holds, waiting for the packument of `name`.
    Walking {
        plan: Plan,
        walk: Resolving,
        name: PackageName,
    },
    Resolving {
        plan: Plan,
        asked: Asked,
    },
    Installing {
        finish: Finish,
        installs: Installs,
    },
    /// Comparing the elements of the dependency `name`.
    Comparing {
        finish: Finish,
        name: PackageName,
    },
}

/// The run's flags and the config file it read.
#[derive(Debug)]
pub(crate) struct Plan {
    input: Input,
    doc: ConfigDoc,
}

/// What the run writes and says once the installs and the comparisons are
/// done.
#[derive(Debug)]
pub(crate) struct Finish {
    write: Option<Write>,
    report: Vec<String>,
    /// The dependencies whose own version moved, left to compare.
    moved: Vec<(PackageName, Pin, Pin)>,
}

/// A step of `sofi update`.
type Step = Next<Model, Outcome<()>, Error>;

impl Program for Update {
    type Input = Input;
    type Model = Model;
    type Done = ();
    type Error = Error;

    fn init(input: Input) -> Step {
        let cmd = Cmd::Read(input.config.clone());
        ask(Model::Config(input), cmd)
    }

    fn update(model: Model, msg: Msg) -> Step {
        answered(model, msg)
    }
}

/// The next step of `sofi update` once `msg` answers the request of `model`.
fn answered(model: Model, msg: Msg) -> Step {
    match (model, msg) {
        (Model::Config(input), Msg::Read(text)) => configured(input, text),
        (Model::Gathering { plan, gathering }, msg) => {
            gathered(plan, project::gathered(gathering, msg))
        }
        (Model::Walking { plan, walk, name }, Msg::Packument(answer)) => {
            walked(plan, walk, name, answer)
        }
        (Model::Resolving { plan, asked }, msg) => resolved(plan, project::resolved(asked, msg)),
        (Model::Installing { finish, installs }, msg) => {
            installing(finish, fetch::installed(installs, msg))
        }
        (Model::Comparing { finish, name }, Msg::Compared(answer)) => {
            let warn = |why| render::render(&NotCompared { name: name.clone(), why }, Format::Text);
            let lines = answer.unwrap_or_else(|whys| whys.into_iter().flat_map(warn).collect());
            comparing(Finish { report: finish.report.into_iter().chain(lines).collect(), ..finish })
        }
        (_, _) => Next::Done(Err(Error::Internal { step: "sofi update" })),
    }
}

/// The elements of the dependency `name` were not compared: a warning, as the
/// pins are updated anyway.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
#[error("cannot compare the elements of {name}")]
#[diagnostic(severity(Warning))]
struct NotCompared {
    name: PackageName,
    #[source]
    #[diagnostic_source]
    why: Uncompared,
}

fn ask(model: Model, cmd: Cmd) -> Step {
    Next::Run { model, say: Vec::new(), cmd }
}

/// The config file read: every name must be an entry or a pin of it; its
/// roots are gathered next.
fn configured(input: Input, text: Result<Option<String>, Failure>) -> Step {
    let doc = text
        .map_err(Error::from)
        .and_then(|text| {
            ConfigDoc::parse(&input.config, &text.unwrap_or_default()).map_err(Error::from)
        })
        .and_then(|doc| known(&input.names, &doc).map(|()| doc));
    match doc {
        Ok(doc) => {
            let next = project::gather(&doc, config_dir(&input.config), None);
            gathered(Plan { input, doc }, next)
        }
        Err(error) => Next::Done(Err(error)),
    }
}

/// An error naming the first of `names` that `doc` neither has an entry nor a
/// pin of.
fn known(names: &[PackageName], doc: &ConfigDoc) -> Result<(), Error> {
    let (pins, entries) = (doc.pins(), doc.names());
    names
        .iter()
        .find(|name| {
            !pins.contains_key(*name) && !entries.iter().any(|entry| entry == name.as_str())
        })
        .map_or(Ok(()), |name| Err(Error::UnknownPackage { name: name.to_string() }))
}

/// `next` of the gathering, as a step of `sofi update`; the walk starts from
/// the old pins.
fn gathered(plan: Plan, next: Next<Gathering, (Roots, Routes), Error>) -> Step {
    match next {
        Next::Run { model, say, cmd } => {
            Next::Run { model: Model::Gathering { plan, gathering: model }, say, cmd }
        }
        Next::Done(Ok((roots, routes))) => {
            let prefer = project::versions(&plan.doc.pins());
            walking(plan, Resolving { roots, prefer, routes, known: Packuments::default() })
        }
        Next::Done(Err(error)) => Next::Done(Err(error)),
    }
}

/// The packument the walk of the named trees through the old pins
/// (`given.prefer`) needs next; else the resolution preferring the old pins
/// outside those trees, and none when no package is named.
fn walking(plan: Plan, given: Resolving) -> Step {
    let names: BTreeSet<PackageName> = plan.input.names.iter().cloned().collect();
    match resolve::tree_of(&names, &given.prefer, &given.known) {
        ControlFlow::Continue(name) => {
            let cmd =
                Cmd::Packument { name: name.clone(), registry: given.routes.registry_for(&name) };
            ask(Model::Walking { plan, walk: given, name }, cmd)
        }
        ControlFlow::Break(Ok(tree)) => {
            let prefer = given
                .prefer
                .into_iter()
                .filter(|(name, _)| !names.is_empty() && !tree.contains(name))
                .collect();
            resolved(plan, project::resolving(Resolving { prefer, ..given }))
        }
        ControlFlow::Break(Err(error)) => Next::Done(Err(error.into())),
    }
}

/// The walk on, with the packument of `name` the registry answered.
fn walked(
    plan: Plan,
    walk: Resolving,
    name: PackageName,
    answer: Result<Packument, registry::Error>,
) -> Step {
    match answer {
        Ok(packument) => {
            walking(plan, Resolving { known: walk.known.with(name, packument), ..walk })
        }
        Err(error) => Next::Done(Err(project::unrouted(&walk.routes, &name, error))),
    }
}

/// `next` of the resolution, as a step of `sofi update`.
fn resolved(plan: Plan, next: Next<Asked, (Resolution, Routes), Error>) -> Step {
    match next {
        Next::Run { model, say, cmd } => {
            Next::Run { model: Model::Resolving { plan, asked: model }, say, cmd }
        }
        Next::Done(Ok((resolution, routes))) => match finish(plan, &resolution) {
            Ok((finish, pins)) => installing(finish, fetch::install(routes, &fetch::pinned(&pins))),
            Err(error) => Next::Done(Err(error)),
        },
        Next::Done(Err(error)) => Next::Done(Err(error)),
    }
}

/// What the run writes and says once the pins of `resolution` are installed,
/// and those pins: nothing to write when no pin moved; a pin whose tarball
/// changed stops it unless accepted.
fn finish(
    plan: Plan,
    resolution: &Resolution,
) -> Result<(Finish, BTreeMap<PackageName, Pin>), Error> {
    let Plan { input, doc } = plan;
    let stored = doc.pins();
    let pins = resolution.pins();
    let accepted = project::tarball_changes(&stored, &pins, input.change)?;
    let lines: Vec<String> = project::pin_lines(&project::versions(&stored), &pins)
        .into_iter()
        .chain(accepted)
        .collect();
    let finish = if lines.is_empty() {
        Finish { write: None, report: vec!["everything is current".to_owned()], moved: Vec::new() }
    } else {
        let moved = moved(&doc, &stored, &pins);
        let write = Write { path: input.config, text: doc.with_pins(&pins).text() };
        Finish { write: Some(write), report: lines, moved }
    };
    Ok((finish, pins))
}

/// The entries of `doc` whose pin moved from `old` to another version in
/// `new`, with both pins.
fn moved(
    doc: &ConfigDoc,
    old: &BTreeMap<PackageName, Pin>,
    new: &BTreeMap<PackageName, Pin>,
) -> Vec<(PackageName, Pin, Pin)> {
    doc.names()
        .iter()
        .filter_map(|entry| PackageName::try_from(entry.as_str()).ok())
        .filter_map(|name| Some((old.get(&name)?.clone(), new.get(&name)?.clone(), name)))
        .filter(|(was, now, _)| was.version != now.version)
        .map(|(was, now, name)| (name, was, now))
        .collect()
}

/// `next` of the installs, as a step of `sofi update`: the install summary
/// goes before the lines of the pins.
fn installing(finish: Finish, next: Next<Installs, Tally, Error>) -> Step {
    match next {
        Next::Run { model, say, cmd } => {
            Next::Run { model: Model::Installing { finish, installs: model }, say, cmd }
        }
        Next::Done(Ok(tally)) => {
            let installs = fetch::view(&Label::Pins, tally).say;
            comparing(Finish {
                report: installs.into_iter().chain(finish.report).collect(),
                ..finish
            })
        }
        Next::Done(Err(error)) => Next::Done(Err(error)),
    }
}

/// The comparison of the next dependency that moved; else the outcome.
fn comparing(finish: Finish) -> Step {
    let Finish { write, report, moved } = finish;
    match moved.split_first() {
        Some(((name, old, new), rest)) => {
            let cmd =
                Cmd::CompareElements { name: name.clone(), old: old.clone(), new: new.clone() };
            let left = Finish { write, report, moved: rest.to_vec() };
            ask(Model::Comparing { finish: left, name: name.clone() }, cmd)
        }
        None => {
            Next::Done(Ok(Outcome { writes: write.into_iter().collect(), say: report, done: () }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dependencies::{
        program::{
            Package, feed,
            fixtures::{Fallible, ICONS, LIT, UI_KIT, packument, pin},
        },
        types::RegistryUrl,
    };

    /// The fixture packuments of the kit, the icons and lit.
    fn packuments() -> Fallible<(Packument, Packument, Packument)> {
        let npmjs = RegistryUrl::npmjs();
        Ok((
            packument(UI_KIT, "@acme/ui-kit", &npmjs)?,
            packument(ICONS, "@acme/icons", &npmjs)?,
            packument(LIT, "lit", &npmjs)?,
        ))
    }

    /// A config file with the kit and the icons at `^1.0.0`, and `pins`.
    fn config(pins: &[(&str, &Pin)]) -> Fallible<String> {
        let entries = "[dependencies]\n\"@acme/ui-kit\" = { version = \"^1.0.0\", output = \"src/kit.rs\" }\n\"@acme/icons\" = { version = \"^1.0.0\", output = \"src/icons.rs\" }\n";
        let pins = pins
            .iter()
            .map(|(name, pin)| Ok((PackageName::try_from(*name)?, (*pin).clone())))
            .collect::<Fallible<BTreeMap<_, _>>>()?;
        Ok(ConfigDoc::parse(&PathBuf::from("sofi.toml"), entries)?.with_pins(&pins).text())
    }

    fn input(names: &[&str]) -> Fallible<Input> {
        let names =
            names.iter().map(|name| PackageName::try_from(*name)).collect::<Result<_, _>>()?;
        Ok(Input { names, config: "sofi.toml".into(), change: TarballChange::Refuse })
    }

    fn read(text: &str) -> Msg {
        Msg::Read(Ok(Some(text.to_owned())))
    }

    fn routes() -> Msg {
        Msg::Npmrc(Ok(Routes::default()))
    }

    fn asked(name: &str) -> Fallible<Cmd> {
        Ok(Cmd::Packument { name: PackageName::try_from(name)?, registry: RegistryUrl::npmjs() })
    }

    /// How a run ended: its outcome, or its error's text.
    fn ended(next: Step) -> Fallible<Result<Outcome<()>, String>> {
        Ok(next.step().err().ok_or("still running")?.map_err(|error| error.to_string()))
    }

    #[test]
    fn an_unknown_name_stops_before_any_other_request() -> Fallible<()> {
        let (cmds, next) =
            feed::<Update>(input(&["@acme/nope"])?, vec![read(&config(&[])?), routes()]);
        assert_eq!(cmds, [Cmd::Read("sofi.toml".into())]);
        assert_eq!(
            ended(next)?.map(|outcome| outcome.say),
            Err("@acme/nope is not in [dependencies] or [pins]".to_owned())
        );
        Ok(())
    }

    #[test]
    fn a_name_walks_its_tree_once_and_keeps_the_other_pins() -> Fallible<()> {
        let (kit, icons, lit) = packuments()?;
        let (kit_pin, icons_pin, lit_pin) =
            (pin(&kit, "1.0.0")?, pin(&icons, "1.0.0")?, pin(&lit, "3.0.0")?);
        let pinned =
            config(&[("@acme/ui-kit", &kit_pin), ("@acme/icons", &icons_pin), ("lit", &lit_pin)])?;
        let changes = vec!["additive <acme-icon> element added".to_owned()];
        let (cmds, next) = feed::<Update>(
            input(&["@acme/icons"])?,
            vec![
                read(&pinned),
                routes(),
                Msg::Packument(Ok(icons.clone())),
                Msg::Packument(Ok(kit)),
                Msg::Packument(Ok(lit)),
                Msg::Cached(true),
                Msg::Cached(true),
                Msg::Cached(true),
                Msg::Compared(Ok(changes)),
            ],
        );
        let moved = pin(&icons, "1.2.0")?;
        assert_eq!(
            cmds,
            [
                Cmd::Read("sofi.toml".into()),
                Cmd::LoadNpmrc(".".into()),
                asked("@acme/icons")?,
                asked("@acme/ui-kit")?,
                asked("lit")?,
                Cmd::Cached(Package {
                    name: PackageName::try_from("@acme/icons")?,
                    pin: moved.clone()
                }),
                Cmd::Cached(Package { name: PackageName::try_from("@acme/ui-kit")?, pin: kit_pin }),
                Cmd::Cached(Package { name: PackageName::try_from("lit")?, pin: lit_pin }),
                Cmd::CompareElements {
                    name: PackageName::try_from("@acme/icons")?,
                    old: icons_pin,
                    new: moved,
                },
            ]
        );
        let outcome = ended(next)?;
        assert_eq!(outcome.as_ref().map(|outcome| outcome.writes.len()), Ok(1));
        assert_eq!(
            outcome.map(|outcome| outcome.say),
            Ok(vec![
                "[pins]: 0 fetched, 3 already cached".to_owned(),
                "~ @acme/icons 1.0.0 -> 1.2.0".to_owned(),
                "additive <acme-icon> element added".to_owned(),
            ])
        );
        Ok(())
    }

    #[test]
    fn nothing_moved_writes_nothing_and_says_everything_is_current() -> Fallible<()> {
        let (kit, icons, lit) = packuments()?;
        let (kit_pin, icons_pin, lit_pin) =
            (pin(&kit, "1.1.0")?, pin(&icons, "1.2.0")?, pin(&lit, "3.3.1")?);
        let pinned =
            config(&[("@acme/ui-kit", &kit_pin), ("@acme/icons", &icons_pin), ("lit", &lit_pin)])?;
        let (_, next) = feed::<Update>(
            input(&[])?,
            vec![
                read(&pinned),
                routes(),
                Msg::Packument(Ok(icons)),
                Msg::Packument(Ok(kit)),
                Msg::Packument(Ok(lit)),
                Msg::Cached(true),
                Msg::Cached(true),
                Msg::Cached(true),
            ],
        );
        assert_eq!(
            ended(next)?,
            Ok(Outcome {
                writes: Vec::new(),
                say: vec![
                    "[pins]: 0 fetched, 3 already cached".to_owned(),
                    "everything is current".to_owned()
                ],
                done: ()
            })
        );
        Ok(())
    }

    #[test]
    fn a_failed_comparison_says_why_the_elements_were_not_compared() -> Fallible<()> {
        let (kit, icons, lit) = packuments()?;
        let (kit_pin, icons_pin, lit_pin) =
            (pin(&kit, "1.0.0")?, pin(&icons, "1.2.0")?, pin(&lit, "3.3.1")?);
        let pinned =
            config(&[("@acme/ui-kit", &kit_pin), ("@acme/icons", &icons_pin), ("lit", &lit_pin)])?;
        let none = Uncompared::NoCustomElements {
            name: PackageName::try_from("@acme/ui-kit")?,
            version: pin(&kit, "1.1.0")?.version,
        };
        let (_, next) = feed::<Update>(
            input(&[])?,
            vec![
                read(&pinned),
                routes(),
                Msg::Packument(Ok(icons)),
                Msg::Packument(Ok(kit)),
                Msg::Packument(Ok(lit)),
                Msg::Cached(true),
                Msg::Cached(true),
                Msg::Cached(true),
                Msg::Compared(Err(vec![none])),
            ],
        );
        assert_eq!(
            ended(next)?.map(|outcome| outcome.say),
            Ok(vec![
                "[pins]: 0 fetched, 3 already cached".to_owned(),
                "~ @acme/ui-kit 1.0.0 -> 1.1.0".to_owned(),
                "  ⚠ cannot compare the elements of @acme/ui-kit".to_owned(),
                "  ╰─▶   × @acme/ui-kit 1.1.0 has no customElements".to_owned(),
                String::new(),
            ])
        );
        Ok(())
    }

    #[test]
    fn a_pin_whose_tarball_changed_stops_before_any_write() -> Fallible<()> {
        let (kit, icons, lit) = packuments()?;
        let (kit_pin, icons_pin) = (pin(&kit, "1.1.0")?, pin(&icons, "1.2.0")?);
        let changed = Pin { version: pin(&lit, "3.3.1")?.version, ..pin(&lit, "3.0.0")? };
        let pinned =
            config(&[("@acme/ui-kit", &kit_pin), ("@acme/icons", &icons_pin), ("lit", &changed)])?;
        let (_, next) = feed::<Update>(
            input(&[])?,
            vec![
                read(&pinned),
                routes(),
                Msg::Packument(Ok(icons)),
                Msg::Packument(Ok(kit)),
                Msg::Packument(Ok(lit)),
            ],
        );
        assert_eq!(
            ended(next)?.map(|outcome| outcome.writes),
            Err("the registry changed the tarball of lit 3.3.1".to_owned())
        );
        Ok(())
    }
}
