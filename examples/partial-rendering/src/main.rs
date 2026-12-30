//! A tea calculator using The Elm Architecture and one HTMX fragment.

use axum::{Router, extract::Query, http::HeaderMap, response::IntoResponse, routing::get};
use serde::Deserialize;
use sofi::prelude::*;

struct Model {
    cups: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Msg {
    Less,
    More,
}

fn update(model: &mut Model, msg: Msg) {
    model.cups = match msg {
        Msg::Less => model.cups.saturating_sub(1).max(1),
        Msg::More => (model.cups + 1).min(8),
    };
}

fn view(model: &Model) -> Html {
    let cups = model.cups;
    html! { htmx;
        form id="recipe" method="get" action="/" hx-get="/"
            hx-target="this" hx-swap="outerHTML" hx-disabled-elt="find fieldset" {
            input type="hidden" name="cups" value=(cups);
            fieldset {
                legend { "Servings" }
                button id="less" name="msg" value="less" disabled[cups == 1]
                    aria-label="One fewer cup" { "−" }
                strong { (cups) @if cups == 1 { " cup" } @else { " cups" } }
                button id="more" name="msg" value="more" disabled[cups == 8]
                    aria-label="One more cup" { "+" }
            }
            p { (cups * 3) " g loose tea · " (cups * 200) " ml water" }
        }
    }
}

// An existing Maud layout can embed a Sofi fragment directly.
fn page(recipe: Html) -> maud::Html {
    maud::html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "Tea for two" }
                style { (include_str!("style.css")) }
                script defer src="https://cdn.jsdelivr.net/npm/htmx.org@2.0.11/dist/htmx.min.js"
                    integrity="sha384-2OatzQy1H+Zd/IIrjr1TcuDGqLXeHhbooAyJY1KdQMKnr4LZ22k31GBLdYKHmVjg"
                    crossorigin="anonymous" {}
            }
            body {
                main {
                    small { "01 / Green tea" }
                    h1 { "Jasmine" }
                    p { "Steep for 3 minutes at 80 °C." }
                    div aria-live="polite" { (recipe) }
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct Input {
    cups: Option<u16>,
    msg: Option<Msg>,
}

async fn brew(headers: HeaderMap, Query(input): Query<Input>) -> impl IntoResponse {
    let mut model = Model { cups: input.cups.unwrap_or(2).clamp(1, 8) };
    if let Some(msg) = input.msg {
        update(&mut model, msg);
    }
    let recipe = view(&model);
    let partial = headers.get("HX-Request").is_some_and(|v| v == "true")
        && !headers.contains_key("HX-History-Restore-Request");
    let body = if partial { recipe } else { page(recipe) };
    ([("Vary", "HX-Request, HX-History-Restore-Request")], body)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    axum::serve(listener, Router::new().route("/", get(brew))).await
}
