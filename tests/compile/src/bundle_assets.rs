//! Compiles a single include containing both libraries, a safe Maud head and the Axum routes.
include!(concat!(env!("OUT_DIR"), "/bundled.rs"));

#[cfg(test)]
mod tests {
    use axum::http::{
        Request, StatusCode,
        header::{
            ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, ETAG, IF_NONE_MATCH,
            VARY,
        },
    };
    use graviola::hashing::{Hash as _, Sha256};
    use tower::ServiceExt as _;

    use crate::bundle_assets::{
        ASSETS, ASSETS_DIR, BUNDLE_BYTES, BUNDLE_FILENAME, Theme, head, lib_notice_kit, router,
        tokens,
    };

    #[test]
    fn exports_the_css_vocabulary_for_consumers() {
        // Exhaustiveness catches classes accidentally extracted from attributes or strings.
        const fn css_class(theme: Theme) -> &'static str {
            match theme {
                Theme::Day | Theme::Night | Theme::Blue | Theme::Blue2 | Theme::Ocean => {
                    theme.as_str()
                }
            }
        }
        assert_eq!(css_class(Theme::Ocean), "theme-ocean");
        assert_eq!(tokens::BRAND_TONE, r"var(--kit__brand\+tone)");
        assert_eq!(tokens::BG_SUCCESS1, "var(--kit__bg-success1)");
        assert_eq!(Theme::Day.as_str(), "themes_exampleDayThemeClass");
        assert_eq!(Theme::Night.to_string(), "themes_exampleNightThemeClass");
        assert_eq!(Theme::Blue.as_str(), "theme-Blue");
        assert_eq!(Theme::Blue2.as_str(), "theme-blue");
        assert_eq!(tokens::SURFACE, "var(--acme__surface)");
        assert_eq!(tokens::SURFACE2, "var(--kit__surface)");
    }

    #[test]
    fn mounts_both_libraries_and_embeds_their_browser_assets() {
        let dir = std::path::Path::new(ASSETS_DIR);
        assert_eq!(dir.is_absolute(), cfg!(debug_assertions));
        assert!(dir.ends_with("sofi-assets"));
        let _fragment: maud::Markup = maud::Render::render(&lib_notice_kit::AcmeNotice::new());
        let _head: maud::PreEscaped<&'static str> = head();
        let js = std::str::from_utf8(BUNDLE_BYTES).unwrap_or_default();
        assert!(js.contains(concat!("acme-", "notice")));
        assert!(js.contains(concat!("x-", "spinner")));
        assert!(ASSETS.iter().any(|(url, mime, bytes)| url.ends_with("/theme.css")
            && *mime == "text/css; charset=utf-8"
            && !bytes.is_empty()));
    }

    #[test]
    fn head_points_to_the_embedded_bundle_and_only_reloads_in_debug() {
        let maud::PreEscaped(head) = head();
        let script = format!(r#"<script type="module" src="/vendor/{BUNDLE_FILENAME}"></script>"#);
        assert!(head.contains(&script));
        assert!(head.contains("customElements.whenDefined"));
        assert!(head.contains("setTimeout(d,120)"));
        assert!(head.contains("data-sofi-ready"));
        assert_eq!(head.contains("/__sofi_reload"), cfg!(debug_assertions));
    }

    #[tokio::test]
    async fn serves_embedded_js_and_css_at_the_configured_mount()
    -> Result<(), Box<dyn std::error::Error>> {
        let js = get(&format!("/vendor/{BUNDLE_FILENAME}")).await?;
        check_headers(&js, "text/javascript; charset=utf-8", "public, max-age=31536000, immutable");
        let bytes = axum::body::to_bytes(js.into_body(), BUNDLE_BYTES.len()).await?;
        check_bytes(bytes.as_ref(), BUNDLE_BYTES);
        let css = get("/vendor/@acme/kit@1.0.0/dist/theme.css").await?;
        check_headers(&css, "text/css; charset=utf-8", "no-cache");
        let bytes = axum::body::to_bytes(css.into_body(), 1024).await?;
        check_bytes(bytes.as_ref(), include_bytes!("../../fixtures/sync-kit/dist/theme.css"));
        Ok(())
    }

    #[tokio::test]
    async fn stable_assets_revalidate_their_bytes_and_return_no_body_on_a_match()
    -> Result<(), Box<dyn std::error::Error>> {
        let url = "/vendor/@acme/kit@1.0.0/dist/theme.css";
        let css = include_bytes!("../../fixtures/sync-kit/dist/theme.css");
        let tag = etag(css);
        let changed = etag(&[css.as_slice(), b"/* edit */"].concat());
        let mismatched = send(Request::get(url).header(IF_NONE_MATCH, changed)).await?;
        check_headers(&mismatched, "text/css; charset=utf-8", "no-cache");
        assert_eq!(
            mismatched.headers().get(ETAG).and_then(|v| v.to_str().ok()),
            Some(tag.as_str())
        );
        let body = axum::body::to_bytes(mismatched.into_body(), css.len()).await?;
        check_bytes(&body, css);
        let candidates = [tag.clone(), format!("\"miss,with-comma\", W/{tag}"), "*".to_owned()];
        for field in candidates {
            let response = send(Request::get(url).header(IF_NONE_MATCH, field)).await?;
            check_not_modified(response, &tag).await?;
        }
        let head = send(Request::head(url).header(IF_NONE_MATCH, &tag)).await?;
        check_not_modified(head, &tag).await?;
        let fresh = send(Request::head(url)).await?;
        assert_eq!(fresh.status(), StatusCode::OK);
        assert_eq!(
            fresh.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-cache")
        );
        assert!(axum::body::to_bytes(fresh.into_body(), 0).await?.is_empty());
        Ok(())
    }

    fn etag(bytes: &[u8]) -> String {
        format!("\"{}\"", data_encoding::HEXLOWER.encode(Sha256::hash(bytes).as_ref()))
    }

    async fn check_not_modified(
        response: axum::response::Response,
        tag: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(
            response.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-cache")
        );
        assert_eq!(response.headers().get(ETAG).and_then(|v| v.to_str().ok()), Some(tag));
        assert!(axum::body::to_bytes(response.into_body(), 0).await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn source_maps_and_vector_images_have_browser_mime_types()
    -> Result<(), Box<dyn std::error::Error>> {
        let map = get("/vendor/@acme/kit@1.0.0/dist/shared.js.map").await?;
        check_headers(&map, "application/json", "no-cache");
        let icon = get("/vendor/@acme/kit@1.0.0/dist/icons/star.svg").await?;
        check_headers(&icon, "image/svg+xml", "no-cache");
        Ok(())
    }

    #[tokio::test]
    async fn reload_is_dev_only_and_reconnects_report_the_same_process()
    -> Result<(), Box<dyn std::error::Error>> {
        let response = get("/__sofi_reload").await?;
        if cfg!(debug_assertions) {
            check_headers(&response, "text/event-stream", "no-store");
            let event = axum::body::to_bytes(response.into_body(), 256).await?;
            assert!(event.starts_with(b"retry: ") && event.ends_with(b"\n\n"));
            let next = get("/__sofi_reload").await?;
            let reconnect = axum::body::to_bytes(next.into_body(), 256).await?;
            check_bytes(&event, &reconnect);
        } else {
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
        }
        Ok(())
    }

    async fn get(url: &str) -> Result<axum::response::Response, Box<dyn std::error::Error>> {
        send(Request::get(url)).await
    }

    async fn send(
        request: axum::http::request::Builder,
    ) -> Result<axum::response::Response, Box<dyn std::error::Error>> {
        let request = request.body(axum::body::Body::empty())?;
        Ok(axum::Router::new().merge(router()).oneshot(request).await?)
    }

    fn check_bytes(actual: &[u8], expected: &[u8]) {
        assert_eq!(actual, expected);
    }

    fn check_headers(response: &axum::response::Response, mime: &str, cache: &str) {
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()), Some(mime));
        assert_eq!(
            response.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some(cache)
        );
    }

    #[tokio::test]
    async fn negotiates_gzip_with_vary_and_raw_fallback() -> Result<(), Box<dyn std::error::Error>>
    {
        let bundle_url = format!("/vendor/{BUNDLE_FILENAME}");
        let gz_js = send(Request::get(&bundle_url).header(ACCEPT_ENCODING, "gzip")).await?;
        check_headers(
            &gz_js,
            "text/javascript; charset=utf-8",
            "public, max-age=31536000, immutable",
        );
        assert_eq!(
            gz_js.headers().get(CONTENT_ENCODING).and_then(|v| v.to_str().ok()),
            Some("gzip")
        );
        assert_eq!(
            gz_js.headers().get(VARY).and_then(|v| v.to_str().ok()),
            Some("Accept-Encoding")
        );
        let gz_body = axum::body::to_bytes(gz_js.into_body(), BUNDLE_BYTES.len() + 64).await?;
        assert!(gz_body.starts_with(&[0x1f, 0x8b]));
        assert!(gz_body.len() < BUNDLE_BYTES.len());

        let q_js =
            send(Request::get(&bundle_url).header(ACCEPT_ENCODING, "br, gzip;q=0.8")).await?;
        assert_eq!(
            q_js.headers().get(CONTENT_ENCODING).and_then(|v| v.to_str().ok()),
            Some("gzip")
        );

        let rejected = send(Request::get(&bundle_url).header(ACCEPT_ENCODING, "gzip;q=0")).await?;
        check_headers(
            &rejected,
            "text/javascript; charset=utf-8",
            "public, max-age=31536000, immutable",
        );
        assert!(rejected.headers().get(CONTENT_ENCODING).is_none());
        assert_eq!(
            rejected.headers().get(VARY).and_then(|v| v.to_str().ok()),
            Some("Accept-Encoding")
        );
        let raw_body = axum::body::to_bytes(rejected.into_body(), BUNDLE_BYTES.len()).await?;
        check_bytes(raw_body.as_ref(), BUNDLE_BYTES);

        let css_url = "/vendor/@acme/kit@1.0.0/dist/theme.css";
        let css = include_bytes!("../../fixtures/sync-kit/dist/theme.css");
        let gz_css = send(Request::get(css_url).header(ACCEPT_ENCODING, "gzip")).await?;
        check_headers(&gz_css, "text/css; charset=utf-8", "no-cache");
        assert_eq!(
            gz_css.headers().get(CONTENT_ENCODING).and_then(|v| v.to_str().ok()),
            Some("gzip")
        );
        assert_eq!(
            gz_css.headers().get(VARY).and_then(|v| v.to_str().ok()),
            Some("Accept-Encoding")
        );
        let gzip_tag = gz_css.headers().get(ETAG).ok_or("missing gzip ETag")?.clone();
        assert_ne!(gzip_tag, etag(css));
        let gz_css_body = axum::body::to_bytes(gz_css.into_body(), css.len() + 64).await?;
        assert!(gz_css_body.starts_with(&[0x1f, 0x8b]));

        let cross_encoding = send(
            Request::get(css_url).header(ACCEPT_ENCODING, "gzip").header(IF_NONE_MATCH, etag(css)),
        )
        .await?;
        assert_eq!(cross_encoding.status(), StatusCode::OK);
        let not_modified = send(
            Request::get(css_url).header(ACCEPT_ENCODING, "gzip").header(IF_NONE_MATCH, &gzip_tag),
        )
        .await?;
        assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(not_modified.headers().get(ETAG), Some(&gzip_tag));
        assert_eq!(
            not_modified.headers().get(VARY).and_then(|v| v.to_str().ok()),
            Some("Accept-Encoding")
        );
        Ok(())
    }
}
