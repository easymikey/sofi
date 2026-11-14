//! Serves every `fixtures/ui-kit` component, rendered by the maud code sofi
//! generates and upgraded in the browser by the real Lit modules.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};

use maud::{DOCTYPE, Markup, PreEscaped, html};

include!(concat!(env!("OUT_DIR"), "/elements.rs"));

/// Where `sofi vendor` puts the library and its dependencies.
fn vendor() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("static/vendor")
}

const PAGE_CSS: &str = "body{font-family:system-ui,sans-serif;max-width:48rem;margin:2rem auto;padding:0 1rem;line-height:1.5;color:#111827} section{margin:2rem 0} h2{border-bottom:1px solid #e5e7eb;padding-bottom:.25rem} ui-badge,ui-button{margin-right:.5rem} #log{background:#f3f4f6;border-radius:.5rem;padding:.5rem;min-height:3rem}";

fn page() -> Markup {
    // The generated import map points the library and `lit` at `/vendor`.
    let scripts = script_markup(&[Tag::UiBadge, Tag::UiButton, Tag::UiCard, Tag::UiList]);
    let press = UiButtonEvent::UiPress.as_str();
    let log = format!(
        r#"const log = document.getElementById('log');
        // ui-press does not bubble: listen on each button.
        document.querySelectorAll('ui-button').forEach((button) =>
          button.addEventListener('{press}', (event) => {{
            log.textContent += `{press} ${{JSON.stringify(event.detail)}}\n`;
          }}));"#
    );
    let badge_style = UiBadgeStyle::new().background("#fde68a").to_string();
    // `host::part(label)` from the generated part enum.
    let part_rule = format!(
        "{} {{ background: #bbf7d0; text-transform: uppercase; }}",
        UiBadgePart::Label.selector("ui-badge.parted")
    );
    let tone_style = UiButtonStyle::new().color("tomato").to_string();
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                title { "sofi browser demo" }
                (importmap_markup())
                (scripts)
                style { (PreEscaped(PAGE_CSS)) (PreEscaped(part_rule)) }
            }
            body {
                h1 { "sofi browser demo" }
                p {
                    "Every element below was written by the maud code sofi generates from "
                    code { "fixtures/ui-kit/dist/custom-elements.json" }
                    ", then upgraded by the real Lit modules. No CDN: the import map is generated and every module comes from "
                    code { "/vendor" } ", copied by " code { "sofi vendor" } "."
                }
                p {
                    "Server render sets attributes only. It cannot set properties declared without an attribute: "
                    code { "ui-card" } " " code { "header" } " and " code { "ui-list" } " " code { "selected" }
                    " (the generated code leaves them out). Lit renders in the browser; the server sends light DOM and slotted content."
                }
                section {
                    h2 { "ui-badge" }
                    (UiBadge::new().children(html! { "medium (default)" }))
                    (UiBadge::new().size(Size::Small).children(html! { "small" }))
                    (UiBadge::new().size(Size::Large).busy(true).children(html! { "large, busy" }))
                    p { "Typed custom property and part selector:" }
                    (UiBadge::new().style(badge_style).children(html! { "--ui-badge-background" }))
                    (UiBadge::new().class("parted").children(html! { "::part(label)" }))
                }
                section {
                    h2 { "ui-button" }
                    p { "Click a button: its " code { (press) } " event and typed " code { "detail" } " land in the box below." }
                    (UiButton::new().children(html! { "primary" }))
                    (UiButton::new().variant(Variant::Secondary).tone(UiButtonTone::Accent).children(html! { "secondary, accent" }))
                    (UiButton::new().variant(Variant::Danger).children(html! { "danger" }))
                    (UiButton::new().disabled(true).children(html! { "disabled" }))
                    (UiButton::new().label("with icon").style(tone_style)
                        .icon_markup(html! { "★ " }).children(html! { "icon slot + --ui-button-color" }))
                    pre id="log" {}
                }
                section {
                    h2 { "ui-card" }
                    (UiCard::new().heading("Body only").children(html! { "The default slot." }))
                    (UiCard::new().heading("With footer").children(html! { "The default slot." })
                        .footer_markup(html! { em { "The footer slot." } }))
                }
                section {
                    h2 { "ui-list" }
                    p { "Array and object properties travel as JSON attributes." }
                    (UiList::new().items(["one", "two", "three"].map(String::from).to_vec())
                        .config(ListConfig { dense: true, columns: 2.0 })
                        .children(html! { "extra slotted content" }))
                }
                script { (PreEscaped(log)) }
            }
        }
    }
}

/// The content type for a file, chosen by its extension.
fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("js" | "mjs") => "text/javascript",
        Some("css") => "text/css",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// The response for a request path: the page, a vendored file, or 404.
fn respond(path: &str) -> (&'static str, &'static str, Vec<u8>) {
    if path == "/" {
        return ("200 OK", "text/html; charset=utf-8", page().into_string().into_bytes());
    }
    let file = path
        .strip_prefix("/vendor/")
        .filter(|rest| !rest.split('/').any(|part| part == ".." || part.contains('\\')))
        .and_then(|rest| Some((rest, std::fs::read(vendor().join(rest)).ok()?)));
    match file {
        Some((rest, body)) => ("200 OK", content_type(Path::new(rest)), body),
        None => ("404 Not Found", "text/plain", b"not found".to_vec()),
    }
}

fn serve(mut stream: TcpStream) -> std::io::Result<()> {
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let path = line.split(' ').nth(1).unwrap_or("/");
    let (status, kind, body) = respond(path);
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}

fn main() -> std::io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    println!("http://{}", listener.local_addr()?);
    for stream in listener.incoming() {
        // One bad connection must not stop the demo.
        if let Err(error) = stream.and_then(serve) {
            eprintln!("{error}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_type_follows_the_extension() {
        assert_eq!(content_type(Path::new("a.js")), "text/javascript");
        assert_eq!(content_type(Path::new("a.mjs")), "text/javascript");
        assert_eq!(content_type(Path::new("a.css")), "text/css");
        assert_eq!(content_type(Path::new("a.json")), "application/json");
        assert_eq!(content_type(Path::new("a.svg")), "image/svg+xml");
        assert_eq!(content_type(Path::new("a.woff2")), "application/octet-stream");
        assert_eq!(content_type(Path::new("a")), "application/octet-stream");
    }
}
