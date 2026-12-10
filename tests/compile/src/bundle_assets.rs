//! Compiles a single include containing both libraries, a safe Askama head and the Axum routes.
include!(concat!(env!("OUT_DIR"), "/bundled.rs"));

#[cfg(test)]
mod tests {
    use super::*;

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
        let _fragment = lib_notice_kit::AcmeNotice::new();
        let _head: askama::filters::Safe<&'static str> = bundle_head_markup();
        let js = std::str::from_utf8(BUNDLE_BYTES).unwrap_or_default();
        assert!(js.contains(concat!("acme-", "notice")));
        assert!(js.contains(concat!("x-", "spinner")));
        assert!(ASSETS.iter().any(|(url, mime, bytes)| url.ends_with("/theme.css")
            && *mime == "text/css; charset=utf-8"
            && !bytes.is_empty()));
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
        use tower::ServiceExt as _;
        let request = axum::http::Request::get(url).body(axum::body::Body::empty())?;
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
