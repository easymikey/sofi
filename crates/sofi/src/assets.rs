//! Zero-dependency helpers for serving embedded static assets with HTTP caching.
//!
//! Downstream web applications can use [`AssetTable`] alongside `include_bytes!`
//! without pulling parser, minifier, or web-framework crates into their build
//! graph (`sofi = { default-features = false }`).
//!
//! # Examples
//!
//! ```
//! use sofi::assets::{
//!     AssetResponse, AssetTable, EmbeddedAsset, IMMUTABLE_CACHE_CONTROL,
//!     content_type_for_path,
//! };
//!
//! const ASSETS: AssetTable<'static> = AssetTable::new(&[EmbeddedAsset::new(
//!     "app.js",
//!     "text/javascript; charset=utf-8",
//!     b"console.log('ready');",
//!     r#"W/"0.1.0-app.js""#,
//! )]);
//!
//! assert_eq!(content_type_for_path("styles/main.css"), "text/css; charset=utf-8");
//!
//! match ASSETS.resolve("/app.js", Some(r#"W/"0.1.0-app.js""#)) {
//!     Some(AssetResponse::NotModified { etag, cache_control }) => {
//!         assert_eq!(etag, r#"W/"0.1.0-app.js""#);
//!         assert_eq!(cache_control, IMMUTABLE_CACHE_CONTROL);
//!     }
//!     _ => panic!("expected 304 Not Modified"),
//! }
//! ```

use core::ops::ControlFlow;
use std::{ffi::OsStr, path::Path};

/// `Cache-Control` header value for versioned or content-addressed immutable assets.
pub const IMMUTABLE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

/// A static asset embedded directly into the binary.
///
/// # Examples
///
/// ```
/// use sofi::assets::EmbeddedAsset;
///
/// const CSS: EmbeddedAsset = EmbeddedAsset::new(
///     "theme.css",
///     "text/css; charset=utf-8",
///     b"body { margin: 0; }",
///     r#"W/"1.0.0-theme.css""#,
/// );
/// assert_eq!(CSS.path, "theme.css");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddedAsset {
    /// Request path used to look up the asset (with or without a leading `/`).
    pub path: &'static str,
    /// HTTP `Content-Type` header value.
    pub content_type: &'static str,
    /// Raw embedded asset payload.
    pub bytes: &'static [u8],
    /// Precomputed HTTP `ETag` header value (strong `"..."` or weak `W/"..."`).
    pub etag: &'static str,
}

impl EmbeddedAsset {
    /// Creates an [`EmbeddedAsset`] descriptor.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi::assets::EmbeddedAsset;
    ///
    /// const ICON: EmbeddedAsset = EmbeddedAsset::new(
    ///     "logo.svg",
    ///     "image/svg+xml",
    ///     b"<svg/>",
    ///     r#""logo-v1""#,
    /// );
    /// assert_eq!(ICON.content_type, "image/svg+xml");
    /// ```
    #[must_use]
    pub const fn new(
        path: &'static str,
        content_type: &'static str,
        bytes: &'static [u8],
        etag: &'static str,
    ) -> Self {
        Self { path, content_type, bytes, etag }
    }
}

/// Resolution of an embedded asset lookup against an optional `If-None-Match` header.
///
/// # Examples
///
/// ```
/// use sofi::assets::{AssetResponse, AssetTable, EmbeddedAsset};
///
/// const TABLE: AssetTable<'static> = AssetTable::new(&[EmbeddedAsset::new(
///     "app.js",
///     "text/javascript; charset=utf-8",
///     b"export {};",
///     r#""v1""#,
/// )]);
///
/// assert!(matches!(TABLE.resolve("/app.js", None), Some(AssetResponse::Ok { .. })));
/// assert!(matches!(
///     TABLE.resolve("/app.js", Some(r#""v1""#)),
///     Some(AssetResponse::NotModified { .. })
/// ));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetResponse<'a> {
    /// The client's `If-None-Match` header matched the asset's `ETag` (`304 Not Modified`).
    NotModified {
        /// The matching `ETag` value to echo in the response.
        etag: &'a str,
        /// The `Cache-Control` header value.
        cache_control: &'static str,
    },
    /// No `If-None-Match` tag matched; serve the asset body (`200 OK`).
    Ok {
        /// The `Content-Type` header value.
        content_type: &'a str,
        /// The `ETag` header value.
        etag: &'a str,
        /// The `Cache-Control` header value.
        cache_control: &'static str,
        /// The embedded asset payload.
        bytes: &'a [u8],
    },
}

/// Read-only lookup table over a slice of [`EmbeddedAsset`] entries.
///
/// # Examples
///
/// ```
/// use sofi::assets::{AssetTable, EmbeddedAsset};
///
/// const TABLE: AssetTable<'static> = AssetTable::new(&[EmbeddedAsset::new(
///     "app.css",
///     "text/css; charset=utf-8",
///     b"body{}",
///     r#"W/"0.1.0-app.css""#,
/// )]);
///
/// assert!(TABLE.get("/app.css").is_some());
/// assert!(TABLE.get("app.css").is_some());
/// assert!(TABLE.get("/missing.css").is_none());
/// ```
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AssetTable<'a> {
    assets: &'a [EmbeddedAsset],
}

impl<'a> AssetTable<'a> {
    /// Wraps a static or borrowed slice of [`EmbeddedAsset`] definitions.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi::assets::AssetTable;
    ///
    /// const EMPTY: AssetTable<'static> = AssetTable::new(&[]);
    /// assert!(EMPTY.get("anything.js").is_none());
    /// ```
    #[must_use]
    pub const fn new(assets: &'a [EmbeddedAsset]) -> Self {
        Self { assets }
    }

    /// Finds an embedded asset by `path`, ignoring an optional single leading `/`.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi::assets::{AssetTable, EmbeddedAsset};
    ///
    /// const TABLE: AssetTable<'static> = AssetTable::new(&[EmbeddedAsset::new(
    ///     "bundle.js",
    ///     "text/javascript; charset=utf-8",
    ///     b"console.log(1);",
    ///     r#""abc""#,
    /// )]);
    ///
    /// assert_eq!(TABLE.get("/bundle.js").map(|a| a.bytes), Some(&b"console.log(1);"[..]));
    /// ```
    #[must_use]
    pub fn get(&self, path: &str) -> Option<&'a EmbeddedAsset> {
        let normalized = normalize_path(path);
        self.assets.iter().find(|asset| normalize_path(asset.path) == normalized)
    }

    /// Resolves `path` and checks an optional `If-None-Match` header value.
    ///
    /// Leading `/` differences between the stored [`EmbeddedAsset::path`] and `path`
    /// are normalized. Returns [`AssetResponse::NotModified`] when `if_none_match`
    /// matches per [`matches_if_none_match`], [`AssetResponse::Ok`] when the asset
    /// exists without a match, or `None` when no asset matches `path`.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi::assets::{AssetResponse, AssetTable, EmbeddedAsset, IMMUTABLE_CACHE_CONTROL};
    ///
    /// const TABLE: AssetTable<'static> = AssetTable::new(&[EmbeddedAsset::new(
    ///     "app.js",
    ///     "text/javascript; charset=utf-8",
    ///     b"export const ok = true;",
    ///     r#"W/"1.0.0-app.js""#,
    /// )]);
    ///
    /// let hit = TABLE.resolve("/app.js", Some(r#""other", W/"1.0.0-app.js""#));
    /// assert_eq!(
    ///     hit,
    ///     Some(AssetResponse::NotModified {
    ///         etag: r#"W/"1.0.0-app.js""#,
    ///         cache_control: IMMUTABLE_CACHE_CONTROL,
    ///     })
    /// );
    /// ```
    #[must_use]
    pub fn resolve(&self, path: &str, if_none_match: Option<&str>) -> Option<AssetResponse<'a>> {
        self.get(path).map(|asset| asset_response(asset, if_none_match))
    }
}

/// Formats a weak HTTP `ETag` value (`W/"<version>-<name>"`) for a versioned asset.
///
/// # Examples
///
/// ```
/// use sofi::assets::weak_etag;
///
/// assert_eq!(weak_etag("0.6.1", "app.js"), r#"W/"0.6.1-app.js""#);
/// ```
#[must_use]
pub fn weak_etag(version: &str, name: &str) -> String {
    format!(r#"W/"{version}-{name}""#)
}

/// Checks whether an `If-None-Match` header value matches `etag` per RFC 9110.
///
/// Supports wildcard `*`, comma-separated entity-tag lists (ignoring commas
/// inside quoted opaque-tags), and weak comparison (`W/` prefix on either side).
///
/// # Examples
///
/// ```
/// use sofi::assets::matches_if_none_match;
///
/// assert!(matches_if_none_match(r#""old", W/"v1""#, r#""v1""#));
/// assert!(matches_if_none_match("*", r#"W/"v1""#));
/// assert!(!matches_if_none_match(r#""v0", "v2""#, r#""v1""#));
/// ```
#[must_use]
pub fn matches_if_none_match(header_value: &str, etag: &str) -> bool {
    let target = strip_weak_prefix(etag.as_bytes());
    entity_tags(header_value.as_bytes()).any(|candidate| matches_candidate(candidate, target))
}

/// Infers an HTTP `Content-Type` header value from a file path's extension.
///
/// Covers `.js`, `.mjs`, `.cjs`, `.css`, `.svg`, `.png`, `.jpg`, `.jpeg`,
/// `.webp`, `.woff2`, `.json`, `.map`, and `.txt` case-insensitively, falling
/// back to `application/octet-stream`.
///
/// # Examples
///
/// ```
/// use sofi::assets::content_type_for_path;
///
/// assert_eq!(content_type_for_path("/static/app.mjs"), "text/javascript; charset=utf-8");
/// assert_eq!(content_type_for_path("fonts/inter.woff2"), "font/woff2");
/// assert_eq!(content_type_for_path("archive.bin"), "application/octet-stream");
/// ```
#[must_use]
pub fn content_type_for_path(path: &str) -> &'static str {
    let ext = Path::new(path).extension().and_then(OsStr::to_str).unwrap_or_default();
    match ext.to_ascii_lowercase().as_str() {
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "json" | "map" => "application/json",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn normalize_path(path: &str) -> &str {
    path.strip_prefix('/').unwrap_or(path)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuoteState {
    Outside,
    Inside,
}

fn entity_tags(header: &[u8]) -> impl Iterator<Item = &[u8]> {
    core::iter::successors(split_entity_tag(header), |&(_, rest)| split_entity_tag(rest))
        .map(|(tag, _)| tag.trim_ascii())
        .filter(|tag| !tag.is_empty())
}

fn split_entity_tag(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let trimmed = bytes.trim_ascii_start();
    if trimmed.is_empty() {
        return None;
    }
    Some(
        find_unquoted_comma(trimmed)
            .and_then(|idx| trimmed.split_at_checked(idx))
            .map(|(head, tail)| (head, tail.strip_prefix(b",").unwrap_or(tail)))
            .unwrap_or((trimmed, &[])),
    )
}

fn find_unquoted_comma(bytes: &[u8]) -> Option<usize> {
    match bytes.iter().enumerate().try_fold(QuoteState::Outside, |state, (idx, &byte)| {
        match (state, byte) {
            (QuoteState::Outside, b'"') => ControlFlow::Continue(QuoteState::Inside),
            (QuoteState::Inside, b'"') => ControlFlow::Continue(QuoteState::Outside),
            (QuoteState::Outside, b',') => ControlFlow::Break(idx),
            _ => ControlFlow::Continue(state),
        }
    }) {
        ControlFlow::Break(idx) => Some(idx),
        ControlFlow::Continue(_) => None,
    }
}

fn asset_response<'a>(asset: &'a EmbeddedAsset, if_none_match: Option<&str>) -> AssetResponse<'a> {
    if_none_match
        .filter(|header| matches_if_none_match(header, asset.etag))
        .map(|_| AssetResponse::NotModified {
            etag: asset.etag,
            cache_control: IMMUTABLE_CACHE_CONTROL,
        })
        .unwrap_or(AssetResponse::Ok {
            content_type: asset.content_type,
            etag: asset.etag,
            cache_control: IMMUTABLE_CACHE_CONTROL,
            bytes: asset.bytes,
        })
}

fn matches_candidate(candidate: &[u8], target: &[u8]) -> bool {
    candidate == b"*" || (!target.is_empty() && strip_weak_prefix(candidate) == target)
}

fn strip_weak_prefix(etag: &[u8]) -> &[u8] {
    etag.strip_prefix(b"W/").unwrap_or(etag)
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::assets::{
        AssetResponse, AssetTable, EmbeddedAsset, IMMUTABLE_CACHE_CONTROL, content_type_for_path,
        matches_if_none_match, weak_etag,
    };

    const APP_JS: EmbeddedAsset = EmbeddedAsset::new(
        "app.js",
        "text/javascript; charset=utf-8",
        b"console.log('app');",
        r#"W/"0.1.0-app.js""#,
    );

    const STYLES_CSS: EmbeddedAsset = EmbeddedAsset::new(
        "/styles/theme.css",
        "text/css; charset=utf-8",
        b":root { color-scheme: light; }",
        r#""css-hash-1""#,
    );

    const TABLE: AssetTable<'static> = AssetTable::new(&[APP_JS, STYLES_CSS]);

    #[test]
    fn resolves_200_ok_when_if_none_match_is_absent_or_mismatched() {
        assert_eq!(
            TABLE.resolve("app.js", None),
            Some(AssetResponse::Ok {
                content_type: "text/javascript; charset=utf-8",
                etag: r#"W/"0.1.0-app.js""#,
                cache_control: IMMUTABLE_CACHE_CONTROL,
                bytes: b"console.log('app');",
            })
        );
        assert_eq!(
            TABLE.resolve("/app.js", Some(r#""stale-tag""#)),
            Some(AssetResponse::Ok {
                content_type: "text/javascript; charset=utf-8",
                etag: r#"W/"0.1.0-app.js""#,
                cache_control: IMMUTABLE_CACHE_CONTROL,
                bytes: b"console.log('app');",
            })
        );
    }

    #[test]
    fn resolves_304_not_modified_for_exact_weak_list_and_wildcard_etags() {
        let expected = Some(AssetResponse::NotModified {
            etag: r#"W/"0.1.0-app.js""#,
            cache_control: IMMUTABLE_CACHE_CONTROL,
        });
        assert_eq!(TABLE.resolve("/app.js", Some(r#"W/"0.1.0-app.js""#)), expected);
        assert_eq!(TABLE.resolve("app.js", Some(r#""0.1.0-app.js""#)), expected);
        assert_eq!(
            TABLE.resolve("/app.js", Some(r#""miss,with-comma", W/"0.1.0-app.js""#)),
            expected
        );
        assert_eq!(TABLE.resolve("app.js", Some("*")), expected);

        let expected_css = Some(AssetResponse::NotModified {
            etag: r#""css-hash-1""#,
            cache_control: IMMUTABLE_CACHE_CONTROL,
        });
        assert_eq!(TABLE.resolve("styles/theme.css", Some(r#"W/"css-hash-1""#)), expected_css);
        assert_eq!(TABLE.resolve("/styles/theme.css", Some(" * ")), expected_css);
    }

    #[test]
    fn normalizes_optional_leading_slash_and_returns_none_for_missing_paths() {
        assert_eq!(TABLE.get("app.js"), Some(&APP_JS));
        assert_eq!(TABLE.get("/app.js"), Some(&APP_JS));
        assert_eq!(TABLE.get("styles/theme.css"), Some(&STYLES_CSS));
        assert_eq!(TABLE.get("/styles/theme.css"), Some(&STYLES_CSS));

        assert_eq!(TABLE.get("//app.js"), None);
        assert_eq!(TABLE.resolve("/missing.js", None), None);
        assert_eq!(TABLE.resolve("/missing.js", Some("*")), None);
        assert_eq!(TABLE.resolve("", None), None);
    }

    #[test]
    fn matches_if_none_match_respects_quotes_whitespace_and_weak_tags() {
        assert!(matches_if_none_match(r#""v1""#, r#""v1""#));
        assert!(matches_if_none_match(r#"W/"v1""#, r#""v1""#));
        assert!(matches_if_none_match(r#""v1""#, r#"W/"v1""#));
        assert!(matches_if_none_match(r#"W/"v1""#, r#"W/"v1""#));
        assert!(matches_if_none_match(r#" "a,b" , W/"v1" , "c" "#, r#""v1""#));
        assert!(matches_if_none_match(r#""a,b""#, r#""a,b""#));
        assert!(matches_if_none_match("*", r#""v1""#));

        assert!(!matches_if_none_match("", r#""v1""#));
        assert!(!matches_if_none_match("", ""));
        assert!(!matches_if_none_match("   ", r#""v1""#));
        assert!(!matches_if_none_match(r#""miss,with-comma""#, r#""miss""#));
        assert!(!matches_if_none_match(r#""miss,with-comma""#, r#""with-comma""#));
        assert!(!matches_if_none_match(r#"w/"v1""#, r#""v1""#));
    }

    #[test]
    fn weak_etag_formats_rfc_9110_weak_tag() {
        assert_eq!(weak_etag("0.6.1", "app.js"), r#"W/"0.6.1-app.js""#);
    }

    #[rstest]
    #[case("app.js", "text/javascript; charset=utf-8")]
    #[case("/assets/mod.mjs", "text/javascript; charset=utf-8")]
    #[case("APP.JS", "text/javascript; charset=utf-8")]
    #[case("styles/main.css", "text/css; charset=utf-8")]
    #[case("icons/logo.svg", "image/svg+xml")]
    #[case("img/photo.png", "image/png")]
    #[case("img/photo.jpg", "image/jpeg")]
    #[case("img/photo.jpeg", "image/jpeg")]
    #[case("img/photo.webp", "image/webp")]
    #[case("fonts/inter.woff2", "font/woff2")]
    #[case("manifest.json", "application/json")]
    #[case("app.js.map", "application/json")]
    #[case("robots.txt", "text/plain; charset=utf-8")]
    #[case("archive.wasm", "application/octet-stream")]
    #[case("no_extension", "application/octet-stream")]
    #[case(".hidden", "application/octet-stream")]
    #[case("dir.js/no_extension", "application/octet-stream")]
    fn content_type_for_path_covers_expected_web_extensions_and_fallback(
        #[case] path: &str,
        #[case] expected: &str,
    ) {
        assert_eq!(content_type_for_path(path), expected);
    }
}
