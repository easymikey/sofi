//! Registry routing for scoped packages.

use core::{iter, mem};
use std::path::Path;

use sofi_types::{package_name::PackageScope, registry_url::RegistryUrl};
use toml::{Table, Value};

use crate::config::{
    DEPENDENCIES, Error,
    edit::{REGISTRY, child_table},
};

/// Get or create the registry tables under the selected Sofi settings.
fn registry_tables<'a>(settings: &'a mut Table, path: &Path) -> Result<&'a mut Table, Error> {
    child_table(settings, "registries")
        .ok_or_else(|| Error::SettingNotATable { path: path.to_owned(), key: "registries" })
}

pub(in crate::config::edit) fn write_registry_url(
    table: &mut Table,
    url: &RegistryUrl,
) -> Result<(), Error> {
    let Some(item) = table.get_mut(REGISTRY) else {
        drop(table.insert(REGISTRY.to_owned(), Value::String(url.as_str().to_owned())));
        return Ok(());
    };
    if !item.is_str() {
        return Err(Error::NotAString { key: REGISTRY });
    }
    *item = Value::String(url.as_str().to_owned());
    Ok(())
}

fn registry_table<'a>(
    entries: &'a mut Table,
    name: &str,
    path: &Path,
) -> Result<&'a mut Table, Error> {
    child_table(entries, name)
        .ok_or_else(|| Error::SettingNotATable { path: path.to_owned(), key: "registries" })
}

pub(in crate::config::edit) fn set_scope(
    settings: &mut Table,
    path: &Path,
    scope: &str,
    url: &RegistryUrl,
) -> Result<(), Error> {
    let scope = scope.parse::<PackageScope>().map_err(|_| Error::InvalidPackageScope)?;
    let scope = scope.as_str();
    if let Some(dependencies) = settings.get_mut(DEPENDENCIES).and_then(Value::as_table_mut) {
        dependencies
            .iter_mut()
            .filter(|(name, _)| name.split_once('/').is_some_and(|(s, _)| s == scope))
            .filter_map(|(_, item)| item.as_table_mut())
            .try_for_each(|entry| update_dependency_route(entry, url))?;
    }
    let entries = registry_tables(settings, path)?;
    // Prefer a matching route, then the first alias of the endpoint.
    let destination = entries
        .iter_mut()
        .filter_map(|(name, item)| {
            let alias = route_scope(item, scope, url)?;
            Some((name, alias))
        })
        .min_by_key(|(_, alias)| *alias)
        .map(|(name, _)| name.clone())
        .unwrap_or_else(|| available_name(entries, scope));
    let table = registry_table(entries, &destination, path)?;
    table.entry("url").or_insert_with(|| Value::String(url.as_str().to_owned()));
    let scopes = table.entry("scopes").or_insert_with(|| Value::Array(Vec::new()));
    let Some(scopes) = scopes.as_array_mut() else {
        return Err(Error::InvalidScopes { path: path.to_owned(), name: destination });
    };
    if !scopes.iter().any(|entry| entry.as_str() == Some(scope)) {
        *scopes = mem::take(scopes)
            .into_iter()
            .chain(iter::once(Value::String(scope.to_owned())))
            .collect();
    }
    Ok(())
}

/// Keep existing explicit routes.
fn update_dependency_route(table: &mut Table, url: &RegistryUrl) -> Result<(), Error> {
    let Some(written) = table.get(REGISTRY) else { return Ok(()) };
    let written = written.as_str().ok_or(Error::NotAString { key: REGISTRY })?;
    if RegistryUrl::try_from(written).map_err(Error::RegistryUrl)? != *url {
        write_registry_url(table, url)?;
    }
    Ok(())
}

fn route_scope(item: &mut Value, scope: &str, url: &RegistryUrl) -> Option<bool> {
    let table = item.as_table_mut()?;
    let endpoint =
        table.get("url")?.as_str().and_then(|written| RegistryUrl::try_from(written).ok());
    if endpoint.as_ref() != Some(url) {
        let scopes = table.get_mut("scopes")?.as_array_mut()?;
        scopes.retain(|entry| entry.as_str() != Some(scope));
        return None;
    }
    let routed = table
        .get("scopes")
        .and_then(Value::as_array)
        .is_some_and(|values| values.iter().any(|v| v.as_str() == Some(scope)));
    Some(!routed)
}

fn available_name(entries: &Table, scope: &str) -> String {
    let base = scope.trim_start_matches('@');
    if !entries.contains_key(base) {
        return base.to_owned();
    }
    let suffix = (2..=entries.len())
        .find(|i| !entries.contains_key(&format!("{base}-{i}")))
        .unwrap_or_else(|| entries.len() + 1);
    format!("{base}-{suffix}")
}
