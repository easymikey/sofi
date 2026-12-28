use axum::{
    Router,
    routing::{get, post},
};
use maud::DOCTYPE;

sofi::ui!(htmx);
use ui::prelude::*;

async fn page() -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" class=(ui::Theme::Day.as_str()) {
            head {
                meta charset="utf-8";
                title { "Sofi starter" }
                (ui::bundle_head_markup())
                (ui::scripts_markup())
            }
            body {
                h1 { "Sofi starter" }
                button hx-post="/notice" hx-target="#result" { "Request a notice" }
                div id="result" aria-live="polite" {}
            }
        }
    }
}

async fn notice() -> Markup {
    html! {
        starter-notice { "Hello from Axum!" }
    }
}

fn app() -> Router {
    Router::new().route("/", get(page)).route("/notice", post(notice)).merge(ui::assets_router())
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    axum::serve(listener, app()).await
}

#[cfg(test)]
mod tests {
    use crate::{app, ui};
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt as _;

    #[tokio::test]
    async fn serves_page_fragment_and_embedded_scripts() -> Result<(), Box<dyn std::error::Error>> {
        let bundle_url = format!("/vendor/{}", ui::BUNDLE_FILENAME);
        for (request, expected) in [
            (Request::get("/"), None),
            (
                Request::post("/notice"),
                Some(b"<starter-notice>Hello from Axum!</starter-notice>".as_slice()),
            ),
            (
                Request::get("/vendor/starter-kit@1.0.0/theme.css"),
                Some(include_bytes!("../kit/theme.css").as_slice()),
            ),
            (Request::get(bundle_url), Some(ui::BUNDLE_BYTES)),
            (
                Request::get("/vendor/starter-kit@1.0.0/htmx.min.js"),
                Some(include_bytes!("../kit/htmx.min.js").as_slice()),
            ),
        ] {
            let response = app().oneshot(request.body(Body::empty())?).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), 1024 * 1024).await?;
            assert!(!bytes.is_empty());
            if let Some(expected) = expected {
                assert_eq!(bytes.as_ref(), expected);
            }
        }
        Ok(())
    }
}
