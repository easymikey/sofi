//! The `Module::Path` to `Module::Specifier` transition, once the package's
//! `package.json` is known.

use serde_json::Value;

use super::{Element, Module, ModuleSpecifier};
use crate::packages::exports::{BROWSER, reverse_export};

/// `elements` with each module path turned into an import specifier: the
/// package `name`, the `customElements` directory and the module path, mapped
/// through `exports` when an entry matches; unchanged without a `name`.
pub(crate) fn with_specifiers(elements: Vec<Element>, package_json: &Value) -> Vec<Element> {
    let Some(name) = package_json.get("name").and_then(Value::as_str) else {
        return elements;
    };
    let dir = package_json
        .get("customElements")
        .and_then(Value::as_str)
        .and_then(|path| path.trim_start_matches("./").rsplit_once('/'))
        .map(|(dir, _)| dir);
    elements
        .into_iter()
        .map(|element| match specifier(&element.module, name, dir, package_json) {
            Some(module) => Element { module, ..element },
            None => element,
        })
        .collect()
}

/// The import specifier of `module` in the package `name` whose
/// `customElements` sits in `dir`; `None` when it is one already.
fn specifier(
    module: &Module,
    name: &str,
    dir: Option<&str>,
    package_json: &Value,
) -> Option<Module> {
    let Module::Path(module) = module else {
        return None;
    };
    let module = module.as_str().trim_start_matches("./");
    let path = dir.map(|dir| format!("{dir}/{module}")).unwrap_or_else(|| module.to_owned());
    let path = javascript_path(&path);
    let path = package_json
        .get("exports")
        .and_then(|exports| reverse_export(exports, &format!("./{path}"), BROWSER))
        .and_then(|subpath| Some(subpath.strip_prefix("./")?.to_owned()))
        .unwrap_or(path);
    Some(Module::Specifier(ModuleSpecifier::new(name, &path)))
}

/// `path` with a TypeScript source extension turned into the JavaScript the
/// build writes; declarations stay.
fn javascript_path(path: &str) -> String {
    [(".mts", ".mjs"), (".cts", ".cjs"), (".ts", ".js")]
        .iter()
        .filter(|_| !path.ends_with(".d.ts"))
        .find_map(|(from, to)| Some(format!("{}{to}", path.strip_suffix(from)?)))
        .unwrap_or_else(|| path.to_owned())
}
