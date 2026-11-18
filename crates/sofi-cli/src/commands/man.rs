//! `sofi man`: the man page of sofi or of one command.

use clap::{CommandFactory as _, error::ErrorKind};
use sofi_core::Cli;

/// The roff page of the command `name` (a name or an alias), or of `sofi` when
/// there is none.
pub(crate) fn page(name: Option<&str>) -> Result<Vec<u8>, clap::Error> {
    let mut top = Cli::command(); // mut: `build` takes `&mut self`
    // `build` names the subcommands `sofi-gen`, as the page title wants.
    top.build();
    let command = match name {
        None => top,
        Some(name) => match top.find_subcommand(name).cloned() {
            Some(command) => command,
            None => {
                return Err(top.error(ErrorKind::InvalidSubcommand, format!("no command `{name}`")));
            }
        },
    };
    let mut page = Vec::new(); // mut: clap_mangen writes through `&mut`
    clap_mangen::Man::new(command)
        .render(&mut page)
        .map_err(|error| clap::Error::raw(ErrorKind::Io, error))?;
    Ok(page)
}
