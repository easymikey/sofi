//! Edit a scope route while keeping registry names and endpoint TLS settings.
use sofi_types::{package_name::PackageScope, registry_url::RegistryUrl};
use toml_edit::{Array, Item, TableLike, Value, value};

use crate::{
    config::{
        DEPENDENCIES, Error,
        edit::{REGISTRY, SettingsTable, registry_table, registry_tables, write_registry_url},
    },
    registries::TlsVerification,
};

pub(in crate::config::edit) fn set_scope(
    SettingsTable { table: settings, path }: SettingsTable<'_>,
    scope: &str,
    url: &RegistryUrl,
    tls: TlsVerification,
) -> Result<(), Error> {
    let scope = scope.parse::<PackageScope>().map_err(|_| Error::InvalidPackageScope)?;
    let scope = scope.as_str();
    if let Some(dependencies) = settings.get_mut(DEPENDENCIES).and_then(Item::as_table_like_mut) {
        dependencies
            .iter_mut()
            .filter(|(name, _)| name.get().split_once('/').is_some_and(|(s, _)| s == scope))
            .filter_map(|(_, item)| item.as_table_like_mut())
            .try_for_each(|entry| update_dependency_route(entry, url))?;
    }
    let entries = registry_tables(settings, path)?;
    let destination = entries
        .iter_mut()
        .filter_map(|(name, item)| Some((name, keep_or_remove(item, scope, url)?)))
        .min_by_key(|(_, item)| !contains_scope(item, scope))
        .map(|(name, _)| name.get().to_owned())
        .unwrap_or_else(|| available_name(entries, scope));
    let table = registry_table(entries, &destination, path)?;
    table.entry("url").or_insert_with(|| value(url.as_str()));
    let scopes = table.entry("scopes").or_insert_with(|| value(Array::new()));
    if let Some(scopes) = scopes.as_array_mut()
        && !scopes.iter().any(|entry| entry.as_str() == Some(scope))
    {
        append_scope(scopes, scope);
    }
    if tls == TlsVerification::Relaxed {
        entries
            .iter_mut()
            .filter(|(_, item)| uses_endpoint(item, url))
            .filter_map(|(_, item)| item.as_table_like_mut())
            .for_each(disable_verification);
    }
    Ok(())
}

/// Keep existing explicit routes, including their formatting and comments.
fn update_dependency_route(table: &mut dyn TableLike, url: &RegistryUrl) -> Result<(), Error> {
    let Some(written) = table.get(REGISTRY) else { return Ok(()) };
    let written = written.as_str().ok_or(Error::NotAString { key: REGISTRY })?;
    if RegistryUrl::try_from(written).map_err(Error::RegistryUrl)? != *url {
        write_registry_url(table, url)?;
    }
    Ok(())
}

fn uses_endpoint(item: &Item, url: &RegistryUrl) -> bool {
    item.get("url")
        .and_then(Item::as_str)
        .and_then(|written| RegistryUrl::try_from(written).ok())
        .as_ref()
        == Some(url)
}

// Keep aliases of this endpoint as candidates and remove competing routes.
fn keep_or_remove<'a>(item: &'a mut Item, scope: &str, url: &RegistryUrl) -> Option<&'a Item> {
    if uses_endpoint(item, url) {
        return Some(item);
    }
    if let Some(scopes) = item.get_mut("scopes").and_then(Item::as_array_mut) {
        remove_scope(scopes, scope);
    }
    None
}

fn contains_scope(item: &Item, scope: &str) -> bool {
    item.get("scopes")
        .and_then(Item::as_array)
        .is_some_and(|scopes| scopes.iter().any(|entry| entry.as_str() == Some(scope)))
}

// toml_edit stores a comment after a comma on the following value or the array's
// closing bracket. Remove the scope's line and keep the text above and below it.
fn remove_scope(scopes: &mut Array, scope: &str) {
    // Transfer comments across a whole run before compacting the array once.
    let mut entries = scopes.iter_mut();
    let Some(first) = entries.find(|v| v.as_str() == Some(scope)) else { return };
    let mut pending = Some(RemovedLine::new(first, None));
    for value in entries {
        pending = transfer_comments(pending, value, scope);
    }
    if let Some(line) = pending {
        let gap = remaining_lines(line, scopes.trailing().as_str().unwrap_or(""));
        scopes.set_trailing(gap.into_text());
    }
    scopes.retain(|entry| entry.as_str() != Some(scope));
}

fn transfer_comments(
    pending: Option<RemovedLine>,
    value: &mut Value,
    scope: &str,
) -> Option<RemovedLine> {
    let gap = pending.map(|line| remaining_lines(line, prefix(value)));
    if value.as_str() == Some(scope) {
        return Some(RemovedLine::new(value, gap));
    }
    if let Some(gap) = gap {
        value.decor_mut().set_prefix(gap.into_text());
    }
    None
}

fn prefix(value: &Value) -> &str {
    value.decor().prefix().and_then(toml_edit::RawString::as_str).unwrap_or("")
}

struct RemovedLine {
    before: Gap,
    suffix: String,
}

impl RemovedLine {
    fn new(value: &Value, gap: Option<Gap>) -> Self {
        let suffix = value.decor().suffix().and_then(toml_edit::RawString::as_str).unwrap_or("");
        Self { before: gap.unwrap_or_else(|| Gap::new(prefix(value))), suffix: suffix.to_owned() }
    }
}

// Keep complete lines separate so a run of duplicates never rescans them.
struct Gap {
    lines: String,
    tail: String,
}

impl Gap {
    fn new(text: &str) -> Self {
        match text.rsplit_once('\n') {
            Some((lines, tail)) => Self { lines: format!("{lines}\n"), tail: tail.to_owned() },
            None => Self { lines: String::new(), tail: text.to_owned() },
        }
    }

    fn into_text(self) -> String {
        [self.lines, self.tail].into_iter().collect()
    }
}

fn remaining_lines(RemovedLine { before, suffix }: RemovedLine, following: &str) -> Gap {
    let after = format!("{suffix}{following}");
    let below = match after.split_once('\n') {
        None if before.lines.is_empty() => return Gap { lines: before.lines, tail: after },
        None => return before,
        Some((_, below)) => below,
    };
    let above = if before.lines.is_empty() { "\n".to_owned() } else { before.lines };
    let Gap { lines, tail } = Gap::new(below);
    Gap { lines: [above, lines].into_iter().collect(), tail }
}

fn append_scope(scopes: &mut Array, scope: &str) {
    let comma = scopes.trailing_comma();
    let last = scopes.iter().last();
    let gap = if comma {
        scopes.trailing().as_str()
    } else {
        last.and_then(|v| v.decor().suffix()?.as_str())
    };
    let Some((comment, closing)) = gap.and_then(|gap| gap.split_once('\n')) else {
        scopes.push(scope);
        return;
    };
    let indent =
        last.and_then(|v| prefix(v).rsplit_once('\n')).map(|(_, indent)| indent).unwrap_or("");
    let mut entry = Value::from(scope); // mut: keep the previous item's comment on its own line.
    entry.decor_mut().set_prefix(format!("{comment}\n{indent}"));
    let closing = format!("\n{closing}");
    if comma {
        scopes.set_trailing(closing);
    } else if let Some(previous) = scopes.iter_mut().last() {
        previous.decor_mut().set_suffix("");
        entry.decor_mut().set_suffix(closing);
    }
    scopes.push_formatted(entry);
}

fn available_name(entries: &dyn TableLike, scope: &str) -> String {
    let base = scope.trim_start_matches('@');
    if !entries.contains_key(base) {
        return base.to_owned();
    }
    let suffix = (2..=entries.len())
        .find(|i| !entries.contains_key(&format!("{base}-{i}")))
        .unwrap_or_else(|| entries.len() + 1);
    format!("{base}-{suffix}")
}

fn disable_verification(table: &mut dyn TableLike) {
    let tls = table.entry("strict-ssl").or_insert_with(|| value(false));
    if let Some(old) = tls.as_value_mut().filter(|old| old.as_bool() == Some(true)) {
        let mut disabled = Value::from(false); // mut: retain the user's comment on the setting.
        *disabled.decor_mut() = old.decor().clone();
        *old = disabled;
    }
}
