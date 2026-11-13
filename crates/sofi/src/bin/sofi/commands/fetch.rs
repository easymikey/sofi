//! `sofi fetch`: the packages of `[pins]`, or those a library's
//! package-lock.json names for a manifest given as a flag, into the cache that
//! `sofi gen` reads types from; `add`, `update` and `init` fetch through it.

use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
};

// Kept until the shim removal, so update, add and vendor still compile.
pub(crate) use crate::{dependencies::program::Error, shell::cache_dir};
use crate::{
    dependencies::{
        config_file::{self, Pin},
        fetch::{self as installs, Input, Label, Model},
        program::{Msg, Next, Outcome, Program},
    },
    shell::{self, Shell},
};

#[derive(Debug, clap::Args)]
pub(crate) struct Fetch {
    /// The library's custom-elements.json; its package-lock.json is the
    /// nearest one above it. Default: the `[pins]` of the config file.
    #[arg(long)]
    manifest: Option<PathBuf>,
    /// The config file read when there is no `--manifest`.
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    cache: Option<PathBuf>,
}

/// Runs `sofi fetch` with the `.npmrc` beside the lock, or beside the config
/// file, as `sofi add` writes it.
pub(crate) fn fetch(args: &Fetch, out: &mut impl Write) -> Result<(), Error> {
    let shell = Shell::new(cache_dir(args.cache.as_ref())?);
    let input = args.manifest.clone().map_or_else(
        || Input::Pins { config: args.config.clone() },
        |manifest| Input::Lock { manifest },
    );
    shell::run::<installs::Fetch>(input, &shell, out)
}

/// The library directories of the path dependencies and the pins of the
/// config file.
pub(crate) fn inputs(config_path: &Path) -> Result<config_file::FetchInputs, Error> {
    let text =
        std::fs::read_to_string(config_path).map_err(|error| Error::config(config_path, &error))?;
    config_file::fetch_inputs(config_path, &text).map_err(Error::Problems)
}

/// Installs the packages of `pins` into the cache `cache`, with the `.npmrc`
/// of `dir`, one line per package fetched and a summary.
pub(crate) fn fetch_pins(
    pins: &BTreeMap<String, Pin>,
    dir: &Path,
    cache: &Path,
    out: &mut impl Write,
) -> Result<(), Error> {
    shell::run::<Pinned>((dir.to_owned(), pins.clone()), &Shell::new(cache.to_owned()), out)
}

/// The installs of `sofi fetch` from pins already in hand.
// shortcut: add and update install through this until they run as programs.
struct Pinned;

impl Program for Pinned {
    type Input = (PathBuf, BTreeMap<String, Pin>);
    type Model = Model;
    type Done = ();
    type Error = Error;

    fn init((dir, pins): Self::Input) -> Next<Model, Outcome<()>, Error> {
        match installs::pinned(&pins) {
            Ok(todo) => installs::loading(Label::Pins, dir, todo),
            Err(error) => Next::Done(Err(error)),
        }
    }

    fn update(model: Model, msg: Msg) -> Next<Model, Outcome<()>, Error> {
        installs::Fetch::update(model, msg)
    }
}
