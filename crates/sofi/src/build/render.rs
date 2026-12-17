//! Generates asset helpers without reading or writing build outputs.
use super::OutputMode;
use proc_macro2::TokenStream;
use quote::quote;
use sofi_core::codegen::Backend;
use std::path::Path;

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

#[derive(Clone, Copy)]
pub(super) struct Head<'a> {
    pub mode: OutputMode,
    pub backend: Backend,
    pub prefix: &'a str,
    pub styles: &'a [String],
    pub tags: &'a [&'a str],
}

pub(super) fn write_source(out: &mut String, tokens: &TokenStream) -> std::io::Result<()> {
    use std::fmt::Write as _;

    #[cfg(feature = "pretty")]
    let tokens = prettyplease::unparse(&syn::parse2(tokens.clone()).map_err(super::invalid)?);
    write!(out, "{tokens}").map_err(std::io::Error::other)
}

pub(super) fn helpers(config: Head<'_>, assets: &[(&str, String)], filename: &str) -> TokenStream {
    let Head { mode, backend, prefix, styles, tags } = config;
    let guard = crate::codegen::scripts::fouc_guard(tags);
    let head: String = styles
        .iter()
        .map(|name| format!("<link rel=\"stylesheet\" href=\"{prefix}/{name}\">"))
        .chain(guard)
        .chain([format!("<script type=\"module\" src=\"{prefix}/{filename}\"></script>")])
        .collect();
    let (ty, expr) = match backend {
        Backend::Maud => {
            (quote!(::maud::PreEscaped<&'static str>), quote!(::maud::PreEscaped(HEAD)))
        }
        Backend::Askama => {
            (quote!(::askama::filters::Safe<&'static str>), quote!(::askama::filters::Safe(HEAD)))
        }
        Backend::Html | Backend::Dioxus | Backend::Leptos => (quote!(&'static str), quote!(HEAD)),
    };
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
    let bundle_url = format!("{prefix}/{filename}");
    let files = assets.iter().enumerate().map(|(i, (name, _))| {
        let ident = quote::format_ident!("FILE_{i}");
        let url = format!("{prefix}/{name}");
        let mime = content_type(name);
        quote!(const #ident: File = (#url, #mime, include_bytes!(concat!("sofi-assets/", #name)));)
    });
    let names = (0..assets.len()).map(|i| quote::format_ident!("FILE_{i}"));
    quote! {
        #[allow(unused_imports)] pub use __sofi_assets::*;
        #[allow(dead_code)] mod __sofi_assets {
            /// Directory for disk serving: build output in debug, deployment directory in release.
            #[cfg(debug_assertions)] pub const ASSETS_DIR: &str = concat!(env!("OUT_DIR"), "/sofi-assets");
            #[cfg(not(debug_assertions))] pub const ASSETS_DIR: &str = "sofi-assets";
            /// Content-addressed JavaScript filename, relative to the configured mount.
            pub const BUNDLE_FILENAME: &str = #filename;
            /// Compiled-in, self-contained ES module.
            pub const BUNDLE_BYTES: &[u8] = include_bytes!(concat!("sofi-assets/", #filename));
            #heads
            /// Stylesheets and the used-component module. Place once in the document head.
            #[must_use]
            pub fn bundle_head_markup() -> #ty { #expr }
            type File = (&'static str, &'static str, &'static [u8]);
            const BUNDLE: File = (#bundle_url, "text/javascript; charset=utf-8", BUNDLE_BYTES);
            #(#files)*
            /// Embedded files as (public URL, content type, bytes); the hashed bundle comes first.
            pub const ASSETS: &[File] = &[BUNDLE, #(#names,)*];
            #routes
        }
    }
}

fn router(assets: &[(&str, String)], filename: &str) -> TokenStream {
    let bundle_etag = format!("\"{filename}\"");
    let routes = assets.iter().enumerate().map(|(i, (_, etag))| {
        let file = quote::format_ident!("FILE_{i}");
        quote!((#file, Cache::Revalidate, #etag))
    });
    quote! {
            const ROUTES: &[(File, Cache, &str)] = &[(BUNDLE, Cache::Immutable, #bundle_etag), #(#routes,)*];

    #[derive(Clone, Copy)]
    enum Cache { Immutable, Revalidate }

    fn matches_etag(value: &[u8], etag: &[u8]) -> bool {
        let mut quoted = false;
        value.split(|&byte| {
            if byte == b'"' { quoted = !quoted; }
            byte == b',' && !quoted
        }).map(<[u8]>::trim_ascii).any(|tag| tag == b"*" || tag.strip_prefix(b"W/").unwrap_or(tag) == etag)
    }

    /// Serves embedded assets with no runtime filesystem access.
    pub fn assets_router<S: Clone + Send + Sync + 'static>() -> ::axum::Router<S> {
        use ::axum::{Router, routing::get, http::header::{CACHE_CONTROL, CONTENT_TYPE}};
        let router = Router::new();
        #[cfg(debug_assertions)]
        let router = router.route("/__sofi_reload", get(|| async {
            use ::std::{hash::{BuildHasher as _, RandomState}, sync::OnceLock};
            static BOOT: OnceLock<String> = OnceLock::new();
            let event = BOOT.get_or_init(|| {
                let boot = RandomState::new().hash_one(());
                format!("retry: 1000\ndata: {boot:x}\n\n")
            });
            ([(CONTENT_TYPE, "text/event-stream"), (CACHE_CONTROL, "no-store")], event.as_str())
        }));
        ROUTES.iter().fold(router, |router, &((url, mime, bytes), policy, etag)| {
            use ::axum::http::{HeaderMap, StatusCode, header::{ETAG, IF_NONE_MATCH}};
            let cache = match policy {
                Cache::Immutable => "public, max-age=31536000, immutable",
                Cache::Revalidate => "no-cache",
            };
            router.route(url, get(move |headers: HeaderMap| async move {
                let response = [(CONTENT_TYPE, mime), (CACHE_CONTROL, cache), (ETAG, etag)];
                if headers.get_all(IF_NONE_MATCH).iter().any(|h| matches_etag(h.as_bytes(), etag.as_bytes())) {
                    (StatusCode::NOT_MODIFIED, response, &[][..])
                } else {
                    (StatusCode::OK, response, bytes)
                }
            }))
        })
    }

        }
}

fn content_type(name: &str) -> &'static str {
    // Source maps are JSON; the historical extension database labels them plain text.
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or_default();
    match ext.to_ascii_lowercase().as_str() {
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "map" => "application/json",
        _ => mime_guess::from_ext(ext).first_raw().unwrap_or("application/octet-stream"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Backend, Head, OutputMode, helpers};

    #[rstest::rstest]
    fn helper_syntax_and_router_presence_follow_the_selected_mode(
        #[values(Backend::Maud, Backend::Askama, Backend::Dioxus, Backend::Leptos, Backend::Html)]
        backend: Backend,
        #[values(OutputMode::Plain, OutputMode::Axum)] mode: OutputMode,
    ) {
        let mut source = String::new();
        super::write_source(
            &mut source,
            &helpers(
                Head { mode, backend, prefix: "/vendor", styles: &[], tags: &[] },
                &[("theme.css", "\"hash\"".into())],
                "bundle.js",
            ),
        )
        .unwrap();
        syn::parse_file(&source).unwrap();
        let axum = matches!(mode, OutputMode::Axum);
        assert_eq!(source.contains("fn assets_router"), axum);
        assert_eq!(source.contains("/__sofi_reload"), axum);
    }
}
