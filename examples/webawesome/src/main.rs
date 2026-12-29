use axum::{Router, routing::get};

sofi::slay!();
use slay::*;

async fn page() -> maud::Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi and Web Awesome" }
                (slay::head())
                style { "body { font-family: var(--wa-font-family-body); max-width: 40rem; margin: 2rem auto; }" }
            }
            body {
                h1 { "Account settings" }
                wa-callout variant="brand" { "Changes apply to every device." }
                wa-tab-group active="profile" {
                    wa-tab slot="nav" panel="profile" { "Profile" }
                    wa-tab slot="nav" panel="security" { "Security" }
                    wa-tab-panel name="profile" {
                        wa-card with-header {
                            div slot="header" {
                                strong { "Profile " }
                                wa-badge variant="success" { "Verified" }
                            }
                            form id="profile-form" onsubmit="event.preventDefault(); this.elements.result.value = 'Form submitted';" {
                                wa-input name="name" label="Name" value="Ada Lovelace" required with-clear;
                                wa-input type="email" name="email" label="Email" hint="We never share it";
                                wa-select name="role" label="Role" value="dev" {
                                    wa-option value="dev" { "Developer" }
                                    wa-option value="ops" { "Operations" }
                                }
                                wa-switch name="news" checked { "Email me updates" }
                                output name="result" {}
                                wa-button variant="brand" type="submit" { "Save" }
                            }
                        }
                    }
                    wa-tab-panel name="security" {
                        p { "Closing the account removes your data." }
                        wa-button data-dialog="open confirm" appearance="outlined" variant="danger" { "Delete account" }
                    }
                }
                wa-dialog id="confirm" label="Delete account?" {
                    "This cannot be undone."
                    wa-button slot="footer" data-dialog="close" { "Cancel" }
                }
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
