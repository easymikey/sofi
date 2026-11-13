//! `sofi update`: pins moved to the newest versions their ranges allow,
//! without rewriting a range.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::{Path, PathBuf},
};

use super::{
    add::{self, Error},
    diff, fetch,
};
use crate::{
    dependencies::{
        config_file::Pin,
        npmrc::Npmrc,
        resolve::{self, Pins},
        types::PackageName,
    },
    shell,
};

/// Moves the pins of the named packages and their dependencies (all pins when
/// none is named) to the newest versions the ranges of `[dependencies]` allow.
#[derive(Debug, clap::Args)]
pub(crate) struct Update {
    /// The packages to update; none updates every pin.
    pub(crate) names: Vec<String>,
    /// The config file to write.
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub(crate) config: PathBuf,
    /// Pins the new integrity of a pinned version whose tarball the registry
    /// changed, instead of stopping.
    #[arg(long)]
    pub(crate) accept_tarball_change: bool,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub(crate) cache: Option<PathBuf>,
}

/// One line per pin of `new` that `old` lacks (`+`) or holds at another version
/// (`~`), and per pin of `old` that `new` lacks (`-`).
pub(crate) fn pin_lines(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, Pin>,
) -> Vec<String> {
    add::changes(old, new)
        .into_iter()
        .chain(
            old.iter()
                .filter(|(name, _)| !new.contains_key(*name))
                .map(|(name, version)| format!("- {name} {version}")),
        )
        .collect()
}

/// The pins to prefer: every pin of `pins` when `names` is empty, else
/// those outside the trees `names` reach through `pins`.
fn held(names: &[String], pins: Pins, npmrc: &Npmrc) -> Result<Pins, Error> {
    if names.is_empty() {
        return Ok(Pins::new());
    }
    let names: BTreeSet<PackageName> =
        names.iter().filter_map(|name| PackageName::parse(name).ok()).collect();
    let free = shell::settle(npmrc, &|known| resolve::tree_of(&names, &pins, known))?;
    Ok(pins.into_iter().filter(|(name, _)| !free.contains(name)).collect())
}

/// The custom-elements.json of the cached package `name` at `version`.
fn manifest(cache: &Path, name: &str, Pin { version, integrity }: &Pin) -> Result<PathBuf, String> {
    let library = sofi_core::package_dir(cache, name, version)
        .filter(|library| sofi_core::is_verified(library, integrity))
        .ok_or_else(|| format!("{name}@{version} is not in the cache; run `sofi fetch`"))?;
    let text = std::fs::read_to_string(library.join("package.json"))
        .map_err(|error| format!("{name}@{version}: {error}"))?;
    crate::dependencies::package_field(Some(&text), &["customElements"])
        .and_then(|field| sofi_core::package_file(&library, &field))
        .ok_or_else(|| format!("{name}@{version} has no customElements"))
}

/// The lines `sofi diff` prints for the dependencies whose own version moved
/// from `old` to `new`.
fn element_lines(
    cache: &Path,
    dependencies: &[String],
    old: &BTreeMap<String, Pin>,
    new: &BTreeMap<String, Pin>,
) -> Vec<String> {
    dependencies
        .iter()
        .filter_map(|name| Some((name, old.get(name)?, new.get(name)?)))
        .filter(|(_, was, now)| was.version != now.version)
        .flat_map(|(name, was, now)| {
            manifest(cache, name, was)
                .and_then(|before| Ok((before, manifest(cache, name, now)?)))
                .and_then(|(before, after)| diff::changed_elements(&before, &after, cache))
                .map_or_else(
                    |why| vec![format!("{name}: elements not compared: {why}")],
                    |changes| changes.iter().map(diff::change_text).collect(),
                )
        })
        .collect()
}

/// Runs `sofi update`: re-resolves ignoring the pins of the named packages
/// and their trees, fetches what is new, writes the pins, and prints a line
/// per pin that moved and the element changes of the dependencies that did.
pub(crate) fn update(args: &Update, out: &mut impl Write) -> Result<(), Error> {
    let dir = add::config_dir(&args.config);
    let doc = add::read_doc(&args.config)?;
    let old = add::old_pins(&doc);
    let dependencies = add::dependency_names(&doc);
    args.names
        .iter()
        .find(|name| !old.contains_key(*name) && !dependencies.contains(name))
        .map_or(Ok(()), |name| Err(Error::UnknownPackage(name.clone())))?;
    let asked = add::roots(&doc, dir)?;
    let npmrc = add::load_npmrc(dir)?;
    let prefer = held(&args.names, add::preferred(&old), &npmrc)?;
    // The old pins' integrity, so the element diff reads only verified packages.
    let old_pins = fetch::inputs(&args.config).map(|(_, pins)| pins).unwrap_or_default();
    let resolution = shell::settle(&npmrc, &|known| resolve::resolve(&asked, &prefer, known))?;
    let pins = add::pins_of(&resolution);
    let accepted = add::tarball_changes(&add::pins_in(&doc), &pins, args.accept_tarball_change)?;
    let cache = fetch::cache_dir(args.cache.as_ref())?;
    fetch::fetch_pins(&pins, dir, &cache, out)?;
    let lines: Vec<String> = pin_lines(&old, &pins).into_iter().chain(accepted).collect();
    let said = if lines.is_empty() {
        vec!["everything is current".to_owned()]
    } else {
        add::write_file(&args.config, &add::with_pins(doc, &pins).to_string())?;
        lines.into_iter().chain(element_lines(&cache, &dependencies, &old_pins, &pins)).collect()
    };
    // A closed stream only loses the notes, not the run.
    drop(said.iter().try_for_each(|line| writeln!(out, "{line}")));
    Ok(())
}
