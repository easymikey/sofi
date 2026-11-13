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
use crate::dependencies::{
    config_file::Pin,
    npmrc::Npmrc,
    resolve::{self, Ask, Requester, Resolution},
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

/// Resolves `asked` with each package of `held` kept at its pinned version,
/// unless the tree no longer needs the package.
pub(crate) fn resolve_held(
    asked: &[(String, Ask)],
    held: &BTreeMap<String, String>,
    npmrc: &Npmrc,
) -> Result<Resolution, Error> {
    let source = |package: &str| npmrc.packument(package);
    let needed = resolve::resolve(asked, &source)?;
    let exact: Vec<(String, Ask)> = held
        .iter()
        .filter(|(name, _)| needed.pins.contains_key(*name))
        .map(|(name, version)| add::root(name, &format!("={version}"), Requester::Root))
        .collect();
    Ok(resolve::resolve(&[asked, &exact].concat(), &source)?)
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

/// The names in `names` and every package of the trees their roots ask for.
fn unlocked(
    asked: &[(String, Ask)],
    names: &[String],
    npmrc: &Npmrc,
) -> Result<BTreeSet<String>, Error> {
    let wanted: Vec<(String, Ask)> =
        asked.iter().filter(|(root, _)| names.contains(root)).cloned().collect();
    Ok(resolve::resolve(&wanted, &|package| npmrc.packument(package))?
        .pins
        .into_keys()
        .chain(names.iter().cloned())
        .collect())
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
    let held: BTreeMap<String, String> = if args.names.is_empty() {
        BTreeMap::new()
    } else {
        let free = unlocked(&asked, &args.names, &npmrc)?;
        old.iter()
            .filter(|(name, _)| !free.contains(*name))
            .map(|(name, version)| (name.clone(), version.clone()))
            .collect()
    };
    // The old pins' integrity, so the element diff reads only verified packages.
    let old_pins = fetch::inputs(&args.config).map(|(_, pins)| pins).unwrap_or_default();
    let pins = add::pins_of(&resolve_held(&asked, &held, &npmrc)?);
    let accepted = add::tarball_changes(&add::pins_in(&doc), &pins, args.accept_tarball_change)?;
    let cache = fetch::cache_dir(args.cache.as_ref())?;
    fetch::fetch_pins(&pins, &cache, &npmrc, out)?;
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
