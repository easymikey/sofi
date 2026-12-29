use axum::{Router, routing::get};

sofi::slay!();
use slay::*;

async fn page() -> maud::Markup {
    // the typed event name, so a rename in the manifest breaks the build here
    let hidden = SlDialogEvent::SlAfterHide.as_str();
    let script = format!(
        "const dialog = document.getElementById('confirm');\
         document.getElementById('delete').addEventListener('click', () => dialog.show());\
         document.getElementById('cancel').addEventListener('click', () => dialog.hide());\
         dialog.addEventListener('{hidden}', () => document.getElementById('log').textContent = 'dialog closed');"
    );
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi and Shoelace" }
                (slay::head())
                style { "body { font-family: var(--sl-font-sans); max-width: 40rem; margin: 2rem auto; }" }
            }
            body {
                h1 { "Account settings" }
                sl-tab-group {
                    sl-tab slot="nav" panel="profile" active { "Profile" }
                    sl-tab slot="nav" panel="security" { "Security" }
                    sl-tab-panel name="profile" active {
                        sl-card {
                            div slot="header" {
                                strong { "Profile " }
                                sl-badge variant="success" pill { "Verified" }
                            }
                            form id="profile-form" onsubmit="event.preventDefault(); this.elements.result.value = 'Form submitted';" {
                                sl-input name="name" label="Name" value="Ada Lovelace" required clearable;
                                sl-input type="email" name="email" label="Email" help-text="We never share it";
                                sl-select name="role" label="Role" value=(SlSelectValue::One("dev".into())) {
                                    sl-option value="dev" { "Developer" }
                                    sl-option value="ops" { "Operations" }
                                }
                                sl-switch name="news" checked { "Email me updates" }
                                output name="result" {}
                                sl-button variant="primary" type="submit" { "Save" }
                            }
                        }
                    }
                    sl-tab-panel name="security" {
                        p { "Closing the account removes your data." }
                        sl-button id="delete" variant="danger" { "Delete account" }
                        p id="log" {}
                    }
                }
                sl-dialog id="confirm" label="Delete account?" {
                    "This cannot be undone."
                    sl-button slot="footer" id="cancel" { "Cancel" }
                }
                script type="module" { (PreEscaped(script)) }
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
