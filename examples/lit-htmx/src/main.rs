use std::sync::atomic::{AtomicU32, Ordering};

use axum::{
    Form, Router,
    extract::Path,
    routing::{delete, get, post},
};
use maud::{DOCTYPE, Markup, html};
use serde::Deserialize;
use tower_http::services::ServeDir;

mod ui {
    #![allow(dead_code)]
    include!(concat!(env!("OUT_DIR"), "/elements.rs"));
}

use ui::{MyCardEvent, MyCounterEvent, Tag, import_map_markup, script_tags_markup};

mod kit {
    use maud::{Markup, html};
    use sofi::components::Attrs;

    #[sofi::component]
    pub fn action(label: &str, attrs: Attrs) -> Markup {
        attrs.apply(html! { button type="button" { (label) } })
    }
}

// the version `sofi add htmx.org` pinned in sofi.toml; `sofi vendor` copies it here
const HTMX_SCRIPT_URL: &str = "/vendor/htmx.org@2.0.11/dist/htmx.min.js";

static NEXT_CARD: AtomicU32 = AtomicU32::new(3);

/// A card that asks the server to delete it when its close event fires.
fn card(id: u32) -> Markup {
    sofi::maud_html! { ui;
        my-card id=(format!("card-{id}")) heading=(format!("Card {id}")) closable
            hx-delete=(format!("/cards/{id}")) hx-trigger=(MyCardEvent::CardClose.as_str())
            hx-target="this" hx-swap="outerHTML" {
                "Closing it sends DELETE and removes the element."
            }
    }
}

async fn page() -> Markup {
    let append = sofi::hx_swap!("beforeend");
    sofi::maud_html! { ui;
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi, Lit and htmx" }
                (import_map_markup())
                (script_tags_markup(&[Tag::MyCard, Tag::MyCounter]))
                script src=(HTMX_SCRIPT_URL) {}
                style { "body { font-family: system-ui, sans-serif; max-width: 40rem; margin: 2rem auto; }" }
            }
            body {
                h1 { "sofi, Lit and htmx" }
                p {
                    my-counter hx-post="/clicks" hx-trigger=(MyCounterEvent::CounterChange.as_str())
                        hx-vals="js:{count: event.detail.count}" hx-target="#server" hx-swap="innerHTML" {
                            "Clicks"
                        }
                }
                p id="server" { "the server has not seen a click" }
                kit-action label="Add card" hx-post="/cards" hx-target="#cards" hx-swap=(append);
                div id="cards" { (card(1)) (card(2)) }
            }
        }
    }
}

#[derive(Deserialize)]
struct Clicks {
    count: i32,
}

async fn clicks(Form(Clicks { count }): Form<Clicks>) -> Markup {
    html! { "the server saw " (count) }
}

async fn add_card() -> Markup {
    card(NEXT_CARD.fetch_add(1, Ordering::Relaxed))
}

// htmx swaps an empty 200 in place of the card, which removes it
async fn delete_card(Path(_id): Path<u32>) -> Markup {
    html! {}
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let app = Router::new()
        .route("/", get(page))
        .route("/clicks", post(clicks))
        .route("/cards", post(add_card))
        .route("/cards/{id}", delete(delete_card))
        .nest_service(
            "/vendor",
            ServeDir::new(concat!(env!("CARGO_MANIFEST_DIR"), "/static/vendor")),
        );
    let port = std::env::var("PORT").unwrap_or_else(|_| "3000".into());
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?;
    println!("http://{}", listener.local_addr()?);
    axum::serve(listener, app).await
}
