//! Script registration for server pages: per element the module that defines
//! its tag, and free functions that list the modules a page needs.

use core::cell::LazyCell;
use std::collections::BTreeMap;

use proc_macro2::{Ident, TokenStream};
use quote::quote;
use sofi_types::element::TagName;

use crate::guard;

/// Emits the import map constants, including a script-safe copy of the JSON.
///
/// The caller supplies the complete JSON object after resolving specifiers.
///
/// # Examples
///
/// ```
/// let items = sofi_codegen::import_map(r#"{"imports":{"kit":"/kit.js"}}"#);
/// # syn::parse2::<syn::File>(items)?;
/// # Ok::<(), syn::Error>(())
/// ```
#[must_use]
pub fn import_map(imports: &str) -> TokenStream {
    let escaped = imports.contains('<').then(|| imports.replace('<', "\\u003c"));
    let imports = escaped.as_deref().unwrap_or(imports);
    let tag_html = format!("<script type=\"importmap\">{imports}</script>");
    quote! {
        /// The import map that loads the library's modules and the packages
        /// they import, as JSON; `sofi vendor` vendors the files it names.
        pub const IMPORT_MAP: &str = #imports;

        /// The `<script type="importmap">` tag of [`IMPORT_MAP`].
        pub const IMPORT_MAP_TAG: &str = #tag_html;
    }
}

pub(crate) fn stylesheet_link(url: &str) -> String {
    let escaped = guard::escape_attr(url);
    format!("<link rel=\"stylesheet\" href=\"{escaped}\">")
}

/// Emits stylesheet URL constants and concatenated `<link rel="stylesheet">` HTML.
///
/// Preserves the caller's declaration order in `STYLESHEET_URLS` and
/// escapes attribute characters into `STYLESHEET_TAGS`.
///
/// # Examples
///
/// ```
/// let items = sofi_codegen::stylesheets(&["/vendor/kit@1.0.0/theme.css"]);
/// # syn::parse2::<syn::File>(items)?;
/// # Ok::<(), syn::Error>(())
/// ```
#[must_use]
pub fn stylesheets(urls: &[&str]) -> TokenStream {
    let tags_html: String = urls.iter().map(|url| stylesheet_link(url)).collect();
    quote! {
        /// Public URLs of configured stylesheets, in package declaration order.
        pub const STYLESHEET_URLS: &[&str] = &[#(#urls),*];

        /// Concatenated `<link rel="stylesheet" href="...">` tags for [`STYLESHEET_URLS`].
        pub const STYLESHEET_TAGS: &str = #tags_html;
    }
}

/// Describes one custom element's script and its allocated Rust names.
///
/// # Examples
///
/// ```
/// # use sofi_types::element::InvalidTagName;
/// # fn main() -> Result<(), InvalidTagName> {
/// let tag = "x-icon".parse()?;
/// let variant = quote::format_ident!("XIcon");
/// let icon = sofi_codegen::Script {
///     tag: &tag, variant: &variant, builder: None,
///     module: "kit/icon.js", dependencies: &[], preload: None,
/// };
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Script<'a> {
    /// The tag as used by the page, after renaming.
    pub tag: &'a TagName,
    /// The unique variant allocated from the original manifest name.
    pub variant: &'a Ident,
    /// The generated element struct, absent for dependency-only tags.
    pub builder: Option<&'a Ident>,
    /// The module specifier that registers this element.
    pub module: &'a str,
    /// The tags rendered internally by the element, in declaration order.
    pub dependencies: &'a [TagName],
    /// The resolved URL for a module preload hint, when known.
    pub preload: Option<&'a str>,
}

/// Generates a tag enum, per-builder constants and page script helpers.
///
/// Supply one row per distinct variant, including dependency-only entries.
/// Dependencies refer to the first row with a matching tag; unknown tags
/// are omitted. The generated module uses `IMPORT_MAP_TAG` from [`import_map`]
/// and, for nonempty input, the writer from [`crate::escaping`] for preload URLs.
///
/// # Examples
///
/// ```
/// # use sofi_types::element::InvalidTagName;
/// # fn main() -> Result<(), InvalidTagName> {
/// use quote::format_ident;
/// use sofi_codegen::{Script, registration};
///
/// let panel = Script {
///     tag: &"x-panel".parse()?, variant: &format_ident!("XPanel"),
///     builder: Some(&format_ident!("Panel")), module: "kit/panel.js",
///     dependencies: &[], preload: Some("/kit/panel.js"),
/// };
/// let items = registration(&format_ident!("Tag"), &[panel]);
/// assert!(!items.is_empty());
/// # Ok(())
/// # }
/// ```
#[must_use]
pub fn registration(tag: &Ident, rows: &[Script<'_>]) -> TokenStream {
    registration_with_stylesheets(tag, rows, false)
}

pub(crate) fn registration_with_stylesheets(
    tag: &Ident,
    rows: &[Script<'_>],
    has_stylesheets: bool,
) -> TokenStream {
    if rows.is_empty() {
        return empty_registration(tag, has_stylesheets);
    }
    let consts = rows.iter().filter_map(|row| {
        let name = row.builder?;
        let module = row.module;
        let dependencies = row.dependencies.iter().map(TagName::as_str);
        Some(quote! {
            impl #name {
                /// The import specifier of the module that defines the tag.
                pub const MODULE: &str = #module;
                /// Tags the element renders internally, best effort: the
                /// manifest's `dependencies` field when present.
                pub const DEPENDENCIES: &[&str] = &[#(#dependencies),*];
            }
        })
    });
    let tags = tag_enum(tag, rows);
    let scripts = script_helpers(tag);
    let page = page_helpers(tag, has_stylesheets);
    quote! {
        #(#consts)*
        #tags
        #scripts
        #page
    }
}

fn distinct_indices<'a>(keys: impl Iterator<Item = &'a str>) -> (Vec<usize>, usize) {
    let mut ids = BTreeMap::<&str, usize>::new();
    let indices = keys
        .map(|key| {
            let next = ids.len();
            *ids.entry(key).or_insert(next)
        })
        .collect();
    (indices, ids.len())
}

fn empty_registration(tag: &Ident, has_stylesheets: bool) -> TokenStream {
    let (head_body, head_doc) = if has_stylesheets {
        (
            quote! { format!("{IMPORT_MAP_TAG}{STYLESHEET_TAGS}") },
            " [`IMPORT_MAP_TAG`], [`STYLESHEET_TAGS`], [`preload_tags`], an optional `<style>` block of [`fouc_css_for`], and [`script_tags`] for `tags`.",
        )
    } else {
        (
            quote! { IMPORT_MAP_TAG.to_owned() },
            " [`IMPORT_MAP_TAG`], [`preload_tags`], an optional `<style>` block of [`fouc_css_for`], and [`script_tags`] for `tags`.",
        )
    };
    quote! {
        /// A tag of the file, then each tag they render that the file leaves
        /// out: the tags whose modules [`script_tags`] can load.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum #tag {}

        impl #tag {
            /// The tag as a page writes it.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {}
            }

            /// Returns a CSS rule that hides this tag until it is defined and
            /// its optional Lit `defer-hydration` attribute is removed.
            #[must_use]
            pub fn fouc_css(self) -> String {
                match self {}
            }
        }

        /// The modules that define `tags` and the tags they render,
        /// deduplicated, in first-use order.
        #[must_use]
        pub fn module_imports(_tags: &[#tag]) -> Vec<&'static str> {
            Vec::new()
        }

        /// The `<script type="importmap">` tag of [`IMPORT_MAP`]; put it before
        /// any module script.
        #[must_use]
        pub fn import_map() -> String {
            IMPORT_MAP_TAG.to_owned()
        }

        /// `<link rel="modulepreload" href="...">` tags for the resolved module
        /// URLs of `tags` and the tags they render, deduplicated in first-use order.
        #[must_use]
        pub fn preload_tags(_tags: &[#tag]) -> String {
            String::new()
        }

        /// One `<script type="module">import "{module}";</script>` per module
        /// of [`module_imports`]; the page's [`import_map`] resolves the
        /// specifier to the built file.
        #[must_use]
        pub fn script_tags(_tags: &[#tag]) -> String {
            String::new()
        }

        /// FOUC-prevention CSS rules for `tags`, deduplicated in first-use order;
        /// empty when `tags` is empty.
        #[must_use]
        pub fn fouc_css_for(_tags: &[#tag]) -> String {
            String::new()
        }

        #[doc = #head_doc]
        #[must_use]
        pub fn head_tags(_tags: &[#tag]) -> String {
            #head_body
        }

        /// Runs `render`, records every element tag formatted during it, and
        /// returns `(output, head_tags(&used))`.
        #[must_use]
        pub fn render_page<R>(render: impl FnOnce() -> R) -> (R, String) {
            (render(), #head_body)
        }
    }
}

fn tag_enum(tag: &Ident, rows: &[Script<'_>]) -> TokenStream {
    let row_count = rows.len();
    let words = row_count.div_ceil(64);
    let indices = 0..row_count;
    let variants: Vec<_> = rows.iter().map(|row| row.variant).collect();
    let names: Vec<_> = rows.iter().map(|row| row.tag.as_str()).collect();
    let modules = rows.iter().map(|row| row.module);
    let urls = rows.iter().map(|row| row.preload.unwrap_or_default());
    let (module_indices, module_count) = distinct_indices(modules.clone());
    let (url_indices, url_count) = distinct_indices(urls.clone());
    let dependencies = dependencies(rows);
    let rules = rows.iter().map(|row| guard::Rule(row.tag).to_string());
    let thread_local = rendered_tags(tag, words);
    quote! {
        /// A tag of the file, then each tag they render that the file leaves
        /// out: the tags whose modules [`script_tags`] can load.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum #tag {
            #(#[doc = concat!("The `", #names, "` element.")] #variants,)*
        }

        impl #tag {
            const COUNT: usize = #row_count;
            const MODULES: usize = #module_count;
            const URLS: usize = #url_count;
            const WORDS: usize = #words;
            const ALL: &[Self] = &[#(Self::#variants,)*];
            const MODULE_INDICES: &[usize] = &[#(#module_indices,)*];
            const URL_INDICES: &[usize] = &[#(#url_indices,)*];

            /// The tag as a page writes it.
            #[must_use]
            pub const fn name(self) -> &'static str {
                self.row().0
            }

            /// Returns a CSS rule that hides this tag until it is defined and
            /// its optional Lit `defer-hydration` attribute is removed.
            /// Put the rule in the page head to prevent a flash of unstyled content.
            /// To defer hydration, add the `defer-hydration` attribute to the HTML start tag
            /// and load `@lit-labs/ssr-client/lit-element-hydrate-support.js`
            /// before importing Lit or the element definition.
            ///
            /// # Examples
            ///
            /// For `my-counter`, the generated rule is:
            /// ```css
            /// my-counter:is(:not(:defined),[defer-hydration]){visibility:hidden}
            /// ```
            #[must_use]
            pub fn fouc_css(self) -> String {
                self.fouc_rule().to_owned()
            }

            const fn fouc_rule(self) -> &'static str {
                match self { #(Self::#variants => #rules,)* }
            }

            const fn index(self) -> usize {
                match self { #(Self::#variants => #indices,)* }
            }

            fn module_index(self) -> usize {
                Self::MODULE_INDICES.get(self.index()).copied().unwrap_or(0)
            }

            fn url_index(self) -> usize {
                Self::URL_INDICES.get(self.index()).copied().unwrap_or(0)
            }

            /// The import specifier of the module that defines the tag.
            const fn module(self) -> &'static str {
                self.row().1
            }

            /// The resolved import map URL of the module that defines the tag.
            const fn url(self) -> &'static str {
                self.row().2
            }

            /// The tags the element renders internally.
            const fn dependencies(self) -> &'static [Self] {
                self.row().3
            }

            /// The tag, its module, its resolved URL and its dependencies.
            const fn row(self) -> (&'static str, &'static str, &'static str, &'static [Self]) {
                match self { #(Self::#variants => (#names, #modules, #urls, #dependencies),)* }
            }

            #thread_local
        }
    }
}

fn rendered_tags(tag: &Ident, words: usize) -> TokenStream {
    // A literal lets rust-analyzer resolve Cell methods across the thread-local callback.
    quote! {
        #[allow(clippy::disallowed_types)]
        fn with_rendered<R>(
            f: impl FnOnce(&core::cell::Cell<[u64; #words]>) -> R,
        ) -> R {
            std::thread_local! {
                static RENDERED: core::cell::Cell<[u64; #tag::WORDS]> =
                    const { core::cell::Cell::new([0; #tag::WORDS]) };
            }
            RENDERED.with(f)
        }

        #[allow(dead_code)]
        fn record(self) {
            let idx = self.index();
            let word = idx / 64;
            let bit = 1_u64 << (idx % 64);
            Self::with_rendered(|cell| {
                let mut bits = cell.get();
                if let Some(slot) = bits.get_mut(word) {
                    *slot |= bit;
                    cell.set(bits);
                }
            });
        }
    }
}

fn script_helpers(tag: &Ident) -> TokenStream {
    quote! {
        /// The modules that define `tags` and the tags they render,
        /// deduplicated, in first-use order.
        #[must_use]
        pub fn module_imports(tags: &[#tag]) -> Vec<&'static str> {
            let mut queue = std::collections::VecDeque::from(tags.to_vec());
            let mut seen_tags = [false; #tag::COUNT];
            let mut seen_modules = [false; #tag::MODULES];
            core::iter::from_fn(|| {
                while let Some(tag) = queue.pop_front() {
                    let Some(seen) = seen_tags.get_mut(tag.index()) else {
                        continue;
                    };
                    if *seen {
                        continue;
                    }
                    *seen = true;
                    queue.extend(tag.dependencies().iter().copied());
                    if let Some(mod_seen @ false) = seen_modules.get_mut(tag.module_index()) {
                        *mod_seen = true;
                        return Some(tag.module());
                    }
                }
                None
            })
            .collect()
        }

        /// The `<script type="importmap">` tag of [`IMPORT_MAP`]; put it before
        /// any module script.
        #[must_use]
        pub fn import_map() -> String {
            IMPORT_MAP_TAG.to_owned()
        }

        /// `<link rel="modulepreload" href="...">` tags for the resolved module
        /// URLs of `tags` and the tags they render, deduplicated in first-use order.
        #[must_use]
        pub fn preload_tags(tags: &[#tag]) -> String {
            let mut queue = std::collections::VecDeque::from(tags.to_vec());
            let mut seen_tags = [false; #tag::COUNT];
            let mut seen_urls = [false; #tag::URLS];
            let mut out = String::new();
            while let Some(tag) = queue.pop_front() {
                let Some(seen) = seen_tags.get_mut(tag.index()) else {
                    continue;
                };
                if *seen {
                    continue;
                }
                *seen = true;
                queue.extend(tag.dependencies().iter().copied());
                let url = tag.url();
                if let Some(url_seen @ false) =
                    (!url.is_empty()).then(|| seen_urls.get_mut(tag.url_index())).flatten()
                {
                    *url_seen = true;
                    let _ = core::fmt::Write::write_str(
                        &mut out,
                        "<link rel=\"modulepreload\" href=\"",
                    );
                    let _ = write_escaped(&mut out, url);
                    let _ = core::fmt::Write::write_str(&mut out, "\">");
                }
            }
            out
        }

        /// One `<script type="module">import "{module}";</script>` per module
        /// of [`module_imports`]; the page's [`import_map`] resolves the
        /// specifier to the built file.
        #[must_use]
        pub fn script_tags(tags: &[#tag]) -> String {
            let imports = module_imports(tags);
            let mut out = String::with_capacity(imports.len() * 48);
            for module in imports {
                let _ = core::fmt::Write::write_str(&mut out, "<script type=\"module\">import \"");
                let mut last = 0;
                for (idx, c) in module.char_indices() {
                    let escape = matches!(
                        c,
                        '"' | '\\' | '<' | '>' | '&' | '\u{2028}' | '\u{2029}'
                    ) || c.is_control();
                    if !escape {
                        continue;
                    }
                    let _ = core::fmt::Write::write_str(
                        &mut out,
                        module.get(last..idx).unwrap_or_default(),
                    );
                    match c {
                        '"' | '\\' => {
                            let _ = core::fmt::Write::write_fmt(&mut out, format_args!("\\{c}"));
                        }
                        c => {
                            let _ = core::fmt::Write::write_fmt(
                                &mut out,
                                format_args!("\\u{:04x}", u32::from(c)),
                            );
                        }
                    }
                    last = idx + c.len_utf8();
                }
                let _ = core::fmt::Write::write_str(&mut out, module.get(last..).unwrap_or_default());
                let _ = core::fmt::Write::write_str(&mut out, "\";</script>");
            }
            out
        }
    }
}

fn page_helpers(tag: &Ident, has_stylesheets: bool) -> TokenStream {
    let (head_body, head_doc) = if has_stylesheets {
        (
            quote! {
                if css.is_empty() {
                    format!("{IMPORT_MAP_TAG}{STYLESHEET_TAGS}{preloads}{scripts}")
                } else {
                    format!("{IMPORT_MAP_TAG}{STYLESHEET_TAGS}{preloads}<style>{css}</style>{scripts}")
                }
            },
            " [`IMPORT_MAP_TAG`], [`STYLESHEET_TAGS`], [`preload_tags`], an optional `<style>` block of [`fouc_css_for`], and [`script_tags`] for `tags`.",
        )
    } else {
        (
            quote! {
                if css.is_empty() {
                    format!("{IMPORT_MAP_TAG}{preloads}{scripts}")
                } else {
                    format!("{IMPORT_MAP_TAG}{preloads}<style>{css}</style>{scripts}")
                }
            },
            " [`IMPORT_MAP_TAG`], [`preload_tags`], an optional `<style>` block of [`fouc_css_for`], and [`script_tags`] for `tags`.",
        )
    };
    quote! {
        /// FOUC-prevention CSS rules for `tags`, deduplicated in first-use order;
        /// empty when `tags` is empty.
        #[must_use]
        pub fn fouc_css_for(tags: &[#tag]) -> String {
            let mut seen = [false; #tag::COUNT];
            let mut out = String::new();
            for &tag in tags {
                let Some(slot) = seen.get_mut(tag.index()) else {
                    continue;
                };
                if *slot {
                    continue;
                }
                *slot = true;
                let _ = core::fmt::Write::write_str(&mut out, tag.fouc_rule());
            }
            out
        }

        #[doc = #head_doc]
        #[must_use]
        pub fn head_tags(tags: &[#tag]) -> String {
            let preloads = preload_tags(tags);
            let css = fouc_css_for(tags);
            let scripts = script_tags(tags);
            #head_body
        }

        /// Runs `render`, records every element tag formatted during it, and
        /// returns `(output, head_tags(&used))`.
        #[must_use]
        pub fn render_page<R>(render: impl FnOnce() -> R) -> (R, String) {
            struct Reset([u64; #tag::WORDS]);
            impl Drop for Reset {
                fn drop(&mut self) {
                    #tag::with_rendered(|cell| {
                        let inner = cell.get();
                        let mut merged = self.0;
                        for (dst, src) in merged.iter_mut().zip(inner) {
                            *dst |= src;
                        }
                        cell.set(merged);
                    });
                }
            }
            let outer = #tag::with_rendered(|cell| cell.replace([0; #tag::WORDS]));
            let _guard = Reset(outer);
            let result = render();
            let inner = #tag::with_rendered(core::cell::Cell::get);
            let used: Vec<#tag> = #tag::ALL
                .iter()
                .copied()
                .enumerate()
                .filter_map(|(idx, tag)| {
                    let set = inner
                        .get(idx / 64)
                        .is_some_and(|word| (word & (1_u64 << (idx % 64))) != 0);
                    set.then_some(tag)
                })
                .collect();
            (result, head_tags(&used))
        }
    }
}

fn first_variants<'a>(rows: &[Script<'a>]) -> BTreeMap<&'a TagName, &'a Ident> {
    rows.iter().fold(BTreeMap::new(), |mut index, row| {
        index.entry(row.tag).or_insert(row.variant);
        index
    })
}

/// Keep the first variant for each tag and skip undeclared dependencies.
/// Libraries without dependencies never need the index.
fn dependencies(rows: &[Script<'_>]) -> Vec<TokenStream> {
    let by_tag = LazyCell::new(|| first_variants(rows));
    rows.iter()
        .map(|row| {
            let deps = row.dependencies.iter().filter_map(|tag| by_tag.get(tag));
            quote! { &[#(Self::#deps),*] }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use quote::format_ident;

    use crate::scripts::{Script, registration_with_stylesheets, stylesheets};

    #[test]
    fn stylesheets_escapes_urls_and_preserves_declaration_order() {
        let code = stylesheets(&["/vendor/z@1.0.0/z.css", "/vendor/a@2.0.0/a\"&b.css"]).to_string();
        assert!(code.contains(
            r#"pub const STYLESHEET_URLS : & [& str] = & ["/vendor/z@1.0.0/z.css" , "/vendor/a@2.0.0/a\"&b.css"] ;"#
        ));
        assert!(code.contains(
            r#"<link rel=\"stylesheet\" href=\"/vendor/z@1.0.0/z.css\"><link rel=\"stylesheet\" href=\"/vendor/a@2.0.0/a&quot;&amp;b.css\">"#
        ));
    }

    #[test]
    fn registration_leaves_head_helpers_unchanged_without_stylesheets_and_includes_them_when_set() {
        let panel = Script {
            tag: &"x-panel".parse().unwrap(),
            variant: &format_ident!("XPanel"),
            builder: None,
            module: "kit/panel.js",
            dependencies: &[],
            preload: Some("/kit/panel.js"),
        };
        let without =
            registration_with_stylesheets(&format_ident!("Tag"), &[panel], false).to_string();
        assert!(!without.contains("STYLESHEET_TAGS"));

        let with = registration_with_stylesheets(&format_ident!("Tag"), &[panel], true).to_string();
        assert!(with.contains("STYLESHEET_TAGS"));

        let empty_without =
            registration_with_stylesheets(&format_ident!("Tag"), &[], false).to_string();
        assert!(!empty_without.contains("STYLESHEET_TAGS"));

        let empty_with =
            registration_with_stylesheets(&format_ident!("Tag"), &[], true).to_string();
        assert!(empty_with.contains("STYLESHEET_TAGS"));
    }
}
