use axum::{Router, routing::get};

sofi::slay!();
use slay::*;

async fn page() -> maud::Markup {
    // Typed event names make a rename in the manifest break the build here.
    let change_event = MyCounterEvent::CounterChange.as_str();
    let close_event = MyCardEvent::CardClose.as_str();
    let script = format!(
        "document.getElementById('clicks').addEventListener('{change_event}', (event) => \
         document.getElementById('log').textContent = `count is ${{event.detail.count}}`);\n\
         document.getElementById('closable').addEventListener('{close_event}', (event) => \
         event.currentTarget.remove());"
    );
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi and Lit" }
                (slay::head())
                style { "body { font-family: system-ui, sans-serif; max-width: 40rem; margin: 2rem auto; }" }
            }
            body {
                h1 { "sofi and Lit" }
                my-card heading="Counter" {
                    my-counter id="clicks" step=(2) { "Clicks" }
                    p id="log" { "click a button" }
                    my-counter slot="footer" count=(5) { "Footer slot" }
                }
                my-card id="closable" heading="Closable" closable style={ --my-card-padding: "2rem"; } {
                    "Padding comes from a typed custom property."
                }
                script { (PreEscaped(script)) }
            }
        }
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let app = Router::new().route("/", get(page)).merge(slay::router());
    let port = std::env::var("PORT").unwrap_or_else(|_| "3000".into());
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?;
    println!("http://{}", listener.local_addr()?);
    axum::serve(listener, app).await
}
