use axum::{Router, routing::get};
use maud::{DOCTYPE, Markup, PreEscaped, html};
use tower_http::services::ServeDir;

mod ui {
    #![allow(dead_code)]
    include!(concat!(env!("OUT_DIR"), "/elements.rs"));
}

use ui::{
    MyCard, MyCardStyle, MyCounter, MyCounterEvent, Tag, import_map_markup, script_tags_markup,
};

async fn page() -> Markup {
    // the typed event name, so a rename in the manifest breaks the build here
    let change_event = MyCounterEvent::CounterChange.as_str();
    let counter_script = format!(
        "document.getElementById('clicks').addEventListener('{change_event}', (event) => \
         document.getElementById('log').textContent = `count is ${{event.detail.count}}`);"
    );
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi and Lit" }
                (import_map_markup())
                (script_tags_markup(&[Tag::MyCard, Tag::MyCounter]))
                style { "body { font-family: system-ui, sans-serif; max-width: 40rem; margin: 2rem auto; }" }
            }
            body {
                h1 { "sofi and Lit" }
                (MyCard::new().heading("Counter")
                    .children(html! {
                        (MyCounter::new().id("clicks").step(2).children(html! { "Clicks" }))
                        p id="log" { "click a button" }
                    })
                    .footer(MyCounter::new().count(5).children(html! { "Footer slot" })))
                (MyCard::new().heading("Closable")
                    .closable(true)
                    .style(MyCardStyle::new().padding("2rem"))
                    .children(html! { "Padding comes from a typed custom property." }))
                script { (PreEscaped(counter_script)) }
            }
        }
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let app = Router::new().route("/", get(page)).nest_service(
        "/vendor",
        ServeDir::new(concat!(env!("CARGO_MANIFEST_DIR"), "/static/vendor")),
    );
    let port = std::env::var("PORT").unwrap_or_else(|_| "3000".into());
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?;
    println!("http://{}", listener.local_addr()?);
    axum::serve(listener, app).await
}
