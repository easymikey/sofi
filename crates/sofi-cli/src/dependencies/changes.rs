//! Summarize selected upgrades from metadata, then compare cached manifests on a real update.

use std::{
    collections::BTreeSet,
    io::{self, Write},
    process::ExitCode,
};

use sofi::{Cache, GeneratedModule, maud::Elements};
use sofi_core::{
    config::{ConfigEntries, Dependency},
    package_name::PackageName,
    pin::{Pin, PinDiff, Pins},
    resolve::Packuments,
};

use crate::{dependencies::read_package, error::Error};

pub(crate) fn preview(
    stdout: &mut impl Write,
    pins: (&Pins, &Pins),
    metadata: &Packuments,
    selected: &BTreeSet<PackageName>,
) -> Result<ExitCode, Error> {
    let (old, new) = pins;
    let mut outdated = false;
    let visible = new.iter().filter(|(name, pin)| {
        selected.is_empty() || selected.contains(*name) || old.get(*name) != Some(*pin)
    });
    for (name, pin) in visible {
        outdated |= preview_pin(stdout, name, (old.get(name), pin), metadata)?;
    }
    for change in old.diff(new).filter(PinDiff::is_removed) {
        writeln!(stdout, "{change}")?;
        outdated = true;
    }
    if outdated {
        return Ok(ExitCode::from(1));
    }
    writeln!(stdout, "up to date")?;
    Ok(ExitCode::SUCCESS)
}

fn preview_pin(
    stdout: &mut impl Write,
    name: &PackageName,
    pins: (Option<&Pin>, &Pin),
    metadata: &Packuments,
) -> Result<bool, Error> {
    let (current, pin) = pins;
    if current.is_some_and(|p| p.version == pin.version && p.integrity != pin.integrity) {
        writeln!(stdout, "{name} {} (tarball changed)", pin.version)?;
    } else if current != Some(pin) {
        let before = current.map(|p| p.version.to_string()).unwrap_or_else(|| "unlocked".into());
        writeln!(stdout, "{name} {before} -> {} (within range)", pin.version)?;
    }
    if let Some(latest) = metadata.latest_available(name)
        && latest > &pin.version
    {
        writeln!(stdout, "{name} {} -> {latest} (beyond range)", pin.version)?;
        return Ok(true);
    }
    Ok(current != Some(pin))
}

pub(crate) fn report(
    stdout: &mut impl Write,
    changes: &[PinDiff],
    settings: &ConfigEntries,
    cache: Option<&Cache>,
) -> Result<(), Error> {
    changes.iter().try_for_each(|change| report_change(stdout, change, settings, cache))
}

fn report_change(
    stdout: &mut impl Write,
    change: &PinDiff,
    settings: &ConfigEntries,
    cache: Option<&Cache>,
) -> Result<(), Error> {
    writeln!(stdout, "{change}")?;
    let Some((name, from, to)) = change.updated() else { return Ok(()) };
    let (Some(cache), Some(dep)) = (cache, settings.dependencies.get(name)) else { return Ok(()) };
    if !cache.package(&from.integrity).exists() {
        writeln!(
            io::stderr(),
            "warning[SOFI0109]: cannot compare elements: {name}@{} is not in the cache",
            from.version
        )?;
        return Ok(());
    }
    compare(stdout, dep, cache, (from, to))
}

fn compare(
    stdout: &mut impl Write,
    dep: &Dependency,
    cache: &Cache,
    pins: (&Pin, &Pin),
) -> Result<(), Error> {
    let old = generate(dep, cache, pins.0);
    let new = generate(dep, cache, pins.1);
    let (Ok(before), Ok(after)) = (old, new) else {
        writeln!(io::stderr(), "warning: cannot compare cached element manifests")?;
        return Ok(());
    };
    for diff in sofi::diff::diff(before.as_ref(), after.as_ref()) {
        writeln!(stdout, "  {diff}")?;
    }
    Ok(())
}

fn generate(dep: &Dependency, cache: &Cache, pin: &Pin) -> Result<Option<GeneratedModule>, Error> {
    let dir = cache.package(&pin.integrity);
    let package = read_package(&dir.path().join("package.json"))?;
    let Some(target) = package.custom_elements_target() else { return Ok(None) };
    let path = target.join_under(dir.path());
    if sofi::cli_files::link_under(dir.path(), &path)
        .map_err(crate::shell::commit::at(&path))?
        .is_some()
    {
        return Err(Error::Invalid("unexpected symlink in a cached manifest"));
    }
    let opts = &dep.options;
    let selected = Elements::new(path)
        .only(opts.only.iter().cloned())
        .except(opts.except.iter().cloned())
        .cache(Some(cache.clone()));
    let elements = opts.types.iter().fold(selected, Elements::types);
    match elements.generate() {
        Ok(module) => Ok(Some(module)),
        Err(errors)
            if errors.iter().all(|e| {
                matches!(e, sofi::Error::NothingSelected { .. } | sofi::Error::NoElements { .. })
            }) =>
        {
            Ok(None)
        }
        Err(_) => Err(Error::Invalid("cannot read the cached element manifest")),
    }
}
