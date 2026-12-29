//! Selects the consumer's Maud API without invoking Cargo or resolving dependencies.

use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

use sofi_codegen::MaudVersion;
use toml::{Table, Value};

use crate::build::text_bytes;

pub(in crate::build::project) fn detect(
    root: &Path,
    watches: &mut BTreeSet<PathBuf>,
) -> io::Result<MaudVersion> {
    let compiled = MaudVersion::compiled();
    if compiled == MaudVersion::V028 {
        return Ok(compiled);
    }
    let manifest = read(root.join("Cargo.toml"), watches)?;
    let lock = read(root.join("Cargo.lock"), watches)?;
    let package = manifest.as_ref().and_then(|doc| doc.get("dependencies"));
    let local = manifest.as_ref().and_then(|doc| doc.get("workspace"));
    let parent = if manifest.is_some() && local.is_none() && lock.is_none() {
        workspace(root, watches)?
    } else {
        None
    };
    let workspace = local.or_else(|| parent.as_ref()?.0.get("workspace"));
    let shared = workspace.and_then(|table| table.get("dependencies"));
    let lock = lock.as_ref().or_else(|| parent.as_ref()?.1.as_ref());
    // At a virtual workspace root there is no package to select the inherited entries.
    let requirements = package.or_else(|| local?.get("dependencies"));
    let declared = requirements
        .and_then(Value::as_table)
        .into_iter()
        .flat_map(|table| table.iter())
        .filter_map(|(name, spec)| dependency(name, spec, shared));
    let resolved = lock.into_iter().flat_map(locked);
    Ok(declared.chain(resolved).reduce(prefer_027).unwrap_or(compiled))
}

fn workspace(
    root: &Path,
    watches: &mut BTreeSet<PathBuf>,
) -> io::Result<Option<(Table, Option<Table>)>> {
    let Some((dir, doc)) = root.ancestors().skip(1).find_map(workspace_manifest).transpose()?
    else {
        return Ok(None);
    };
    crate::record(watches, dir.join("Cargo.toml"));
    Ok(Some((doc, read(dir.join("Cargo.lock"), watches)?)))
}

fn workspace_manifest(dir: &Path) -> Option<io::Result<(&Path, Table)>> {
    parse(&dir.join("Cargo.toml"))
        .transpose()?
        .map(|doc| doc.contains_key("workspace").then_some((dir, doc)))
        .transpose()
}

fn read(path: PathBuf, watches: &mut BTreeSet<PathBuf>) -> io::Result<Option<Table>> {
    let doc = parse(&path)?;
    if doc.is_some() {
        crate::record(watches, path);
    }
    Ok(doc)
}

fn parse(path: &Path) -> io::Result<Option<Table>> {
    let bytes = match text_bytes(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    // Cargo metadata is only a hint. Keep watching malformed files for later repairs.
    let table = String::from_utf8(bytes).ok().and_then(|text| toml::from_str::<Table>(&text).ok());
    Ok(Some(table.unwrap_or_default()))
}

// Keep the compiled default for workspaces resolving both supported versions.
fn prefer_027(left: MaudVersion, right: MaudVersion) -> MaudVersion {
    if left == right { left } else { MaudVersion::V027 }
}

fn dependency(name: &str, spec: &Value, shared: Option<&Value>) -> Option<MaudVersion> {
    let spec = if spec.get("workspace").and_then(Value::as_bool) == Some(true) {
        shared?.get(name)?
    } else {
        spec
    };
    let package = spec.get("package").and_then(Value::as_str).unwrap_or(name);
    if package != "maud" {
        return None;
    }
    version(spec.as_str().or_else(|| spec.get("version")?.as_str())?)
}

fn locked(table: &Table) -> impl Iterator<Item = MaudVersion> {
    table
        .get("package")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_table)
        .filter(|pkg| pkg.get("name").and_then(Value::as_str) == Some("maud"))
        .filter_map(|pkg| version(pkg.get("version")?.as_str()?))
}

fn version(text: &str) -> Option<MaudVersion> {
    let requirement = text.trim().trim_start_matches(['=', '^', '~']).trim_start();
    let minor = requirement.strip_prefix("0.")?.split('.').next()?;
    match minor {
        "27" => Some(MaudVersion::V027),
        "28" => Some(MaudVersion::V028),
        _ => None,
    }
}
