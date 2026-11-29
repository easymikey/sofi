use axum::{Router, routing::get};
use maud::{DOCTYPE, Markup, PreEscaped, html};
use tower_http::services::ServeDir;

mod ui {
    #![allow(dead_code)]
    include!(concat!(env!("OUT_DIR"), "/elements.rs"));
}

use ui::{
    LionButtonReset, LionButtonSubmit, LionCheckbox, LionForm, LionFormEvent, LionInput,
    LionInputEmail, LionProgressIndicator, LionSelect, LionSwitch, LionTextarea, Tag,
    import_map_markup, script_tags_markup,
};

const TAGS: &[Tag] = &[
    Tag::LionForm,
    Tag::LionInput,
    Tag::LionInputEmail,
    Tag::LionTextarea,
    Tag::LionSelect,
    Tag::LionCheckbox,
    Tag::LionSwitch,
    Tag::LionButtonSubmit,
    Tag::LionButtonReset,
    Tag::LionProgressIndicator,
];

async fn page() -> Markup {
    // the typed event name, so a rename in the manifest breaks the build here
    let submit_event = LionFormEvent::Submit.as_str();
    let signup_script = format!(
        "document.getElementById('signup').addEventListener('{submit_event}', () => \
         document.getElementById('log').textContent = 'form submitted');"
    );
    let signup = LionForm::new().id("signup").children(html! {
        form {
            (LionInput::new().extra("name", "name").extra("label", "Name").placeholder("Ada Lovelace"))
            (LionInputEmail::new().extra("name", "email").extra("label", "Email"))
            (LionSelect::new().extra("name", "role").extra("label", "Role").children(html! {
                select slot="input" {
                    option value="dev" { "Developer" }
                    option value="design" { "Designer" }
                }
            }))
            (LionTextarea::new().extra("name", "bio").extra("label", "About you").rows(3))
            (LionCheckbox::new().extra("name", "terms").extra("label", "I accept the terms"))
            (LionSwitch::new().extra("name", "news").extra("label", "Send me the newsletter"))
            (LionButtonSubmit::new().children(html! { "Sign up" }))
            (LionButtonReset::new().children(html! { "Reset" }))
            p id="log" { "fill the form" }
        }
    });
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi and Lion" }
                (import_map_markup())
                (script_tags_markup(TAGS))
                style { "body { font-family: system-ui, sans-serif; max-width: 40rem; margin: 2rem auto; }" }
            }
            body {
                h1 { "sofi and Lion" }
                (LionProgressIndicator::new().value(1).max(2).aria_label("Step 1 of 2"))
                (signup)
                script { (PreEscaped(signup_script)) }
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
