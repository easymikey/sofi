use std::sync::atomic::{AtomicU32, Ordering};

use axum::{
    Form, Router,
    extract::Path,
    routing::{delete, get, post},
};
use serde::Deserialize;

sofi::slay!();
use slay::*;

#[component]
fn action_button(label: &str, attrs: Attrs) -> Markup {
    html! { button type="button" attrs=(attrs) { (label) } }
}

static NEXT_CARD: AtomicU32 = AtomicU32::new(3);

/// A card that asks the server to delete it when its close event fires.
fn card(id: u32) -> Markup {
    html! {
        my-card id=(format!("card-{id}")) heading=(format!("Card {id}")) closable
            hx-delete=(format!("/cards/{id}")) hx-trigger="card-close"
            hx-target="this" hx-swap="outerHTML" {
                "Closing it sends DELETE and removes the element."
            }
    }
}

async fn page() -> maud::Markup {
    let append = hx_swap!("beforeend");
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi, Lit and htmx" }
                (slay::head())
                (slay::scripts())
                style { "body { font-family: system-ui, sans-serif; max-width: 40rem; margin: 2rem auto; }" }
            }
            body {
                h1 { "sofi, Lit and htmx" }
                p {
                    my-counter name="count" hx-post="/clicks" hx-trigger="counter-change"
                        hx-target="#server" hx-swap="innerHTML" {
                            "Clicks"
                        }
                }
                p id="server" { "the server has not seen a click" }
                action-button label="Add card" hx-post="/cards" hx-target="#cards" hx-swap=(append);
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
        .merge(slay::router());
    let port = std::env::var("PORT").unwrap_or_else(|_| "3000".into());
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?;
    println!("http://{}", listener.local_addr()?);
    axum::serve(listener, app).await
}
