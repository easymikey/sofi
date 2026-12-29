use axum::{Router, routing::get};

sofi::slay!();
use slay::*;

async fn page() -> maud::Markup {
    // the typed event name, so a rename in the manifest breaks the build here
    let submit_event = LionFormEvent::Submit.as_str();
    let signup_script = format!(
        "document.getElementById('signup').addEventListener('{submit_event}', () => \
         document.getElementById('log').textContent = 'form submitted');"
    );
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi and Lion" }
                (slay::head())
                style { "body { font-family: system-ui, sans-serif; max-width: 40rem; margin: 2rem auto; }" }
            }
            body {
                h1 { "sofi and Lion" }
                lion-progress-indicator value=(1) max=(2) aria-label="Step 1 of 2";
                lion-form id="signup" {
                    form {
                        lion-input placeholder="Ada Lovelace" { span slot="label" { "Name" } }
                        lion-input-email { span slot="label" { "Email" } }
                        lion-select {
                            span slot="label" { "Role" }
                            select slot="input" name="role" {
                                option value="dev" { "Developer" }
                                option value="design" { "Designer" }
                            }
                        }
                        lion-textarea rows=(3) { span slot="label" { "About you" } }
                        lion-checkbox { span slot="label" { "I accept the terms" } }
                        lion-switch { span slot="label" { "Send me the newsletter" } }
                        lion-button-submit { "Sign up" }
                        lion-button-reset { "Reset" }
                        p id="log" { "fill the form" }
                    }
                }
                script { (PreEscaped(signup_script)) }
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
