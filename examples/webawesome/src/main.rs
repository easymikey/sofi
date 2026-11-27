use axum::{Router, routing::get};
use maud::{DOCTYPE, Markup, html};
use tower_http::services::ServeDir;

#[allow(dead_code)]
mod ui;

use ui::{
    Tag, WaBadge, WaBadgeVariant, WaButton, WaButtonAppearance, WaButtonType, WaButtonVariant,
    WaCallout, WaCalloutVariant, WaCard, WaDialog, WaInput, WaInputType, WaOption, WaSelect,
    WaSwitch, WaTab, WaTabGroup, WaTabPanel, import_map_markup, script_tags_markup,
};

const STYLES: &str = "/vendor/@awesome.me/webawesome@3.15.0/dist/styles/webawesome.css";

async fn page() -> Markup {
    let profile = WaCard::new()
        .with_header(true)
        .with_footer(true)
        .header_markup(html! {
            strong { "Profile " }
            (WaBadge::new().variant(WaBadgeVariant::Success).children(html! { "Verified" }))
        })
        .children(html! {
            form {
                (WaInput::new().name("name").label("Name").value("Ada Lovelace").required(true).with_clear(true))
                (WaInput::new().r#type(WaInputType::Email).name("email").label("Email").hint("We never share it"))
                (WaSelect::new().name("role").label("Role").value("dev").children(html! {
                    (WaOption::new().value("dev").children(html! { "Developer" }))
                    (WaOption::new().value("ops").children(html! { "Operations" }))
                }))
                (WaSwitch::new().name("news").checked(true).children(html! { "Email me updates" }))
            }
        })
        .footer(
            WaButton::new()
                .variant(WaButtonVariant::Brand)
                .r#type(WaButtonType::Submit)
                .children(html! { "Save" }),
        );
    let danger = WaButton::new()
        .variant(WaButtonVariant::Danger)
        .appearance(WaButtonAppearance::Outlined)
        .data("dialog", "open confirm")
        .children(html! { "Delete account" });
    let dialog = WaDialog::new()
        .id("confirm")
        .label("Delete account?")
        .children(html! { "This cannot be undone." })
        .footer(WaButton::new().data("dialog", "close").children(html! { "Cancel" }));
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi and Web Awesome" }
                link rel="stylesheet" href=(STYLES);
                (import_map_markup())
                (script_tags_markup(&[
                    Tag::WaBadge, Tag::WaButton, Tag::WaCallout, Tag::WaCard, Tag::WaDialog,
                    Tag::WaInput, Tag::WaOption, Tag::WaSelect, Tag::WaSwitch, Tag::WaTab,
                    Tag::WaTabGroup, Tag::WaTabPanel,
                ]))
                style { "body { font-family: var(--wa-font-family-body); max-width: 40rem; margin: 2rem auto; }" }
            }
            body {
                h1 { "Account settings" }
                (WaCallout::new().variant(WaCalloutVariant::Brand).children(html! { "Changes apply to every device." }))
                (WaTabGroup::new().active("profile").nav([
                    WaTab::new().panel("profile").children(html! { "Profile" }),
                    WaTab::new().panel("security").children(html! { "Security" }),
                ]).children(html! {
                    (WaTabPanel::new().name("profile").children(html! { (profile) }))
                    (WaTabPanel::new().name("security").children(html! {
                        p { "Closing the account removes your data." }
                        (danger)
                    }))
                }))
                (dialog)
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
