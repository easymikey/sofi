//! Project source scanning for `--used` tree-shaking of Rust bindings and JS assets.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use proc_macro2::{TokenStream, TokenTree};
use sofi_codegen::ir::Element;
use sofi_types::{
    codegen::{DataAttributeName, Diagnostic, has_generated_header},
    element::TagName,
};

mod html;
mod maud;

/// Kind of project source file scanned for component mentions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// HTML or Jinja template markup.
    Html,
    /// Rust source (`.rs`), including Maud `html!`, identifiers, and quoted tags.
    Rust,
}

/// A project source file loaded into memory for `--used` analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    /// How the file contents should be parsed.
    pub kind: SourceKind,
    /// UTF-8 file contents.
    pub text: String,
}

/// Whether all source files were tokenized and scanned completely.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ScanCompleteness {
    #[default]
    Complete,
    Incomplete,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TokenContext {
    Normal,
    AfterTick,
}

/// Custom element tags and Rust identifiers discovered in project source files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsedMentions {
    tags: BTreeSet<String>,
    markup: BTreeSet<String>,
    idents: BTreeSet<String>,
    data_attributes: BTreeSet<String>,
    completeness: ScanCompleteness,
}

#[derive(Default)]
struct Scan {
    quoted: crate::Seen<String>,
    markup: crate::Seen<String>,
    idents: crate::Seen<String>,
    data_attributes: crate::Seen<String>,
    completeness: ScanCompleteness,
}

impl UsedMentions {
    /// Scans `src/**/*.rs`, templates under `templates/`, and `**/*.html` under `root`.
    /// Skips generated files. As with [`Self::scan_project_paths`],
    /// an incomplete scan disables pruning.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use sofi::used::UsedMentions;
    /// # fn select(elements: sofi::Elements) -> sofi::Elements {
    /// let mentions = UsedMentions::scan_project(".".as_ref());
    /// elements.used_in(Some(mentions.into()))
    /// # }
    /// ```
    #[must_use]
    pub fn scan_project(root: &Path) -> Self {
        Self::scan_project_paths(root, &[])
    }

    /// Scans the relative paths and globs in `scan`, or the default layout when empty.
    ///
    /// Missing scan targets and unmatched globs contribute no files. If traversal fails
    /// or a source cannot be read as UTF-8 within 64 MiB, [`crate::Elements::used_in`]
    /// keeps all otherwise selected components.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use sofi::used::UsedMentions;
    /// # fn select(elements: sofi::Elements) -> sofi::Elements {
    /// let paths = ["crates/*/src".into(), "views".into()];
    /// let mentions = UsedMentions::scan_project_paths(".".as_ref(), &paths);
    /// elements.used_in(Some(mentions.into()))
    /// # }
    /// ```
    #[must_use]
    pub fn scan_project_paths(root: &Path, scan: &[String]) -> Self {
        match crate::files::read::project_sources(root, scan) {
            Ok(files) => Self::scan(&files),
            Err(_) => Self { completeness: ScanCompleteness::Incomplete, ..Self::default() },
        }
    }

    /// Scans `files`, skipping files with Sofi's generated header on the first line.
    /// If a Rust file cannot be tokenized, mentions from other files remain
    /// available but pruning is disabled.
    #[must_use]
    pub fn scan(files: &[SourceFile]) -> Self {
        Self::scan_iter(files.iter())
    }

    pub(crate) fn scan_iter<'a>(files: impl Iterator<Item = &'a SourceFile>) -> Self {
        let scan = files.filter(|f| !is_generated(&f.text)).fold(Scan::default(), scan_file);
        Self {
            tags: scan.quoted.into_iter().chain(scan.markup.iter().cloned()).collect(),
            markup: scan.markup,
            idents: scan.idents,
            data_attributes: scan.data_attributes,
            completeness: scan.completeness,
        }
    }

    /// Discovered custom element tag names (lowercased).
    #[must_use]
    pub fn tags(&self) -> &BTreeSet<String> {
        &self.tags
    }

    /// Tags used in markup, rather than bare string literals that could be non-UI identifiers.
    #[cfg(feature = "build")]
    pub(crate) fn markup_tags(&self) -> &BTreeSet<String> {
        &self.markup
    }

    /// Discovered Rust identifiers (including builder names and catalog variants).
    #[must_use]
    pub fn idents(&self) -> &BTreeSet<String> {
        &self.idents
    }

    /// Discovered `data-*` attribute names from markup and Rust string literals.
    #[must_use]
    pub fn data_attributes(&self) -> &BTreeSet<String> {
        &self.data_attributes
    }

    fn matches_name(&self, tag: &str, struct_name: &str) -> bool {
        self.completeness == ScanCompleteness::Incomplete
            || self.tags.contains(tag)
            || self.idents.contains(struct_name)
    }

    /// Retains components mentioned by tag, struct or variant, or all if scanning was incomplete.
    pub(crate) fn matches(&self, tag: &str, struct_name: &str, variant_name: &str) -> bool {
        self.matches_name(tag, struct_name) || self.idents.contains(variant_name)
    }
}

/// Selects browser modules across libraries, following dependencies into other manifests.
///
/// # Errors
///
/// Returns [`crate::Errors`] if a manifest cannot be read or processed.
///
/// # Examples
///
/// ```no_run
/// # fn main() -> Result<(), sofi::Errors> {
/// use sofi::{maud::Elements, used::{UsedMentions, selected_module_specifiers}};
/// let mentions = UsedMentions::scan_project(".".as_ref());
/// let libraries = [Elements::new("cards.json"), Elements::new("icons.json")];
/// let modules = selected_module_specifiers(&libraries, mentions.into())?;
/// # Ok(())
/// # }
/// ```
#[cfg(feature = "build")]
#[doc(hidden)]
pub fn selected_module_specifiers(
    libraries: &[crate::maud::Elements],
    mentions: std::sync::Arc<UsedMentions>,
) -> Result<Vec<String>, crate::Errors> {
    if let [library] = libraries {
        return library.clone().used_in(Some(mentions)).selected_module_specifiers();
    }
    let sources = libraries.iter().filter_map(|library| {
        let empty = |error: &crate::Error| matches!(error, crate::Error::NothingSelected { .. });
        match crate::plan::elements::usage_source(library) {
            Ok(source) => Some(Ok(source)),
            Err(errors) if errors.iter().all(empty) => None,
            Err(errors) => Some(Err(errors)),
        }
    });
    let (roots, names, dependencies) = sources.collect::<Result<(Vec<_>, Vec<_>, Vec<_>), _>>()?;
    // Dependency-only rows follow the named roots so they cannot seed the traversal.
    let elements: Vec<_> = roots.into_iter().chain(dependencies).flatten().collect();
    let reached = reachable_tags(&elements, names.into_iter().flatten(), &mentions);
    Ok(elements
        .iter()
        .filter(|el| reached.contains(el.tag.as_str()))
        .map(|el| el.module.as_str().to_owned())
        .collect())
}

/// Closes named roots matching `mentions` transitively over `dependency_tags`.
pub(crate) fn reachable_tags(
    elements: &[Element],
    names: impl Iterator<Item = (String, String)>,
    mentions: &UsedMentions,
) -> BTreeSet<String> {
    let mut frontier: BTreeSet<_> = elements
        .iter()
        .zip(names)
        .filter(|(el, (struct_name, variant))| {
            mentions.matches(el.tag.as_str(), struct_name, variant)
        })
        .map(|(el, _)| &el.tag)
        .collect();
    if frontier.is_empty() {
        return BTreeSet::new();
    }
    let mut visited = frontier.clone();
    // Different libraries may contribute distinct dependencies for the same tag.
    let by_tag: BTreeMap<_, _> = elements
        .iter()
        .enumerate()
        .filter(|(_, el)| !el.dependency_tags.is_empty())
        .map(|(idx, el)| ((&el.tag, idx), &el.dependency_tags))
        .collect();
    while !frontier.is_empty() {
        frontier = frontier
            .into_iter()
            .flat_map(|tag| by_tag.range((tag, 0)..=(tag, usize::MAX)))
            .flat_map(|(_, dependencies)| dependencies.iter())
            .filter(|&tag| crate::record(&mut visited, tag))
            .collect();
    }
    elements.iter().filter(|el| visited.contains(&el.tag)).map(|el| el.tag.to_string()).collect()
}

/// Returns [`Diagnostic::UnusedDataAttribute`] for each configured name absent from complete scans.
#[must_use]
pub fn unused_data_attributes(
    configured: &BTreeSet<DataAttributeName>,
    mentions: &UsedMentions,
) -> Vec<Diagnostic> {
    if mentions.completeness == ScanCompleteness::Incomplete {
        return Vec::new();
    }
    configured
        .iter()
        .filter(|name| !mentions.data_attributes.contains(name.as_str()))
        .cloned()
        .map(|name| Diagnostic::UnusedDataAttribute { name })
        .collect()
}

fn is_generated(text: &str) -> bool {
    text.lines().next().is_some_and(|line| has_generated_header(line.trim_start().as_bytes()))
}

fn scan_file(mut mentions: Scan, file: &SourceFile) -> Scan {
    match file.kind {
        SourceKind::Html => html::scan(&file.text, &mut mentions),
        SourceKind::Rust => scan_rust(&file.text, &mut mentions),
    }
    mentions
}

fn record_tag(mentions: &mut Scan, name: String) {
    if is_custom_tag(&name) {
        crate::record(&mut mentions.markup, name);
    }
}

fn record_attribute(mentions: &mut Scan, name: String) {
    if name.starts_with("data-") {
        crate::record(&mut mentions.data_attributes, name);
    }
}

fn is_custom_tag(name: &str) -> bool {
    name.contains('-') && name.parse::<TagName>().is_ok()
}

fn scan_rust(text: &str, mentions: &mut Scan) {
    let Ok(stream) = text.parse::<TokenStream>() else {
        // Missing mentions are not evidence of unused components in an unfinished file.
        mentions.completeness = ScanCompleteness::Incomplete;
        return;
    };
    maud::scan(stream, mentions);
}

// A tick marks the next identifier as a lifetime or label, not a component.
fn scan_token(token: TokenTree, context: TokenContext, mentions: &mut Scan) -> TokenContext {
    match token {
        TokenTree::Ident(ident) if context == TokenContext::Normal => {
            let name = ident.to_string();
            crate::record(
                &mut mentions.idents,
                name.strip_prefix("r#").map(str::to_owned).unwrap_or(name),
            );
        }
        TokenTree::Literal(literal) => collect_literal(&literal, mentions),
        TokenTree::Punct(punct) if punct.as_char() == '\'' => return TokenContext::AfterTick,
        TokenTree::Group(_) | TokenTree::Ident(_) | TokenTree::Punct(_) => {}
    }
    TokenContext::Normal
}

fn collect_literal(literal: &proc_macro2::Literal, mentions: &mut Scan) {
    let Some(text) = string_value(literal) else { return };
    html::scan(&text, mentions);
    if is_custom_tag(&text) {
        crate::record(&mut mentions.quoted, text.clone());
    }
    record_attribute(mentions, text);
}

// proc_macro2 has already validated the token. Only decode Rust strings, not
// byte strings, C strings, character literals or numbers.
pub(crate) fn string_value(literal: &proc_macro2::Literal) -> Option<String> {
    let token = literal.to_string();
    if let Some(raw) = token.strip_prefix('r') {
        let (hashes, body) = raw.split_once('"')?;
        let (text, _) = body.rsplit_once('"')?;
        return hashes.bytes().all(|b| b == b'#').then(|| text.replace("\r\n", "\n"));
    }
    let (body, _) = token.strip_prefix('"')?.rsplit_once('"')?;
    let mut chars = body.chars().peekable();
    std::iter::from_fn(|| {
        let ch = chars.find(|&c| c != '\r')?;
        Some(decode(ch, &mut chars))
    })
    .filter_map(Result::transpose)
    .collect::<Result<String, ()>>()
    .ok()
}

fn decode(
    ch: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Result<Option<char>, ()> {
    if ch != '\\' {
        return Ok(Some(ch));
    }
    if chars.next_if(|c| matches!(c, '\n' | '\r')).is_none() {
        return escape(chars).map(Some).ok_or(());
    }
    while chars.next_if(|c| matches!(c, ' ' | '\t' | '\n' | '\r')).is_some() {}
    Ok(None)
}

fn escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<char> {
    Some(match chars.next()? {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        '0' => '\0',
        c @ ('\\' | '"' | '\'') => c,
        'x' => char::from_u32(chars.next()?.to_digit(16)? * 16 + chars.next()?.to_digit(16)?)?,
        'u' => {
            chars.next_if_eq(&'{')?;
            let digits: String =
                chars.by_ref().take_while(|&c| c != '}').filter(|&c| c != '_').collect();
            char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use crate::used::{SourceFile, SourceKind, UsedMentions, reachable_tags};

    #[cfg(feature = "build")]
    #[rstest::rstest]
    #[case::builder(None, "CardPanel")]
    #[case::variant(None, "XCardPanel2")]
    #[case::after_pruning(Some("CardPanel"), "XCardPanel2")]
    fn cross_library_selection_keeps_variant_numbers_and_script_dependencies(
        #[case] prior: Option<&str>,
        #[case] ident: &str,
    ) {
        use crate::{maud::Elements, used::selected_module_specifiers};

        let mentions = |name: &str| {
            UsedMentions::scan(&[SourceFile { kind: SourceKind::Rust, text: name.to_owned() }])
                .into()
        };
        let cards = Elements::from_manifest_json(
            r#"{"modules":[
                {"path":"other.js","declarations":[{"name":"Other","customElement":true,"tagName":"x_card-panel"}]},
                {"path":"card.js","declarations":[{"name":"Card","customElement":true,"tagName":"x-card-panel","dependencies":["kit-icon"]}]}
            ]}"#,
        )
        .strip_prefix("x-")
        .used_in(prior.map(mentions));
        let icons = Elements::from_manifest_json(
            r#"{"modules":[
                {"path":"icon.js","declarations":[{"name":"Icon","customElement":true,"tagName":"kit-icon","dependencies":["kit-base"]}]},
                {"path":"base.js","declarations":[{"name":"Base","customElement":true,"tagName":"kit-base"}]}
            ]}"#,
        )
        .only(["kit-icon".parse().unwrap()]);
        let modules = selected_module_specifiers(&[cards, icons], mentions(ident)).unwrap();
        assert_eq!(modules, ["card.js", "icon.js", "base.js"]);
    }

    #[rstest::rstest]
    #[case::nested_raw_and_unicode(
        r#"{ [(r#SlPanel, Кнопка, "sl\u{2d}panel")] }"#,
        &["SlPanel", "Кнопка"], &["sl-panel"]
    )]
    #[case::escaped_backslash_and_hex(
        r#"("\\", "<sl\x2dcard>", "sl-\\u{62}ad")"#,
        &[], &["sl-card"]
    )]
    #[case::docs_and_lifetimes(
        "//! <sl-inner>\n/// <sl-outer>\n/** <sl-block> */ &'SlFake SlReal",
        &["SlReal"], &[]
    )]
    #[case::explicit_attribute_after_comment(
        "/*! <sl-inner> */ /// <sl-outer>\n#[doc = \"<sl-explicit>\"]",
        &[], &[]
    )]
    #[case::quoted_attribute_and_splice(
        r#"html! { sl-panel "style"=[style] { (value) } }"#,
        &["html", "sl", "panel", "style", "value"], &["sl-panel"]
    )]
    #[case::quoted_fragment(
        r#"html! { "text" sl - /* gap */ "but\x74on" data-"id"="ok" {} }"#,
        &["html", "sl", "data"], &["sl-button"]
    )]
    #[case::spaced_tag("html! { sl - button {} }", &["html", "sl", "button"], &["sl-button"])]
    #[case::commented_tag("html! { sl-/* gap */button {} }", &["html", "sl", "button"], &["sl-button"])]
    #[case::inert_and_nested_templates(
        "stringify!(html! { x-inert { r#SlRaw } }); html! { x-live { (html! { x-inner; }) } }",
        &["stringify", "html", "x", "inert", "SlRaw", "live", "inner"], &["x-live", "x-inner"]
    )]
    #[case::macro_definition_literals(
        r#"macro_rules! example { () => { html! { x-hidden { "x-quoted" } } } }"#,
        &["macro_rules", "example", "html", "x", "hidden"], &["x-quoted"]
    )]
    #[case::maud_comments(
        "/* é */ html! { /// sl-doc {}\n // sl-fake {}\n /* /* 🦀 */ sl-other {} */ sl-real {} }",
        &["html", "sl", "real"], &["sl-real"]
    )]
    fn rust_mentions(#[case] source: &str, #[case] idents: &[&str], #[case] tags: &[&str]) {
        let mentions =
            UsedMentions::scan(&[SourceFile { kind: SourceKind::Rust, text: source.to_owned() }]);
        assert_eq!(mentions.idents(), &idents.iter().copied().map(String::from).collect());
        assert_eq!(mentions.tags(), &tags.iter().copied().map(String::from).collect());
    }

    #[rstest::rstest]
    #[case::html_raw_text_and_quoted_values(
        SourceKind::Html,
        "<X-A.b></X-A.b><my-élément DATA-ID='> <x-value> data-missed'></my-élément>
           <SCRIPT></scripture><x-hidden data-hidden></ScRiPt><x-after>
           <style><x-hidden></STYLE ><!-- <x-ignored> --><x-last data-end/>",
        &["x-a.b", "my-élément", "x-after", "x-last"], &["data-id", "data-end"]
    )]
    #[case::component_props_and_children(
        SourceKind::Rust,
        r#"html! {
            custom-card style={ font-size: "1em"; }
                title={ sl-icon; }
                actions={ kit-row item={ sl-action data-item; }; }
            { sl-body; }
            div title={ sl-ignored; };
        }"#,
        &["custom-card", "sl-icon", "kit-row", "sl-action", "sl-body"], &["data-item"]
    )]
    #[case::dynamic_attributes_and_shorthands(
        SourceKind::Rust,
        r##"html! {
            x-if.cta #button[active] data-"i\x64"=@if a { "A" } @else if b { "B" } @else { "C" };
            x-match label=@match value { true => "yes", false => "no" };
            x-flag disabled?[enabled] data-r#"flag"#[ok] { @let x = 1; x-child; }
        }"##,
        &["x-if", "x-match", "x-flag", "x-child"], &["data-id", "data-flag"]
    )]
    #[case::live_invocations(
        SourceKind::Rust,
        r##"
            let _ = r#"ui::html! { x-string {} }"#;
            something_html! { x-other {} }
            stringify!(ui::html! { x-quoted data-inert {} });
            ui::html ! { x-outer { (b::html ! { x-inner data-child {} }) } }
            sofi::maud_html ! (crate::kit; x-direct {});
            if !(ui::html! { x-condition {} }.0.is_empty()) {}
            consume!([maud::html! { x-native {} }]);
            macro_rules! inert { () => { html! { x-definition {} } } }
        "##,
        &["x-outer", "x-inner", "x-direct", "x-condition", "x-native"], &["data-child"]
    )]
    fn markup_mentions(
        #[case] kind: SourceKind,
        #[case] text: &str,
        #[case] tags: &[&str],
        #[case] data: &[&str],
    ) {
        let mentions = UsedMentions::scan(&[SourceFile { kind, text: text.to_owned() }]);
        assert_eq!(mentions.tags(), &tags.iter().copied().map(String::from).collect());
        assert_eq!(mentions.data_attributes(), &data.iter().copied().map(String::from).collect());
    }

    #[rstest::rstest]
    #[case::original("<x-a>", SourceKind::Html)]
    #[case::builder("First", SourceKind::Rust)]
    #[case::variant("XA", SourceKind::Rust)]
    fn pruning_closes_each_kind_of_seed_over_cycles(
        #[case] source: &str,
        #[case] kind: SourceKind,
    ) {
        let manifest = serde_json::from_str(
            r#"{"modules":[{"path":"a.js","declarations":[
            {"name":"First","customElement":true,"tagName":"x-a","dependencies":["x-b"]},
            {"name":"Second","customElement":true,"tagName":"x-b","dependencies":["x-a"]},
            {"name":"Other","customElement":true,"tagName":"x-c"}
        ]}]}"#,
        )
        .unwrap();
        let (elements, _) = crate::model::from_manifest::elements(&manifest, None);
        let mentions = UsedMentions::scan(&[SourceFile { kind, text: source.into() }]);
        let kept = reachable_tags(
            &elements,
            [("First", "XA"), ("Second", "XB"), ("Other", "XC")]
                .into_iter()
                .map(|(builder, variant)| (builder.into(), variant.into())),
            &mentions,
        );
        assert_eq!(kept, BTreeSet::from(["x-a".into(), "x-b".into()]));
    }

    #[test]
    fn incomplete_rust_disables_pruning_but_keeps_mentions_from_other_files() {
        let files = [
            SourceFile { kind: SourceKind::Rust, text: "SlFirst".into() },
            SourceFile { kind: SourceKind::Rust, text: "fn unfinished(".into() },
            SourceFile { kind: SourceKind::Html, text: "<sl-next><sl-next>".into() },
        ];
        let mentions = UsedMentions::scan(&files);
        assert_eq!(mentions.idents(), &BTreeSet::from(["SlFirst".into()]));
        assert_eq!(mentions.tags(), &BTreeSet::from(["sl-next".into()]));
        assert!(mentions.matches("x-other", "XOther", "Other"));
    }

    #[test]
    fn scans_html_maud_quoted_tags_and_idents_skipping_generated_and_comments() {
        let files = [
            SourceFile {
                kind: SourceKind::Html,
                text: "<div><sl-card><sl-badge></sl-badge></sl-card></div>".to_owned(),
            },
            SourceFile {
                kind: SourceKind::Rust,
                text: r##"
                    // SlIgnored should not appear in line comment
                    /* SlAlsoIgnored <sl-commented> */
                    use ui::SlButton;
                    fn view() {
                        let _ = ui::html! { ui-input {} };
                        let _ = sofi::maud_html!(crate::ui; ui-panel {});
                        let _ = html! { sl-drawer { "hi" } };
                        let _ = "sl-alert";
                        let _ = r#"sl-raw-tag"#;
                        let quote = '"'; // SlIgnoredAfterChar <sl-ignored-after-char>
                        let slash = '/'; // AlsoIgnoredAfterChar
                        let escaped = '\''; // SlAfterEscapedChar
                        let _ = (quote, slash, escaped);
                    }
                "##
                .to_owned(),
            },
            SourceFile {
                kind: SourceKind::Rust,
                text: "// Generated by sofi from custom-elements.json.\npub struct SlNever;\n"
                    .to_owned(),
            },
            SourceFile {
                kind: SourceKind::Rust,
                text: "// Generated by sofia\npub struct SlOther;\n".to_owned(),
            },
        ];
        let mentions = UsedMentions::scan(&files);
        assert!(mentions.tags().contains("sl-card"));
        assert!(mentions.tags().contains("sl-badge"));
        assert!(mentions.tags().contains("ui-input"));
        assert!(mentions.tags().contains("ui-panel"));
        assert!(mentions.tags().contains("sl-drawer"));
        assert!(mentions.tags().contains("sl-alert"));
        assert!(mentions.tags().contains("sl-raw-tag"));
        assert!(!mentions.tags().contains("sl-commented"));
        assert!(!mentions.tags().contains("sl-ignored-after-char"));
        assert!(mentions.idents().contains("SlButton"));
        assert!(!mentions.idents().contains("SlIgnored"));
        assert!(!mentions.idents().contains("SlAlsoIgnored"));
        assert!(!mentions.idents().contains("SlIgnoredAfterChar"));
        assert!(!mentions.idents().contains("AlsoIgnoredAfterChar"));
        assert!(!mentions.idents().contains("SlAfterEscapedChar"));
        assert!(!mentions.idents().contains("SlNever"));
        assert!(mentions.idents().contains("SlOther"));
    }

    #[test]
    fn scans_data_attributes_from_html_maud_and_literals_skipping_incomplete_scans() {
        let configured: BTreeSet<sofi_types::codegen::DataAttributeName> =
            ["data-confirm", "data-id", "data-attr", "data-unused"]
                .into_iter()
                .map(|name| name.parse().unwrap())
                .collect();
        let complete = UsedMentions::scan(&[
            SourceFile {
                kind: SourceKind::Html,
                text: r#"<div data-confirm="yes"></div>"#.to_owned(),
            },
            SourceFile {
                kind: SourceKind::Rust,
                text: r#"
                    fn view(flag: bool) {
                        let _ = kit::html! { x-card data-id="1"; };
                        let _ = sofi::maud_html!(crate::ui; div data-confirm[flag] {});
                        let _ = ui::SlButton::new().attr("data-attr", "ok");
                    }
                "#
                .to_owned(),
            },
        ]);
        assert_eq!(
            complete.data_attributes(),
            &BTreeSet::from(["data-attr".into(), "data-confirm".into(), "data-id".into()])
        );
        let unused = crate::used::unused_data_attributes(&configured, &complete);
        assert_eq!(
            unused,
            vec![sofi_types::codegen::Diagnostic::UnusedDataAttribute {
                name: "data-unused".parse().unwrap(),
            }]
        );

        let incomplete = UsedMentions::scan(&[SourceFile {
            kind: SourceKind::Rust,
            text: "fn broken(".to_owned(),
        }]);
        assert_eq!(crate::used::unused_data_attributes(&configured, &incomplete), Vec::new());
    }
}
