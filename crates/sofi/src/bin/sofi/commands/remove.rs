//! `sofi remove`: a dependency out of `sofi.toml`, and the pins nothing needs
//! any more, without touching the rest of the file.

use std::{io::Write, path::PathBuf};

use toml_edit::{DocumentMut, Item};

use super::{
    add::{self, Error},
    update,
};

/// Deletes a `[dependencies]` entry and the pins its tree no longer needs.
#[derive(Debug, clap::Args)]
pub(crate) struct Remove {
    /// The dependency, as `[dependencies]` names it.
    pub(crate) name: String,
    /// The config file to write.
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub(crate) config: PathBuf,
}

/// `doc` without the entry `name`.
fn without_dependency(mut doc: DocumentMut, name: &str) -> Result<DocumentMut, Error> {
    let table = doc
        .get_mut("dependencies")
        .and_then(Item::as_table_like_mut)
        .ok_or(Error::NotATable("dependencies"))?;
    drop(table.remove(name));
    Ok(doc)
}

/// Runs `sofi remove`: deletes the entry, resolves the roots that remain with
/// the pins held, writes the pins that are still needed, and prints a line per
/// pin dropped. The generated output file is left alone, and said.
pub(crate) fn remove(args: &Remove, out: &mut impl Write) -> Result<(), Error> {
    let dir = add::config_dir(&args.config);
    let doc = add::read_doc(&args.config)?;
    let names = add::dependency_names(&doc);
    if !names.contains(&args.name) {
        return Err(Error::UnknownDependency {
            name: args.name.clone(),
            known: Some(names.join(", "))
                .filter(|known| !known.is_empty())
                .unwrap_or_else(|| "nothing".to_owned()),
        });
    }
    let output = doc
        .get("dependencies")
        .and_then(Item::as_table_like)
        .and_then(|table| table.get(&args.name))
        .and_then(Item::as_table_like)
        .and_then(|entry| entry.get("output")?.as_str())
        .map(|output| format!("{output} is no longer generated; delete it if unused"));
    let old = add::old_pins(&doc);
    let trimmed = without_dependency(doc, &args.name)?;
    let asked = add::roots(&trimmed, dir)?;
    let npmrc = add::load_npmrc(dir)?;
    let pins = add::pins_of(&update::resolve_held(&asked, &old, &npmrc)?);
    std::fs::write(&args.config, add::with_pins(trimmed, &pins).to_string())
        .map_err(|error| add::config_error(&args.config, &error))?;
    // A closed stream only loses the notes, not the run.
    drop(
        update::pin_lines(&old, &pins)
            .into_iter()
            .chain(output)
            .try_for_each(|line| writeln!(out, "{line}")),
    );
    Ok(())
}
