//! Module specifier resolution from `package.json`.

use sofi_codegen::ir::{Element, Module, ModuleSpecifier};
use sofi_types::{
    exports::{BROWSER, ExportNode, reverse_export},
    package_json::PackageJson,
};

/// `elements` with each module path turned into an import specifier: the
/// package `name`, the `customElements` directory and the module path, mapped
/// through `exports` when an entry matches; unchanged without a `name`.
pub(crate) fn with_specifiers(elements: Vec<Element>, package_json: &PackageJson) -> Vec<Element> {
    let Some(name) = &package_json.name else {
        return elements;
    };
    let dir = package_json
        .custom_elements
        .as_deref()
        .and_then(|path| path.trim_start_matches("./").rsplit_once('/'))
        .map(|(dir, _)| dir);
    elements
        .into_iter()
        .map(|element| {
            match specifier(&element.module, name.as_str(), dir, package_json.exports.as_ref()) {
                Some(module) => Element { module, ..element },
                None => element,
            }
        })
        .collect()
}

/// The import specifier of `module` in the package `name` whose
/// `customElements` sits in `dir`; `None` when it is one already.
fn specifier(
    module: &Module,
    name: &str,
    dir: Option<&str>,
    exports: Option<&ExportNode>,
) -> Option<Module> {
    let Module::Path(module) = module else {
        return None;
    };
    let module = module.as_str().trim_start_matches("./");
    let path = prefixed_path(module, dir);
    let path = javascript_path(&path);
    let export = exports.and_then(|exports| reverse_export(exports, &format!("./{path}"), BROWSER));
    let specifier = match export.as_deref() {
        Some(".") => ModuleSpecifier::root(name),
        Some(subpath) => ModuleSpecifier::new(name, subpath.strip_prefix("./")?),
        None => ModuleSpecifier::new(name, &path),
    };
    Some(Module::Specifier(specifier))
}

/// `module` under `dir` unless `module` already equals `dir` or starts with
/// `{dir}/`.
fn prefixed_path(module: &str, dir: Option<&str>) -> String {
    match dir {
        Some(dir)
            if module != dir
                && !module.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/')) =>
        {
            format!("{dir}/{module}")
        }
        _ => module.to_owned(),
    }
}

/// `path` with a TypeScript source extension turned into the JavaScript the
/// build writes; declarations stay.
fn javascript_path(path: &str) -> String {
    if crate::manifest::declarations::is_declaration_path(path) {
        return path.to_owned();
    }
    [(".mts", ".mjs"), (".cts", ".cjs"), (".ts", ".js")]
        .iter()
        .find_map(|(from, to)| Some(format!("{}{to}", path.strip_suffix(from)?)))
        .unwrap_or_else(|| path.to_owned())
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use serde_json::json;
    use sofi_codegen::ir::{Element, Module, ModulePath};
    use sofi_types::package_json::PackageJson;

    use crate::model::specifier::with_specifiers;

    fn element_with_path(path: &str) -> Element {
        Element::new("x-button".parse().unwrap(), Module::Path(ModulePath::new(path)))
    }

    #[rstest]
    #[case::root_export("dist/index.js", Some(json!({".":"./dist/index.js"})), "@acme/ui")]
    #[case::declaration("dist/icon.d.ts", None, "@acme/ui/dist/icon.d.ts")]
    #[case::esm_declaration("dist/icon.d.mts", None, "@acme/ui/dist/icon.d.mts")]
    #[case::commonjs_declaration("dist/icon.d.cts", None, "@acme/ui/dist/icon.d.cts")]
    #[case::manifest_relative_without_exports(
        "components/button.js",
        None,
        "@acme/ui/dist/components/button.js"
    )]
    #[case::manifest_relative_with_exports(
        "components/button.js",
        Some(json!({"./components/button": "./dist/components/button.js"})),
        "@acme/ui/components/button"
    )]
    #[case::package_root_relative_with_exports(
        "dist/components/button/define.js",
        Some(json!({"./components/button/define": "./dist/components/button/define.js"})),
        "@acme/ui/components/button/define"
    )]
    #[case::dot_slash_package_root_relative_with_exports(
        "./dist/components/button/define.js",
        Some(json!({"./components/button/define": "./dist/components/button/define.js"})),
        "@acme/ui/components/button/define"
    )]
    #[case::package_root_relative_without_exports(
        "dist/components/button/define.js",
        None,
        "@acme/ui/dist/components/button/define.js"
    )]
    #[case::sibling_dir_prefix_is_not_treated_as_dist(
        "dist-legacy/button.js",
        None,
        "@acme/ui/dist/dist-legacy/button.js"
    )]
    #[case::exact_dir_name_is_not_doubled("dist", None, "@acme/ui/dist")]
    fn maps_manifest_and_package_root_paths_without_doubling_dir(
        #[case] module_path: &str,
        #[case] exports: Option<serde_json::Value>,
        #[case] expected: &str,
    ) {
        let package_json = PackageJson {
            name: Some("@acme/ui".parse().unwrap()),
            custom_elements: Some("./dist/custom-elements.json".into()),
            exports: exports.map(|value| serde_json::from_value(value).unwrap()),
            ..PackageJson::default()
        };
        let mapped = with_specifiers(vec![element_with_path(module_path)], &package_json);
        assert_eq!(mapped[0].module.as_str(), expected);
    }
}
