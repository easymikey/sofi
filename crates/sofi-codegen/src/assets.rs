//! Generates asset helpers without reading or writing build outputs.
use std::path::Path;

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use sofi_types::element::TagName;

use crate::{MaudVersion, guard};

// A finite SSE response lets EventSource reconnect without a runtime stream dependency.
// Compare process identities, not connection events: reconnecting to the same server is a no-op.
const RELOAD_LISTENER: &str = "<script>(() => {
  let boot;
  function connect() {
    const source = new EventSource('/__sofi_reload');
    source.onmessage = ({data}) => {
      if (boot !== undefined && boot !== data) {
        source.close();
        location.reload();
      } else {
        boot = data;
      }
    };
    source.onerror = () => {
      if (source.readyState === EventSource.CLOSED) setTimeout(connect, 1000);
    };
  }
  connect();
})()</script>";

/// Selects whether the generated module also serves the embedded files.
///
/// # Examples
///
/// ```
/// let server = sofi_codegen::OutputMode::Axum;
/// ```
#[derive(Debug, Clone, Copy)]
pub enum OutputMode {
    /// Exposes the asset table without a web framework dependency.
    Plain,
    /// Also generates an Axum router with cache validation and debug reloads.
    Axum,
}

/// Describes how a generated bundle is served and advertised on a page.
///
/// # Examples
///
/// ```
/// use sofi_codegen::{Head, OutputMode};
/// let head = Head {
///     styles: &["theme.css"],
///     ..Head::new(OutputMode::Plain, "/vendor")
/// };
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Head<'a> {
    /// Maud API used by the consuming crate.
    pub version: MaudVersion,
    /// The serving helpers to emit.
    pub mode: OutputMode,
    /// The site-relative URL prefix where the files are mounted.
    pub prefix: &'a str,
    /// Stylesheets in cascade order, relative to the mount.
    pub styles: &'a [&'a str],
    /// Tags to hide while the bundle starts up.
    pub tags: &'a [&'a TagName],
}

impl<'a> Head<'a> {
    /// Configures asset helpers for the compiled Maud version.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::{Head, MaudVersion, OutputMode};
    /// let head = Head::new(OutputMode::Plain, "/vendor");
    /// assert_eq!(head.version, MaudVersion::compiled());
    /// ```
    #[must_use]
    pub const fn new(mode: OutputMode, prefix: &'a str) -> Self {
        Self { version: MaudVersion::compiled(), mode, prefix, styles: &[], tags: &[] }
    }
}

/// Emits the embedded asset table, head markup helpers, and optional Axum router.
///
/// Supply URL-safe `prefix`/`filename` values and `(name, ETag)` pairs relative to `sofi-assets`
/// with quoted lowercase SHA-256 `ETag` strings.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::{Head, OutputMode, asset_helpers};
/// # let head = Head::new(OutputMode::Axum, "/ui");
/// let items = asset_helpers(head, &[], "bundle.abcdef.js");
/// # syn::parse2::<syn::File>(items)?;
/// # Ok::<(), syn::Error>(())
/// ```
#[must_use]
pub fn asset_helpers(config: Head<'_>, assets: &[(&str, String)], filename: &str) -> TokenStream {
    let Head { mode, prefix, styles, tags, version } = config;
    let links = guard::prefixed_stylesheet_links(prefix, styles);
    let guard = guard::markup(tags).unwrap_or_default();
    let bundle_url = format!("{prefix}/{filename}");
    let src = guard::escape_attr(&bundle_url);
    let head = format!("{links}{guard}<script type=\"module\" src=\"{src}\"></script>");
    let (markup, wrap) = crate::static_markup(version);
    let scripts = deferred_scripts(prefix, assets);
    let (heads, routes) = match mode {
        OutputMode::Plain => (quote!(const HEAD: &str = #head;), TokenStream::new()),
        OutputMode::Axum => (
            quote! {
                #[cfg(debug_assertions)] const HEAD: &str = concat!(#head, #RELOAD_LISTENER);
                #[cfg(not(debug_assertions))] const HEAD: &str = #head;
            },
            router(assets, filename),
        ),
    };
    let files = assets.iter().enumerate().map(|(i, (name, _))| {
        let ident = format_ident!("FILE_{i}");
        let url = format!("{prefix}/{name}");
        let mime = content_type(name);
        quote!(const #ident: File = (#url, #mime, include_bytes!(concat!("sofi-assets/", #name)));)
    });
    let names = (0..assets.len()).map(|i| format_ident!("FILE_{i}"));
    quote! {
        #[allow(unused_imports)] pub use __sofi_assets::*;
        #[allow(dead_code)] mod __sofi_assets {
            #[doc = " Directory for disk serving: build output in debug, deployment directory in release."]
            #[cfg(debug_assertions)] pub const ASSETS_DIR: &str = concat!(env!("OUT_DIR"), "/sofi-assets");
            #[cfg(not(debug_assertions))] pub const ASSETS_DIR: &str = "sofi-assets";
            #[doc = " Content-addressed JavaScript filename, relative to the configured mount."]
            pub const BUNDLE_FILENAME: &str = #filename;
            #[doc = " Compiled-in, self-contained ES module."]
            pub const BUNDLE_BYTES: &[u8] = include_bytes!(concat!("sofi-assets/", #filename));
            #heads
            #[doc = " Stylesheets and the used-component module. Place once in the document head."]
            #[must_use]
            pub const fn head() -> #markup {
                #wrap(HEAD)
            }
            #[doc = " Stylesheets alone, in cascade order."]
            #[must_use]
            pub const fn styles() -> #markup {
                #wrap(#links)
            }
            const SCRIPTS: &str = #scripts;
            #[doc = " Deferred `<script>` tags for configured and inferred `.js` package assets (such as `htmx.min.js`)."]
            #[must_use]
            pub const fn scripts() -> #markup {
                #wrap(SCRIPTS)
            }
            type File = (&'static str, &'static str, &'static [u8]);
            const BUNDLE: File = (#bundle_url, "text/javascript; charset=utf-8", BUNDLE_BYTES);
            #(#files)*
            #[doc = " Embedded files as (public URL, content type, bytes); the hashed bundle comes first."]
            pub const ASSETS: &[File] = &[BUNDLE, #(#names,)*];
            #routes
        }
    }
}

fn is_js_asset(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
}

fn deferred_scripts(prefix: &str, assets: &[(&str, String)]) -> String {
    guard::render(&mut |f| write_scripts(f, prefix, assets))
}

fn write_scripts(
    f: &mut dyn core::fmt::Write,
    prefix: &str,
    assets: &[(&str, String)],
) -> core::fmt::Result {
    for (name, _) in assets.iter().filter(|(name, _)| is_js_asset(name)) {
        write_script(f, prefix, name)?;
    }
    Ok(())
}

fn write_script(f: &mut dyn core::fmt::Write, prefix: &str, name: &str) -> core::fmt::Result {
    f.write_str("<script defer src=\"")?;
    guard::write_escaped_attr(f, prefix)?;
    f.write_str("/")?;
    guard::write_escaped_attr(f, name)?;
    f.write_str("\"></script>")
}

fn fingerprinted_css(name: &str, etag: &str) -> bool {
    let Some((stem, hash)) = name
        .rsplit('/')
        .next()
        .and_then(|file| file.strip_suffix(".css"))
        .and_then(|file| file.rsplit_once('.'))
    else {
        return false;
    };
    let Some(digest) = etag.strip_prefix('"').and_then(|tag| tag.strip_suffix('"')) else {
        return false;
    };
    !stem.is_empty()
        && hash.len() == 12
        && digest.len() == 64
        && digest.starts_with(hash)
        && digest.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

const IMMUTABLE: &str = "public, max-age=31536000, immutable";

fn cache_control(name: &str, etag: &str) -> &'static str {
    if fingerprinted_css(name, etag) { IMMUTABLE } else { "no-cache" }
}

/// Returns whether `name` is a compressible text or web asset that gets a `.gz` sidecar.
///
/// # Examples
///
/// ```
/// assert!(sofi_codegen::is_compressible_asset("bundle.abcdef.js"));
/// assert!(sofi_codegen::is_compressible_asset("styles/theme.css"));
/// assert!(!sofi_codegen::is_compressible_asset("fonts/inter.woff2"));
/// ```
#[must_use]
pub fn is_compressible_asset(name: &str) -> bool {
    let Some(ext) = Path::new(name).extension().and_then(|e| e.to_str()) else {
        return false;
    };
    [
        "css",
        "js",
        "mjs",
        "cjs",
        "svg",
        "json",
        "map",
        "txt",
        "html",
        "htm",
        "xml",
        "wasm",
        "webmanifest",
    ]
    .iter()
    .any(|candidate| ext.eq_ignore_ascii_case(candidate))
}

fn header_negotiation_helpers() -> TokenStream {
    quote! {
        fn matches_etag(value: &[u8], etag: &[u8]) -> bool {
            let etag = etag.strip_prefix(b"W/").unwrap_or(etag);
            let mut quoted = false;
            value.split(|&byte| {
                if byte == b'"' { quoted = !quoted; }
                byte == b',' && !quoted
            }).map(<[u8]>::trim_ascii).any(|tag| tag == b"*" || tag.strip_prefix(b"W/").unwrap_or(tag) == etag)
        }

        fn is_zero_quality(param: &[u8]) -> bool {
            param
                .strip_prefix(b"q")
                .or_else(|| param.strip_prefix(b"Q"))
                .map(<[u8]>::trim_ascii)
                .and_then(|rest| rest.strip_prefix(b"="))
                .map(<[u8]>::trim_ascii)
                .and_then(|q| q.strip_prefix(b"0"))
                .is_some_and(|tail| {
                    tail.is_empty()
                        || tail
                            .strip_prefix(b".")
                            .is_some_and(|frac| frac.iter().all(|&byte| byte == b'0'))
                })
        }

        fn accepts_gzip(headers: &::axum::http::HeaderMap) -> bool {
            headers.get_all(::axum::http::header::ACCEPT_ENCODING).iter().any(|value| {
                value.as_bytes().split(|&byte| byte == b',').any(|entry| {
                    let mut parts = entry.split(|&byte| byte == b';').map(<[u8]>::trim_ascii);
                    parts.next().is_some_and(|encoding| encoding.eq_ignore_ascii_case(b"gzip"))
                        && !parts.any(is_zero_quality)
                })
            })
        }

    }
}

fn serve_asset_helper() -> TokenStream {
    quote! {
        fn serve_asset(
            headers: &::axum::http::HeaderMap,
            ((_, mime, bytes), gz, cache, etag): Route,
        ) -> ::axum::response::Response {
            use ::axum::{
                http::{
                    HeaderValue, StatusCode,
                    header::{
                        CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, ETAG, IF_NONE_MATCH, VARY,
                    },
                },
                response::IntoResponse as _,
            };
            let compressed = gz.filter(|_| accepts_gzip(headers));
            let (body, etag) = compressed.unwrap_or((bytes, etag));
            let not_modified = headers
                .get_all(IF_NONE_MATCH)
                .iter()
                .any(|h| matches_etag(h.as_bytes(), etag.as_bytes()));
            let (status, body) = if not_modified {
                (StatusCode::NOT_MODIFIED, &[][..])
            } else {
                (StatusCode::OK, body)
            };
            let mut response = (
                status,
                [(CONTENT_TYPE, mime), (CACHE_CONTROL, cache), (ETAG, etag)],
                body,
            ).into_response();
            if gz.is_some() {
                response.headers_mut().insert(VARY, HeaderValue::from_static("Accept-Encoding"));
                if compressed.is_some() && !not_modified {
                    response.headers_mut().insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
                }
            }
            response
        }
    }
}

fn gzip_expr(name: &str, etag: &str) -> TokenStream {
    if is_compressible_asset(name) {
        // The source digest identifies equivalent content, not exact compressor output.
        let tag = format!("W/\"gzip-{}\"", etag.trim_matches('"'));
        quote!(Some((include_bytes!(concat!("sofi-assets/", #name, ".gz")), #tag)))
    } else {
        quote!(None)
    }
}

fn router(assets: &[(&str, String)], filename: &str) -> TokenStream {
    let bundle_etag = format!("\"{filename}\"");
    let bundle_gz = gzip_expr(filename, &bundle_etag);
    let routes = assets.iter().enumerate().map(|(i, (name, etag))| {
        let file = format_ident!("FILE_{i}");
        let policy = cache_control(name, etag);
        let gz = gzip_expr(name, etag);
        quote!((#file, #gz, #policy, #etag))
    });
    let negotiation = header_negotiation_helpers();
    let serve = serve_asset_helper();
    quote! {
        type Route = (File, Option<(&'static [u8], &'static str)>, &'static str, &'static str);
        const ROUTES: &[Route] =
            &[(BUNDLE, #bundle_gz, #IMMUTABLE, #bundle_etag), #(#routes,)*];

        #negotiation
        #serve

        #[doc = " Serves embedded assets with no runtime filesystem access."]
        pub fn router<S: Clone + Send + Sync + 'static>() -> ::axum::Router<S> {
            use ::axum::{Router, routing::get};
            let router = Router::new();
            #[cfg(debug_assertions)]
            let router = router.route("/__sofi_reload", get(|| async {
                use ::axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
                use ::std::{hash::{BuildHasher as _, RandomState}, sync::LazyLock};
                static BOOT: LazyLock<String> = LazyLock::new(|| {
                    let boot = RandomState::new().hash_one(());
                    format!("retry: 1000\ndata: {boot:x}\n\n")
                });
                ([(CONTENT_TYPE, "text/event-stream"), (CACHE_CONTROL, "no-store")], BOOT.as_str())
            }));
            ROUTES.iter().fold(router, |router, &route| {
                let ((url, _, _), _, _, _) = route;
                router.route(
                    url,
                    get(move |request: ::axum::extract::Request| async move { serve_asset(request.headers(), route) }),
                )
            })
        }
    }
}

fn content_type(name: &str) -> &'static str {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or_default();
    match ext.to_ascii_lowercase().as_str() {
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "map" | "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "html" | "htm" => "text/html; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::assets::{Head, IMMUTABLE, OutputMode, asset_helpers, cache_control};

    #[rstest]
    #[case::matching_digest("kit@1/dist/site.dark.0123456789ab.css", false, None, IMMUTABLE)]
    #[case::weak_etag("kit@1/dist/site.dark.0123456789ab.css", true, None, "no-cache")]
    #[case::short_etag(
        "kit@1/dist/site.dark.0123456789ab.css",
        false,
        Some("\"0123456789ab\""),
        "no-cache"
    )]
    #[case::mismatched_digest("bundle.0123456789ac.css", false, None, "no-cache")]
    #[case::unhashed_css("kit@1/dist/theme.css", false, None, "no-cache")]
    #[case::non_css_extension("site.0123456789ab.svg", false, None, "no-cache")]
    fn css_immutability_requires_matching_digest(
        #[case] name: &str,
        #[case] weak: bool,
        #[case] custom_tag: Option<&str>,
        #[case] expected: &str,
    ) {
        let full = format!("\"{}\"", "0123456789abcdef".repeat(4));
        let weak_tag = format!("W/{full}");
        let tag = custom_tag.unwrap_or(if weak { &weak_tag } else { &full });
        assert_eq!(cache_control(name, tag), expected);
    }

    #[test]
    fn axum_router_negotiates_gzip_assets() {
        let head = Head { styles: &["theme.css"], ..Head::new(OutputMode::Axum, "/vendor") };
        let tokens = asset_helpers(
            head,
            &[("theme.css", "\"a\"".into()), ("fonts/inter.woff2", "\"b\"".into())],
            "bundle.abcdef.js",
        );
        let file = syn::parse2::<syn::File>(tokens).unwrap();
        let text = quote::quote!(#file).to_string();
        assert!(text.contains("pub fn router"), "{text}");
        assert!(text.contains("accepts_gzip"), "{text}");
        assert!(text.contains("CONTENT_ENCODING"), "{text}");
        assert!(text.contains("Accept-Encoding"), "{text}");
        assert!(
            text.contains(r#"concat ! ("sofi-assets/" , "bundle.abcdef.js" , ".gz")"#),
            "{text}"
        );
        assert!(text.contains(r#"concat ! ("sofi-assets/" , "theme.css" , ".gz")"#), "{text}");
        assert!(!text.contains(r#"inter.woff2" , ".gz""#), "{text}");
    }

    #[test]
    fn native_head_escapes_urls_only_in_static_markup() {
        let head = Head {
            version: crate::MaudVersion::V028,
            styles: &["a&b.css"],
            ..Head::new(OutputMode::Plain, "/x&y")
        };
        let code = asset_helpers(head, &[("a\"b.js", "\"etag\"".into())], "a<b>.js").to_string();
        assert!(code.contains("/x&amp;y/a&lt;b&gt;.js"));
        assert!(code.contains("/x&amp;y/a&quot;b.js"));
        assert!(code.contains("/x&amp;y/a&amp;b.css"));
        assert!(code.contains(r#""/x&y/a<b>.js""#));
        assert!(code.contains(r#""/x&y/a\"b.js""#));
        assert_eq!(code.matches(":: maud :: Html :: from_already_escaped_const").count(), 3);
    }

    #[test]
    fn emits_deferred_scripts_helpers() {
        let head = Head { styles: &["theme.css"], ..Head::new(OutputMode::Plain, "/vendor") };
        let tokens = asset_helpers(
            head,
            &[("theme.css", "\"a\"".into()), ("htmx.org@2.0.11/dist/htmx.min.js", "\"b\"".into())],
            "bundle.abcdef.js",
        );
        let file = syn::parse2::<syn::File>(tokens).unwrap();
        let text = quote::quote!(#file).to_string();
        let ty = crate::static_markup(head.version).0.to_string();
        assert!(text.contains(&format!("pub const fn scripts () -> {ty}")), "{text}");
        assert!(text.contains(&format!("pub const fn styles () -> {ty}")), "{text}");
        assert!(text.contains(&format!("pub const fn head () -> {ty}")), "{text}");
        assert!(
            text.contains(
                r#"const SCRIPTS : & str = "<script defer src=\"/vendor/htmx.org@2.0.11/dist/htmx.min.js\"></script>""#
            ),
            "{text}"
        );
    }
}
