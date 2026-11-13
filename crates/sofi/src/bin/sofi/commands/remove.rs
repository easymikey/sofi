//! `sofi remove`: a dependency out of `sofi.toml`, and the pins nothing needs
//! any more, without touching the rest of the file.

use std::{collections::BTreeMap, io::Write, path::PathBuf};

use toml_edit::{DocumentMut, Item};

use super::{
    add::{self, Error},
    update,
};
use crate::{
    dependencies::{config_file::Pin, resolve},
    shell,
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

/// `pins` with the integrity of `stored` wherever the version is the same.
fn with_stored_integrity(
    stored: &BTreeMap<String, Pin>,
    pins: BTreeMap<String, Pin>,
) -> BTreeMap<String, Pin> {
    pins.into_iter()
        .map(|(name, pin)| {
            let kept = stored.get(&name).filter(|was| was.version == pin.version);
            (name, kept.cloned().unwrap_or(pin))
        })
        .collect()
}

/// Runs `sofi remove`: deletes the entry, resolves the roots that remain with
/// the pins held, writes the pins that are still needed, and prints a line per
/// pin dropped. A pin keeps its stored integrity, since nothing is fetched.
/// When the registry cannot answer, the pins stay as they are, and said. The
/// generated output file is left alone, and said.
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
    let stored = add::pins_in(&doc);
    let old = add::old_pins(&doc);
    let trimmed = without_dependency(doc, &args.name)?;
    let prefer = add::preferred(&old);
    let pruned = add::roots(&trimmed, dir)
        .and_then(|asked| {
            let npmrc = add::load_npmrc(dir)?;
            shell::settle(&npmrc, &|known| resolve::resolve(&asked, &prefer, known))
        })
        .map(|resolution| with_stored_integrity(&stored, add::pins_of(&resolution)));
    let (written, said) = match pruned {
        Ok(pins) => (add::with_pins(trimmed, &pins), update::pin_lines(&old, &pins)),
        Err(error) => (trimmed, vec![format!("pins not pruned: {error}; run sofi update")]),
    };
    add::write_file(&args.config, &written.to_string())?;
    // A closed stream only loses the notes, not the run.
    drop(said.into_iter().chain(output).try_for_each(|line| writeln!(out, "{line}")));
    Ok(())
}
