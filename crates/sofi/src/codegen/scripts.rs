//! Script registration for server pages: per element the module that defines
//! its tag, and free functions that list the modules a page needs.

use std::{cell::LazyCell, collections::BTreeMap};

use super::{Names, pascal};
use crate::{model::Element, plan::import_map::LibraryImportMap};
use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use sofi_types::element::TagName;

struct Rule<'a>(&'a str);

impl core::fmt::Display for Rule<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write_selector(f, self.0)?;
        f.write_str(":is(:not(:defined),[defer-hydration]){visibility:hidden}")
    }
}

fn write_selector(f: &mut core::fmt::Formatter<'_>, name: &str) -> core::fmt::Result {
    let mut parts = name.split('.');
    f.write_str(parts.next().unwrap_or_default())?;
    for part in parts {
        write!(f, "\\.{part}")?;
    }
    Ok(())
}

#[cfg(any(feature = "maud", feature = "build"))]
mod guard;

#[cfg(any(feature = "maud", feature = "build"))]
pub(crate) use guard::fouc_guard;

/// The `IMPORT_MAP` and `IMPORT_MAP_TAG` constants holding `imports`.
pub(crate) fn import_map(imports: &str) -> TokenStream {
    let tag_html = format!("<script type=\"importmap\">{imports}</script>");
    quote! {
        /// The import map that loads the library's modules and the packages
        /// they import, as JSON; `sofi vendor` vendors the files it names.
        pub const IMPORT_MAP: &str = #imports;

        /// The `<script type="importmap">` tag of [`IMPORT_MAP`].
        pub const IMPORT_MAP_TAG: &str = #tag_html;
    }
}

/// The variant names for `elements` in [`#tag`](items) order.
pub(crate) fn element_variants(elements: &[Element]) -> Vec<Ident> {
    variants(elements.iter())
}

/// `MODULE` and `DEPENDENCIES` per element, the `tag` enum with one variant
/// per tag the file knows or depends on, and the `module_imports`,
/// `script_tags`, `fouc_css_for`, `head_tags` and `render_page` functions over
/// it; the client backends have no `tag` and skip these.
pub(crate) fn items(
    (elements, structs): (&[Element], &[Ident]),
    outside: &[&Element],
    tag: &Ident,
    import_map: Option<&LibraryImportMap<'_>>,
) -> TokenStream {
    let consts = elements.iter().zip(structs).map(|(element, name)| {
        let module = element.module.as_str();
        let dependencies = element.dependency_tags.iter().map(TagName::as_str);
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
    if rows.is_empty() {
        return empty_tag_items(tag);
    }
    let variants = variants(rows.iter().copied());
    let row_count = rows.len();
    let words = row_count.div_ceil(64);
    let indices: Vec<usize> = (0..row_count).collect();
    let (module_indices, module_count) = indexed_ids(rows.iter().map(|row| row.module.as_str()));
    let urls: Vec<String> = rows
        .iter()
        .map(|row| {
            import_map.and_then(|map| map.resolve_url(row.module.as_str())).unwrap_or_default()
        })
        .collect();
    let (url_indices, url_count) = indexed_ids(urls.iter().map(String::as_str));
    let names: Vec<&str> = rows.iter().map(|row| row.tag.as_str()).collect();
    let modules: Vec<&str> = rows.iter().map(|row| row.module.as_str()).collect();
    let dependencies = dependencies(&rows, &variants);
    let base_items = tag_enum_impl(
        tag,
        &TagRows {
            variants: &variants,
            names: &names,
            modules: &modules,
            urls: &urls,
            dependencies: &dependencies,
            indices: &indices,
            module_indices: &module_indices,
            url_indices: &url_indices,
            row_count,
            module_count,
            url_count,
            words,
        },
    );
    let free_fns = tag_free_fns(tag);
    let page = page_helpers(tag);
    quote! {
        #(#consts)*
        #base_items
        #free_fns
        #page
    }
}

fn indexed_ids<'a>(keys: impl Iterator<Item = &'a str>) -> (Vec<usize>, usize) {
    let mut ids = BTreeMap::<&str, usize>::new();
    let indices = keys
        .map(|key| {
            let next = ids.len();
            *ids.entry(key).or_insert(next)
        })
        .collect();
    (indices, ids.len())
}

fn empty_tag_items(tag: &Ident) -> TokenStream {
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

        /// [`IMPORT_MAP_TAG`], [`preload_tags`], an optional `<style>` block of
        /// [`fouc_css_for`], and [`script_tags`] for `tags`.
        #[must_use]
        pub fn head_tags(_tags: &[#tag]) -> String {
            IMPORT_MAP_TAG.to_owned()
        }

        /// Runs `render`, records every element tag formatted during it, and
        /// returns `(output, head_tags(&used))`.
        #[must_use]
        pub fn render_page<R>(render: impl FnOnce() -> R) -> (R, String) {
            (render(), IMPORT_MAP_TAG.to_owned())
        }
    }
}

struct TagRows<'a> {
    variants: &'a [Ident],
    names: &'a [&'a str],
    modules: &'a [&'a str],
    urls: &'a [String],
    dependencies: &'a [TokenStream],
    indices: &'a [usize],
    module_indices: &'a [usize],
    url_indices: &'a [usize],
    row_count: usize,
    module_count: usize,
    url_count: usize,
    words: usize,
}

fn tag_enum_impl(tag: &Ident, rows: &TagRows<'_>) -> TokenStream {
    let TagRows {
        variants,
        names,
        modules,
        urls,
        dependencies,
        indices,
        module_indices,
        url_indices,
        row_count,
        module_count,
        url_count,
        words,
    } = rows;
    let rules = names.iter().map(|name| Rule(name).to_string());
    let thread_local = tag_thread_local(tag, *words);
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

fn tag_thread_local(tag: &Ident, words: usize) -> TokenStream {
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

fn tag_free_fns(tag: &Ident) -> TokenStream {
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
                if url.is_empty() {
                    continue;
                }
                if let Some(url_seen @ false) = seen_urls.get_mut(tag.url_index()) {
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

fn page_helpers(tag: &Ident) -> TokenStream {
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

        /// [`IMPORT_MAP_TAG`], [`preload_tags`], an optional `<style>` block of
        /// [`fouc_css_for`], and [`script_tags`] for `tags`.
        #[must_use]
        pub fn head_tags(tags: &[#tag]) -> String {
            let preloads = preload_tags(tags);
            let css = fouc_css_for(tags);
            let scripts = script_tags(tags);
            if css.is_empty() {
                format!("{IMPORT_MAP_TAG}{preloads}{scripts}")
            } else {
                format!("{IMPORT_MAP_TAG}{preloads}<style>{css}</style>{scripts}")
            }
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

/// The variant of each row: its manifest name in `UpperCamelCase`, numbered
/// when two rows share one.
fn variants<'a>(rows: impl Iterator<Item = &'a Element>) -> Vec<Ident> {
    rows.scan(Names::default(), |taken, row| {
        Some(format_ident!("{}", taken.fresh(&pascal(row.manifest_tag.as_str()))))
    })
    .collect()
}

fn first_variants<'a>(
    rows: &[&'a Element],
    variants: &'a [Ident],
) -> BTreeMap<&'a TagName, &'a Ident> {
    rows.iter().zip(variants).fold(BTreeMap::new(), |mut index, (row, variant)| {
        index.entry(&row.tag).or_insert(variant);
        index
    })
}

/// Keep the first variant for each tag and skip undeclared dependencies.
/// Libraries without dependencies never need the index.
fn dependencies(rows: &[&Element], variants: &[Ident]) -> Vec<TokenStream> {
    let by_tag = LazyCell::new(|| first_variants(rows, variants));
    rows.iter()
        .map(|row| {
            let deps = row.dependency_tags.iter().filter_map(|tag| by_tag.get(tag));
            quote! { &[#(Self::#deps),*] }
        })
        .collect()
}
