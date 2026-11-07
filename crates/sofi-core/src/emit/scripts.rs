//! Script registration for server pages: per element the module that defines
//! its tag, and free functions that list the modules a page needs.

use proc_macro2::{Ident, TokenStream};
use quote::quote;
use serde_json::Value;

use crate::{Backend, ir::Element};

/// Turns each element's module path into an import specifier: the package
/// `name`, the `customElements` directory and the module path, mapped
/// through `exports` when an entry matches.
pub(crate) fn specifiers(elements: &mut [Element], package_json: &Value) {
    let Some(name) = package_json.get("name").and_then(Value::as_str) else {
        return;
    };
    let dir = package_json
        .get("customElements")
        .and_then(Value::as_str)
        .and_then(|path| path.trim_start_matches("./").rsplit_once('/'))
        .map(|(dir, _)| dir);
    for element in elements {
        let module = element.module.trim_start_matches("./");
        let path =
            dir.map_or_else(|| module.to_owned(), |dir| format!("{dir}/{module}"));
        let path = package_json
            .get("exports")
            .and_then(|exports| exported(exports, &path))
            .unwrap_or(path);
        element.module = format!("{name}/{path}");
    }
}

/// The subpath under which `exports` exposes the file `path`, without `./`.
fn exported(exports: &Value, path: &str) -> Option<String> {
    let file = format!("./{path}");
    exports.as_object()?.iter().find_map(|(key, target)| {
        let target = target.as_str().or_else(|| {
            ["import", "browser", "default"]
                .iter()
                .find_map(|condition| target.get(condition)?.as_str())
        })?;
        let subpath = match target.split_once('*') {
            None => (target == file).then(|| key.clone())?,
            Some((before, after)) => {
                let star = file.strip_prefix(before)?.strip_suffix(after)?;
                key.replacen('*', star, 1)
            }
        };
        subpath.strip_prefix("./").map(str::to_owned)
    })
}

/// `MODULE` and `DEPENDENCIES` per element and the `module_imports` and
/// `script_tags` functions; nothing for the client backends.
pub(crate) fn items(
    elements: &[Element],
    structs: &[Ident],
    outside: &[&Element],
    backend: Backend,
) -> TokenStream {
    if !matches!(backend, Backend::Core | Backend::Maud) {
        return TokenStream::new();
    }
    let consts = elements.iter().zip(structs).map(|(element, name)| {
        let module = &element.module;
        let dependencies = &element.dependencies;
        let allow = super::expect_deprecated(element.deprecated.as_ref());
        quote! {
            #allow
            impl #name {
                /// The import specifier of the module that defines the tag.
                pub const MODULE: &str = #module;
                /// Tags the element renders internally, best effort: the
                /// manifest's `dependencies` field when present.
                pub const DEPENDENCIES: &[&str] = &[#(#dependencies),*];
            }
        }
    });
    // The consts name the struct, so a split file gates its row; a
    // deprecated struct named here would warn, so its row and the rows of
    // filtered-out dependencies are literals.
    let named = elements.iter().zip(structs).map(|(element, name)| {
        let tag = &element.tag;
        if super::expect_deprecated(element.deprecated.as_ref()).is_some() {
            literal(element)
        } else {
            quote! { (#tag, #name::MODULE, #name::DEPENDENCIES) }
        }
    });
    let rows = named.chain(outside.iter().map(|element| literal(element)));
    let markup = (backend == Backend::Maud).then(|| {
        quote! {
            /// [`script_tags`] as maud markup.
            #[must_use]
            pub fn script_markup(tags: &[&str], base: &str) -> maud::Markup {
                maud::PreEscaped(script_tags(tags, base))
            }
        }
    });
    quote! {
        #(#consts)*

        /// Each tag of the file, then each tag they render that the file
        /// leaves out, with its module and its dependencies.
        const SCRIPTS: &[(&str, &str, &[&str])] = &[#(#rows),*];

        /// The modules that define `tags` and the tags they render,
        /// deduplicated, in first-use order; unknown tags are skipped.
        #[must_use]
        pub fn module_imports(tags: &[&str]) -> Vec<&'static str> {
            let mut modules: Vec<&'static str> = Vec::new();
            let mut queue: std::collections::VecDeque<&str> = tags.iter().copied().collect();
            let mut seen: Vec<&str> = Vec::new();
            while let Some(tag) = queue.pop_front() {
                if seen.contains(&tag) {
                    continue;
                }
                seen.push(tag);
                if let Some(&(_, module, dependencies)) =
                    SCRIPTS.iter().find(|(known, ..)| *known == tag)
                {
                    if !modules.contains(&module) {
                        modules.push(module);
                    }
                    queue.extend(dependencies);
                }
            }
            modules
        }

        /// One `<script type="module" src="{base}/{module}">` per module of
        /// [`module_imports`], attribute-escaped.
        #[must_use]
        pub fn script_tags(tags: &[&str], base: &str) -> String {
            let mut html = String::new();
            for module in module_imports(tags) {
                html.push_str("<script type=\"module\" src=\"");
                for c in base.chars().chain(core::iter::once('/')).chain(module.chars()) {
                    match c {
                        '&' => html.push_str("&amp;"),
                        '"' => html.push_str("&quot;"),
                        '<' => html.push_str("&lt;"),
                        '>' => html.push_str("&gt;"),
                        '\'' => html.push_str("&#39;"),
                        c => html.push(c),
                    }
                }
                html.push_str("\"></script>");
            }
            html
        }

        #markup
    }
}

/// The `SCRIPTS` row of `element` with its module and dependencies spelled
/// out.
fn literal(element: &Element) -> TokenStream {
    let tag = &element.tag;
    let module = &element.module;
    let dependencies = &element.dependencies;
    quote! { (#tag, #module, &[#(#dependencies),*]) }
}
