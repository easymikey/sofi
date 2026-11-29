use axum::{Router, routing::get};
use maud::{DOCTYPE, Markup, PreEscaped, html};
use tower_http::services::ServeDir;

mod ui {
    #![allow(dead_code)]
    include!(concat!(env!("OUT_DIR"), "/elements.rs"));
}

use ui::{
    MdChipSet, MdDialog, MdDialogEvent, MdDivider, MdFilledButton, MdFilterChip, MdOutlinedCard,
    MdOutlinedSelect, MdOutlinedTextField, MdSelectOption, MdSlider, MdSwitch, MdTextButton, Tag,
    import_map_markup, script_tags_markup,
};

const TAGS: &[Tag] = &[
    Tag::MdOutlinedCard,
    Tag::MdOutlinedTextField,
    Tag::MdOutlinedSelect,
    Tag::MdSelectOption,
    Tag::MdChipSet,
    Tag::MdFilterChip,
    Tag::MdSwitch,
    Tag::MdSlider,
    Tag::MdDivider,
    Tag::MdFilledButton,
    Tag::MdTextButton,
    Tag::MdDialog,
];

async fn page() -> Markup {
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
                (import_map_markup())
                (script_tags_markup(TAGS))
                style { "body { font-family: system-ui, sans-serif; max-width: 32rem; margin: 2rem auto; } md-outlined-card { display: block; padding: 1rem; } .row { display: flex; gap: 1rem; align-items: center; margin: 1rem 0; } md-outlined-text-field, md-outlined-select { width: 100%; }" }
            }
            body {
                h1 { "New task" }
                (MdOutlinedCard::new().children(html! {
                    (MdOutlinedTextField::new().label("Title").value("Write the docs").extra("name", "title"))
                    div class="row" {
                        (MdOutlinedSelect::new().label("Project").children(html! {
                            (MdSelectOption::new().value("web").selected(true).children(html! { "Web" }))
                            (MdSelectOption::new().value("cli").children(html! { "CLI" }))
                        }))
                    }
                    (MdChipSet::new().children(html! {
                        (MdFilterChip::new().label("urgent").selected(true))
                        (MdFilterChip::new().label("blocked"))
                    }))
                    div class="row" {
                        "Priority"
                        (MdSlider::new().min(1).max(5).value(3).step(1).ticks(true).labeled(true))
                    }
                    div class="row" {
                        (MdSwitch::new().selected(true).extra("aria-label", "Notify me"))
                        "Notify me"
                    }
                    (MdDivider::new())
                    div class="row" {
                        (MdFilledButton::new().id("save").children(html! { "Save" }))
                        (MdTextButton::new().children(html! { "Cancel" }))
                    }
                    p id="log" { "nothing saved yet" }
                }))
                (MdDialog::new().id("saved").children(html! {
                    div slot="headline" { "Task saved" }
                    form slot="content" id="form" method="dialog" { "The task is on your list." }
                    div slot="actions" {
                        (MdTextButton::new().extra("form", "form").extra("value", "ok").children(html! { "OK" }))
                    }
                }))
                script { (PreEscaped(dialog_script)) }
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
