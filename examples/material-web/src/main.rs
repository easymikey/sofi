use axum::{Router, routing::get};

sofi::slay!();
use slay::*;

async fn page() -> maud::Markup {
    // the typed event name, so a rename in the manifest breaks the build here
    let closed_event = MdDialogEvent::Closed.as_str();
    let dialog_script = format!(
        "const dialog = document.getElementById('saved');\n\
         document.getElementById('save').addEventListener('click', () => dialog.show());\n\
         dialog.addEventListener('{closed_event}', () => \
         document.getElementById('log').textContent = `closed with ${{dialog.returnValue}}`);"
    );
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi and Material Web" }
                (slay::head())
                style { "body { font-family: system-ui, sans-serif; max-width: 32rem; margin: 2rem auto; } md-outlined-card { display: block; padding: 1rem; } .row { display: flex; gap: 1rem; align-items: center; margin: 1rem 0; } md-outlined-text-field, md-outlined-select { width: 100%; }" }
            }
            body {
                h1 { "New task" }
                md-outlined-card {
                    md-outlined-text-field label="Title" value="Write the docs";
                    div class="row" {
                        md-outlined-select label="Project" {
                            md-select-option value="web" selected { "Web" }
                            md-select-option value="cli" { "CLI" }
                        }
                    }
                    md-chip-set {
                        md-filter-chip label="urgent" selected;
                        md-filter-chip label="blocked";
                    }
                    div class="row" {
                        "Priority"
                        md-slider min=(1) max=(5) value=(3) step=(1) ticks labeled;
                    }
                    div class="row" {
                        md-switch selected aria-label="Notify me";
                        "Notify me"
                    }
                    md-divider;
                    div class="row" {
                        md-filled-button id="save" { "Save" }
                        md-text-button { "Cancel" }
                    }
                    p id="log" { "nothing saved yet" }
                }
                md-dialog id="saved" {
                    div slot="headline" { "Task saved" }
                    form slot="content" id="form" method="dialog" { "The task is on your list." }
                    div slot="actions" {
                        button form="form" value="ok" { "OK" }
                    }
                }
                script { (PreEscaped(dialog_script)) }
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
