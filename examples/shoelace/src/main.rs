use axum::{Router, routing::get};
use maud::{DOCTYPE, Markup, PreEscaped, html};
use tower_http::services::ServeDir;

#[allow(dead_code)]
mod ui;

use ui::{
    SlBadge, SlBadgeVariant, SlButton, SlButtonType, SlButtonVariant, SlCard, SlDialog,
    SlDialogEvent, SlInput, SlInputType, SlOption, SlSelect, SlSelectValue, SlSwitch, SlTab,
    SlTabGroup, SlTabPanel, Tag, import_map_markup, script_tags_markup,
};

const THEME: &str = "/vendor/@shoelace-style/shoelace@2.20.1/dist/themes/light.css";

async fn page() -> Markup {
    // the typed event name, so a rename in the manifest breaks the build here
    let hidden = SlDialogEvent::SlAfterHide.as_str();
    let script = format!(
        "const dialog = document.getElementById('confirm');\
         document.getElementById('delete').addEventListener('click', () => dialog.show());\
         document.getElementById('cancel').addEventListener('click', () => dialog.hide());\
         dialog.addEventListener('{hidden}', () => document.getElementById('log').textContent = 'dialog closed');"
    );
    let profile = SlCard::new()
        .header_markup(html! {
            strong { "Profile " }
            (SlBadge::new().variant(SlBadgeVariant::Success).pill(true).children(html! { "Verified" }))
        })
        .children(html! {
            form {
                (SlInput::new().name("name").label("Name").value("Ada Lovelace").required(true).clearable(true))
                br;
                (SlInput::new().r#type(SlInputType::Email).name("email").label("Email").help_text("We never share it"))
                br;
                (SlSelect::new()
                    .name("role")
                    .label("Role")
                    .value(SlSelectValue::One("dev".into()))
                    .children(html! {
                        (SlOption::new().value("dev").children(html! { "Developer" }))
                        (SlOption::new().value("ops").children(html! { "Operations" }))
                    }))
                br;
                (SlSwitch::new().name("news").checked(true).children(html! { "Email me updates" }))
            }
        })
        .footer(SlButton::new().variant(SlButtonVariant::Primary).r#type(SlButtonType::Submit).children(html! { "Save" }));
    let danger = SlButton::new()
        .id("delete")
        .variant(SlButtonVariant::Danger)
        .children(html! { "Delete account" });
    let dialog = SlDialog::new()
        .id("confirm")
        .label("Delete account?")
        .children(html! { "This cannot be undone." })
        .footer(SlButton::new().id("cancel").children(html! { "Cancel" }));
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi and Shoelace" }
                link rel="stylesheet" href=(THEME);
                (import_map_markup())
                (script_tags_markup(&[
                    Tag::SlBadge, Tag::SlButton, Tag::SlCard, Tag::SlDialog, Tag::SlInput,
                    Tag::SlOption, Tag::SlSelect, Tag::SlSwitch, Tag::SlTab, Tag::SlTabGroup,
                    Tag::SlTabPanel,
                ]))
                style { "body { font-family: var(--sl-font-sans); max-width: 40rem; margin: 2rem auto; }" }
            }
            body {
                h1 { "Account settings" }
                (SlTabGroup::new().nav([
                    SlTab::new().panel("profile").active(true).children(html! { "Profile" }),
                    SlTab::new().panel("security").children(html! { "Security" }),
                ]).children(html! {
                    (SlTabPanel::new().name("profile").active(true).children(html! { (profile) }))
                    (SlTabPanel::new().name("security").children(html! {
                        p { "Closing the account removes your data." }
                        (danger)
                        p id="log" {}
                    }))
                }))
                (dialog)
                script type="module" { (PreEscaped(script)) }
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
