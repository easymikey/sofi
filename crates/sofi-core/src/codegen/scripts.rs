//! Script registration for server pages: per element the module that defines
//! its tag, and free functions that list the modules a page needs.

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use serde_json::Value;

use super::{Names, pascal};
use crate::{
    manifest::tag::TagName,
    model::{Element, Module, ModuleSpecifier},
};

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
    elements
        .iter_mut()
        .filter_map(|element| Some((specifier(&element.module, name, dir, package_json)?, element)))
        .for_each(|(module, element)| element.module = module);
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
    let path = dir.map_or_else(|| module.to_owned(), |dir| format!("{dir}/{module}"));
    let path = built(&path);
    let path =
        package_json.get("exports").and_then(|exports| exported(exports, &path)).unwrap_or(path);
    Some(Module::Specifier(ModuleSpecifier::new(name, &path)))
}

/// `path` with a TypeScript source extension turned into the JavaScript the
/// build writes; declarations stay.
fn built(path: &str) -> String {
    [(".mts", ".mjs"), (".cts", ".cjs"), (".ts", ".js")]
        .iter()
        .filter(|_| !path.ends_with(".d.ts"))
        .find_map(|(from, to)| Some(format!("{}{to}", path.strip_suffix(from)?)))
        .unwrap_or_else(|| path.to_owned())
}

/// The subpath under which `exports` exposes the file `path`, without `./`.
fn exported(exports: &Value, path: &str) -> Option<String> {
    let file = format!("./{path}");
    exports.as_object()?.iter().find_map(|(key, target)| {
        let subpath = subpath(key, export_target(target)?, &file)?;
        subpath.strip_prefix("./").map(str::to_owned)
    })
}

/// The file an `exports` entry points at: the string, or its first
/// `import`, `browser` or `default` condition.
fn export_target(target: &Value) -> Option<&str> {
    target.as_str().or_else(|| {
        ["import", "browser", "default"]
            .iter()
            .find_map(|condition| target.get(condition)?.as_str())
    })
}

/// The `exports` key `key` with its `*` filled when its `target` matches
/// `file`.
fn subpath(key: &str, target: &str, file: &str) -> Option<String> {
    match target.split_once('*') {
        None => (target == file).then(|| key.to_owned()),
        Some((before, after)) => {
            let star = file.strip_prefix(before)?.strip_suffix(after)?;
            Some(key.replacen('*', star, 1))
        }
    }
}

/// The `IMPORT_MAP` constant holding `imports`.
pub(crate) fn import_map(imports: &str) -> TokenStream {
    quote! {
        /// The import map that loads the library's modules and the packages
        /// they import, as JSON; `sofi vendor` vendors the files it names.
        pub const IMPORT_MAP: &str = #imports;
    }
}

/// `MODULE` and `DEPENDENCIES` per element, the `tag` enum with one variant
/// per tag the file knows or depends on, and the `module_imports` and
/// `script_tags` functions over it; the client backends have no `tag` and
/// skip these.
pub(crate) fn items(
    elements: &[Element],
    structs: &[Ident],
    outside: &[&Element],
    tag: &Ident,
) -> TokenStream {
    let consts = elements.iter().zip(structs).map(|(element, name)| {
        let module = element.module.as_str();
        let dependencies = &element.dependencies;
        quote! {
            impl #name {
                /// The import specifier of the module that defines the tag.
                pub const MODULE: &str = #module;
                /// Tags the element renders internally, best effort: the
                /// manifest's `dependencies` field when present.
                pub const DEPENDENCIES: &[&str] = &[#(#dependencies),*];
            }
        }
    });
    let rows: Vec<&Element> = elements.iter().chain(outside.iter().copied()).collect();
    let variants = variants(&rows);
    let names: Vec<&TagName> = rows.iter().map(|row| &row.tag).collect();
    let modules: Vec<&str> = rows.iter().map(|row| row.module.as_str()).collect();
    let dependencies: Vec<TokenStream> =
        rows.iter().map(|row| dependencies(row, &rows, &variants)).collect();
    quote! {
        #(#consts)*

        /// A tag of the file, then each tag they render that the file leaves
        /// out: the tags whose modules [`script_tags`] can load.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum #tag {
            #(#[doc = concat!("The `", #names, "` element.")] #variants,)*
        }

        impl #tag {
            /// The tag as a page writes it.
            #[must_use]
            pub const fn name(self) -> &'static str {
                self.row().0
            }

            /// The import specifier of the module that defines the tag.
            const fn module(self) -> &'static str {
                self.row().1
            }

            /// The tags the element renders internally.
            const fn dependencies(self) -> &'static [Self] {
                self.row().2
            }

            /// The tag, its module and its dependencies.
            const fn row(self) -> (&'static str, &'static str, &'static [Self]) {
                match self { #(Self::#variants => (#names, #modules, #dependencies),)* }
            }
        }

        /// The modules that define `tags` and the tags they render,
        /// deduplicated, in first-use order.
        #[must_use]
        pub fn module_imports(tags: &[#tag]) -> Vec<&'static str> {
            // Iterative, so a deep dependency chain cannot overflow the stack.
            core::iter::successors(
                Some((tags.to_vec(), Vec::<#tag>::new(), Vec::<&'static str>::new())),
                |(queue, seen, modules)| {
                    let (tag, rest) = queue.split_first()?;
                    Some(if seen.contains(tag) {
                        (rest.to_vec(), seen.clone(), modules.clone())
                    } else {
                        let loaded = if modules.contains(&tag.module()) {
                            modules.clone()
                        } else {
                            modules.iter().copied().chain([tag.module()]).collect()
                        };
                        (
                            rest.iter().chain(tag.dependencies()).copied().collect(),
                            seen.iter().copied().chain([*tag]).collect(),
                            loaded,
                        )
                    })
                },
            )
            .last()
            .map_or_else(Vec::new, |(_, _, modules)| modules)
        }

        /// The `<script type="importmap">` tag of [`IMPORT_MAP`]; put it before
        /// any module script.
        #[must_use]
        pub fn importmap() -> String {
            ["<script type=\"importmap\">", IMPORT_MAP, "</script>"].concat()
        }

        /// One `<script type="module">import "{module}";</script>` per module
        /// of [`module_imports`]; the page's [`importmap`] resolves the
        /// specifier to the built file.
        #[must_use]
        pub fn script_tags(tags: &[#tag]) -> String {
            module_imports(tags)
                .into_iter()
                .flat_map(|module| {
                    let quoted: String = module
                        .chars()
                        .map(|c| match c {
                            '"' | '\\' => format!("\\{c}"),
                            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                                format!("\\u{:04x}", u32::from(c))
                            }
                            c if c.is_control() => format!("\\u{:04x}", u32::from(c)),
                            c => c.to_string(),
                        })
                        .collect();
                    [
                        "<script type=\"module\">import \"".to_owned(),
                        quoted,
                        "\";</script>".to_owned(),
                    ]
                })
                .collect()
        }
    }
}

/// The variant of each row: its manifest name in `UpperCamelCase`, numbered
/// when two rows share one.
fn variants(rows: &[&Element]) -> Vec<Ident> {
    rows.iter()
        .scan(Names::default(), |taken, row| {
            Some(format_ident!("{}", taken.fresh(&pascal(&row.name))))
        })
        .collect()
}

/// The variants of the rows `element` depends on, as a slice expression;
/// a dependency that is no row (undeclared in the manifest) is left out.
fn dependencies(element: &Element, rows: &[&Element], variants: &[Ident]) -> TokenStream {
    let found = element
        .dependencies
        .iter()
        .filter_map(|dependency| rows.iter().position(|row| row.tag == *dependency))
        .filter_map(|index| variants.get(index));
    quote! { &[#(Self::#found),*] }
}
