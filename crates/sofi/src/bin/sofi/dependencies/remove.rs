//! `sofi remove` as a pure core: a dependency out of `sofi.toml`, and the
//! pins nothing needs any more, through the shell's requests.

use std::{collections::BTreeMap, path::PathBuf};

use super::{
    config_file::{ConfigDoc, Pin, Problem},
    npmrc::Routes,
    program::{Cmd, Error, Failure, Msg, Next, Outcome, Program, Write},
    project::{self, Asked, Gathering, Resolving, config_dir},
    resolve::{Packuments, Resolution, Roots},
    types::PackageName,
};
use crate::render::{self, Advice, Help};

/// A run of `sofi remove`: the flags.
#[derive(Debug)]
pub(crate) struct Input {
    /// The entry of `[dependencies]` to delete, as written.
    pub(crate) name: String,
    pub(crate) config: PathBuf,
}

/// `sofi remove`.
pub(crate) struct Remove;

/// Where a run of `sofi remove` is.
#[derive(Debug)]
pub(crate) enum Model {
    /// Reading the config file.
    Config(Input),
    Gathering {
        kept: Kept,
        gathering: Gathering,
    },
    Resolving {
        kept: Kept,
        asked: Asked,
    },
}

/// What the run keeps of the config file while it resolves what remains.
#[derive(Debug)]
pub(crate) struct Kept {
    config: PathBuf,
    /// The config file without the entry, its pins as they were.
    trimmed: ConfigDoc,
    stored: BTreeMap<PackageName, Pin>,
    /// Said when the entry had an output file, which stays.
    note: Option<String>,
}

/// A step of `sofi remove`.
type Step = Next<Model, Outcome<()>, Error>;

impl Program for Remove {
    type Input = Input;
    type Model = Model;
    type Done = ();
    type Error = Error;

    fn init(input: Input) -> Step {
        let cmd = Cmd::Read(input.config.clone());
        Next::Run { model: Model::Config(input), say: Vec::new(), cmd }
    }

    fn update(model: Model, msg: Msg) -> Step {
        answered(model, msg)
    }
}

/// The next step of `sofi remove` once `msg` answers the request of `model`.
fn answered(model: Model, msg: Msg) -> Step {
    match (model, msg) {
        (Model::Config(input), Msg::Read(text)) => configured(input, text),
        (Model::Gathering { kept, gathering }, msg) => {
            gathered(kept, project::gathered(gathering, msg))
        }
        (Model::Resolving { kept, asked }, msg) => resolved(kept, project::resolved(asked, msg)),
        (Model::Config(_), _) => Next::Done(Err(Error::Internal { step: "sofi remove" })),
    }
}

/// The config file read: the entry must be in it; the roots that remain are
/// gathered next.
fn configured(input: Input, text: Result<Option<String>, Failure>) -> Step {
    let kept = text
        .map_err(Error::from)
        .and_then(|text| ConfigDoc::parse(&input.config, &text.unwrap_or_default()))
        .and_then(|doc| without(input, doc));
    match kept {
        Ok(kept) => {
            let next = project::gather(&kept.trimmed, config_dir(&kept.config), None);
            gathered(kept, next)
        }
        Err(error) => Next::Done(Err(error)),
    }
}

/// `doc` without the entry `input` names; an error listing the entries when
/// it has none by that name.
fn without(input: Input, doc: ConfigDoc) -> Result<Kept, Error> {
    let names = doc.names();
    if !names.contains(&input.name) {
        return Err(Error::NotAnEntry { name: input.name, known: names });
    }
    Ok(Kept {
        note: doc
            .output_of(&input.name)
            .map(|output| format!("{output} is no longer generated; delete it if unused")),
        stored: doc.pins(),
        trimmed: doc.without_dependency(&input.name)?,
        config: input.config,
    })
}

/// `next` of the gathering, as a step of `sofi remove`; the resolution holds
/// the stored pins. Whatever fails from here on only leaves the pins alone.
fn gathered(kept: Kept, next: Next<Gathering, (Roots, Routes), Error>) -> Step {
    match next {
        Next::Run { model, say, cmd } => {
            Next::Run { model: Model::Gathering { kept, gathering: model }, say, cmd }
        }
        Next::Done(Ok((roots, routes))) => {
            let prefer = project::versions(&kept.stored);
            let given = Resolving { roots, prefer, routes, known: Packuments::default() };
            resolved(kept, project::resolving(given))
        }
        Next::Done(Err(error)) => Next::Done(Ok(view(kept, Err(error)))),
    }
}

/// `next` of the resolution, as a step of `sofi remove`.
fn resolved(kept: Kept, next: Next<Asked, (Resolution, Routes), Error>) -> Step {
    match next {
        Next::Run { model, say, cmd } => {
            Next::Run { model: Model::Resolving { kept, asked: model }, say, cmd }
        }
        Next::Done(Ok((resolution, _))) => {
            let pins = with_stored_integrity(&kept.stored, resolution.pins());
            Next::Done(Ok(view(kept, Ok(pins))))
        }
        Next::Done(Err(error)) => Next::Done(Ok(view(kept, Err(error)))),
    }
}

/// `pins` with the integrity of `stored` wherever the version is the same.
fn with_stored_integrity(
    stored: &BTreeMap<PackageName, Pin>,
    pins: BTreeMap<PackageName, Pin>,
) -> BTreeMap<PackageName, Pin> {
    pins.into_iter()
        .map(|(name, pin)| {
            let kept = stored.get(&name).filter(|was| was.version == pin.version);
            (name, kept.cloned().unwrap_or(pin))
        })
        .collect()
}

/// Why the pins stay as they were: a warning, as the run did not fail.
#[derive(Debug, thiserror::Error)]
enum Unpruned {
    /// The roots could not be resolved.
    #[error("cannot prune the pins")]
    Failed(#[source] Error),
    /// An entry of the config file is broken; `sofi update` fails on it too.
    #[error("cannot prune the pins")]
    Entry(#[source] Problem),
}

impl Advice for Unpruned {
    fn help(&self) -> Option<Help> {
        Some(match self {
            Self::Failed(_) => Help::RunUpdate,
            Self::Entry(_) => Help::FixEntryThenUpdate,
        })
    }
}

/// The warnings of `error`: one per broken entry, else one.
fn unpruned(error: Error) -> Vec<Unpruned> {
    match error {
        Error::Problems(problems) => problems.into_iter().map(Unpruned::Entry).collect(),
        error @ (Error::LookUp { .. }
        | Error::Resolve(_)
        | Error::Npmrc(_)
        | Error::File(_)
        | Error::Library(_)
        | Error::NotCached { .. }
        | Error::Download { .. }
        | Error::LockEntry { .. }
        | Error::NoLock { .. }
        | Error::NoCache
        | Error::RegistryWithPath
        | Error::NoScope { .. }
        | Error::DependenciesNotATable
        | Error::ScriptWithCode { .. }
        | Error::ScriptWithOutput { .. }
        | Error::UnknownPackage { .. }
        | Error::TarballChanged { .. }
        | Error::Internal { .. }
        | Error::Missing { .. }
        | Error::LockSyntax { .. }
        | Error::Vendor { .. }
        | Error::VendorLibrary { .. }
        | Error::NotAVersion { .. }
        | Error::NotAnEntry { .. }) => vec![Unpruned::Failed(error)],
    }
}

/// The outcome: the config file with the pins that are still needed, a line
/// per pin dropped, and the note on the output file. When the pins could not
/// be pruned they stay, and it says why.
fn view(kept: Kept, pruned: Result<BTreeMap<PackageName, Pin>, Error>) -> Outcome<()> {
    let Kept { config, trimmed, stored, note } = kept;
    let (doc, lines) = match pruned {
        Ok(pins) => {
            let lines = project::pin_lines(&project::versions(&stored), &pins);
            (trimmed.with_pins(&pins), lines)
        }
        Err(error) => {
            let lines = unpruned(error).iter().flat_map(|warning| render::warn(warning)).collect();
            (trimmed, lines)
        }
    };
    Outcome {
        writes: vec![Write { path: config, text: doc.text() }],
        say: lines.into_iter().chain(note).collect(),
        done: (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::generate::report::Format;
    use crate::dependencies::{
        program::{
            feed,
            fixtures::{Fallible, ICONS, LIT, UI_KIT, packument, pin},
        },
        registry,
        types::RegistryUrl,
    };

    const KIT_ENTRY: &str =
        "\"@acme/ui-kit\" = { version = \"^1.0.0\", output = \"src/kit.rs\" }\n";
    const ICONS_ENTRY: &str =
        "\"@acme/icons\" = { version = \"^1.0.0\", output = \"src/icons.rs\" }\n";

    /// A config file with the `entries` and `pins`.
    fn config(entries: &str, pins: &[(&str, Pin)]) -> Fallible<String> {
        let pins = pins
            .iter()
            .map(|(name, pin)| Ok((PackageName::try_from(*name)?, pin.clone())))
            .collect::<Fallible<BTreeMap<_, _>>>()?;
        let text = format!("[dependencies]\n{entries}");
        Ok(ConfigDoc::parse(&PathBuf::from("sofi.toml"), &text)?.with_pins(&pins).text())
    }

    /// The pins the tests start from: the kit at 1.0.0, the icons at 1.0.0
    /// with the integrity of 1.2.0, and lit.
    fn pins() -> Fallible<[(&'static str, Pin); 3]> {
        let npmjs = RegistryUrl::npmjs();
        let (kit, icons, lit) = (
            packument(UI_KIT, "@acme/ui-kit", &npmjs)?,
            packument(ICONS, "@acme/icons", &npmjs)?,
            packument(LIT, "lit", &npmjs)?,
        );
        let icons_pin = Pin { integrity: pin(&icons, "1.2.0")?.integrity, ..pin(&icons, "1.0.0")? };
        Ok([
            ("@acme/ui-kit", pin(&kit, "1.0.0")?),
            ("@acme/icons", icons_pin),
            ("lit", pin(&lit, "3.0.0")?),
        ])
    }

    fn input(name: &str) -> Input {
        Input { name: name.to_owned(), config: "sofi.toml".into() }
    }

    fn read(text: &str) -> Msg {
        Msg::Read(Ok(Some(text.to_owned())))
    }

    fn routes() -> Msg {
        Msg::Npmrc(Ok(Routes::default()))
    }

    /// How a run ended: its outcome, or its error's text.
    type Ended = Result<Outcome<()>, String>;

    fn ended(next: Step) -> Fallible<Ended> {
        Ok(next.step().err().ok_or("still running")?.map_err(|error| error.to_string()))
    }

    /// The requests of removing the kit from a config file with both entries
    /// and the pins of [`pins`], when the registry answers with `answer` to
    /// the request for the icons, and how the run ended.
    fn removing_the_kit(answer: Msg) -> Fallible<(Vec<Cmd>, Ended)> {
        let entries = format!("{KIT_ENTRY}{ICONS_ENTRY}");
        let text = config(&entries, &pins()?)?;
        let (cmds, next) =
            feed::<Remove>(input("@acme/ui-kit"), vec![read(&text), routes(), answer]);
        Ok((cmds, ended(next)?))
    }

    fn icons() -> Fallible<Msg> {
        Ok(Msg::Packument(Ok(packument(ICONS, "@acme/icons", &RegistryUrl::npmjs())?)))
    }

    #[test]
    fn an_unknown_entry_lists_the_known_ones_and_asks_nothing_more() -> Fallible<()> {
        let entries = format!("{KIT_ENTRY}{ICONS_ENTRY}");
        let (cmds, next) =
            feed::<Remove>(input("lit"), vec![read(&config(&entries, &[])?), routes()]);
        assert_eq!(cmds, [Cmd::Read("sofi.toml".into())]);
        assert_eq!(
            failed(next)?,
            [
                "error: lit is not in [dependencies]",
                "  help: the entries are @acme/ui-kit, @acme/icons",
            ]
        );
        Ok(())
    }

    #[test]
    fn an_unknown_entry_of_an_empty_config_file_says_to_add_one() -> Fallible<()> {
        let (_, next) = feed::<Remove>(input("lit"), vec![read(&config("", &[])?)]);
        assert_eq!(
            failed(next)?,
            [
                "error: lit is not in [dependencies]",
                "  help: run sofi add <package> to add a library"
            ]
        );
        Ok(())
    }

    /// The lines of the error a run ended with.
    fn failed(next: Step) -> Fallible<Vec<String>> {
        let error = next.step().err().ok_or("still running")?.err().ok_or("no error")?;
        Ok(render::render(&error, Format::Text))
    }

    #[test]
    fn a_pin_keeps_its_stored_integrity_and_the_unneeded_pins_go() -> Fallible<()> {
        let (cmds, ended) = removing_the_kit(icons()?)?;
        assert_eq!(
            cmds,
            [
                Cmd::Read("sofi.toml".into()),
                Cmd::LoadNpmrc(".".into()),
                Cmd::Packument {
                    name: PackageName::try_from("@acme/icons")?,
                    registry: RegistryUrl::npmjs()
                },
            ]
        );
        assert_eq!(
            ended.map(|outcome| outcome.writes),
            Ok(vec![Write {
                path: "sofi.toml".into(),
                text: config(ICONS_ENTRY, &pins()?[1..2])?
            }])
        );
        Ok(())
    }

    #[test]
    fn the_dropped_pins_are_said_and_the_output_file_is_named() -> Fallible<()> {
        let (_, ended) = removing_the_kit(icons()?)?;
        assert_eq!(
            ended.map(|outcome| outcome.say),
            Ok(vec![
                "- @acme/ui-kit 1.0.0".to_owned(),
                "- lit 3.0.0".to_owned(),
                "src/kit.rs is no longer generated; delete it if unused".to_owned(),
            ])
        );
        Ok(())
    }

    /// An entry with both a `path` and a `version`.
    const BROKEN_ENTRY: &str = "kit = { path = \"p\", version = \"^1\", output = \"k.rs\" }\n";

    #[test]
    fn a_broken_entry_can_be_removed_and_the_rest_stays() -> Fallible<()> {
        let entries = format!("{BROKEN_ENTRY}{ICONS_ENTRY}");
        let text = config(&entries, &pins()?)?;
        let (_, next) = feed::<Remove>(input("kit"), vec![read(&text), routes(), icons()?]);
        assert_eq!(
            ended(next)?,
            Ok(Outcome {
                writes: vec![Write {
                    path: "sofi.toml".into(),
                    text: config(ICONS_ENTRY, &pins()?[1..2])?
                }],
                say: vec![
                    "- @acme/ui-kit 1.0.0".to_owned(),
                    "- lit 3.0.0".to_owned(),
                    "k.rs is no longer generated; delete it if unused".to_owned(),
                ],
                done: ()
            })
        );
        Ok(())
    }

    #[test]
    fn another_broken_entry_stays_and_the_hint_names_it() -> Fallible<()> {
        let entries = format!("{BROKEN_ENTRY}{ICONS_ENTRY}");
        let text = config(&entries, &pins()?)?;
        let (_, next) = feed::<Remove>(input("@acme/icons"), vec![read(&text)]);
        assert_eq!(
            ended(next)?,
            Ok(Outcome {
                writes: vec![Write {
                    path: "sofi.toml".into(),
                    text: config(BROKEN_ENTRY, &pins()?)?
                }],
                say: vec![
                    "warning: cannot prune the pins".to_owned(),
                    "  cause: cannot use the entry kit of sofi.toml".to_owned(),
                    "  cause: it has both path and version".to_owned(),
                    "  help: fix the entry, then run sofi update".to_owned(),
                    "src/icons.rs is no longer generated; delete it if unused".to_owned(),
                ],
                done: ()
            })
        );
        Ok(())
    }

    #[test]
    fn a_registry_that_fails_still_removes_the_entry_and_keeps_the_pins() -> Fallible<()> {
        let down = registry::Error::Timeout { host: "down".to_owned() };
        let (_, ended) = removing_the_kit(Msg::Packument(Err(down)))?;
        assert_eq!(
            ended,
            Ok(Outcome {
                writes: vec![Write {
                    path: "sofi.toml".into(),
                    text: config(ICONS_ENTRY, &pins()?)?
                }],
                say: vec![
                    "warning: cannot prune the pins".to_owned(),
                    "  cause: cannot look up @acme/icons".to_owned(),
                    "  cause: the registry down did not answer in time".to_owned(),
                    "  help: run sofi update".to_owned(),
                    "src/kit.rs is no longer generated; delete it if unused".to_owned(),
                ],
                done: ()
            })
        );
        Ok(())
    }
}
