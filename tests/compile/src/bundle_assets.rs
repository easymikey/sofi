//! Compiles a single include containing both libraries, a safe Askama head and the Axum routes.
include!(concat!(env!("OUT_DIR"), "/bundled.rs"));

#[cfg(test)]
mod tests {
    use crate::bundle_assets::*;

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
        let _fragment = lib_notice_kit::AcmeNotice::new();
        let _head: askama::filters::Safe<&'static str> = bundle_head_markup();
        let js = std::str::from_utf8(BUNDLE_BYTES).unwrap_or_default();
        assert!(js.contains(concat!("acme-", "notice")));
        assert!(js.contains(concat!("x-", "spinner")));
        assert!(ASSETS.iter().any(|(url, mime, bytes)| url.ends_with("/theme.css")
            && *mime == "text/css; charset=utf-8"
            && !bytes.is_empty()));
    }

    #[test]
    fn head_points_to_the_embedded_bundle_and_only_reloads_in_debug() {
        let askama::filters::Safe(head) = bundle_head_markup();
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
        use axum::http::{
            Request, StatusCode,
            header::{CACHE_CONTROL, ETAG, IF_NONE_MATCH},
        };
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
        use sha2::{Digest as _, Sha256};
        format!("\"{:x}\"", Sha256::digest(bytes))
    }

    async fn check_not_modified(
        response: axum::response::Response,
        tag: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use axum::http::{
            StatusCode,
            header::{CACHE_CONTROL, ETAG},
        };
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
            assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);
        }
        Ok(())
    }

    async fn get(url: &str) -> Result<axum::response::Response, Box<dyn std::error::Error>> {
        send(axum::http::Request::get(url)).await
    }

    async fn send(
        request: axum::http::request::Builder,
    ) -> Result<axum::response::Response, Box<dyn std::error::Error>> {
        use tower::ServiceExt as _;
        let request = request.body(axum::body::Body::empty())?;
        Ok(axum::Router::new().merge(assets_router()).oneshot(request).await?)
    }

    fn check_bytes(actual: &[u8], expected: &[u8]) {
        assert_eq!(actual, expected);
    }

    fn check_headers(response: &axum::response::Response, mime: &str, cache: &str) {
        use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(response.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()), Some(mime));
        assert_eq!(
            response.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some(cache)
        );
    }
}
