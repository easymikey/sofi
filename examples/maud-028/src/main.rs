//! A lazy, schema-checked fragment rendered into both a page and an SSE response.
sofi::slay!(pub);
use slay::*;

#[component]
pub fn style_link(href: &str) -> impl ToHtml + '_ {
    html_lazy! { link rel="stylesheet" href=(href); }
}

#[derive(Props)]
pub struct PanelProps<'a> {
    pub title: Slot<'a>,
    pub children: Html,
    pub attrs: Attrs,
}

#[component]
pub fn card_panel(PanelProps { title, children, attrs }: PanelProps<'_>) -> Html {
    html! { section attrs=(attrs) { h2 { (title) } (children) } }
}

fn action(label: &impl ToHtml) -> impl ToHtml + '_ {
    html_lazy! {
        x-button variant="primary"
            hx-post="/save" hx-trigger="click once" hx-swap=(hx_swap!("outerHTML")) {
            (label)
        }
    }
}

fn main() -> Result<(), sofi::htmx::InvalidValue> {
    let href = String::from("/theme.css?v=1&mode=light");
    let refresh: HxTriggers = "saved from:body".parse()?;
    let button = action(&"Save & close");
    let page: maud::Html = html! {
        (DOCTYPE)
        html {
            head { style-link href=(&href); (slay::head()) (slay::scripts()) }
            body { card-panel title="A < B" hx-get="/panel" hx-trigger=(refresh) { (button) } }
        }
    };
    println!("{}", page.into_string());
    println!("{}", sofi::sse::event("saved", &button.to_html()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::action;
    use crate::slay::{Output, Slot, ToHtml, render_fn};

    #[test]
    fn each_render_writes_the_label_once_to_maud_output() -> Result<(), &'static str> {
        let writes = AtomicUsize::new(0);
        let label = render_fn(|out: &mut Output| out.push(writes.fetch_add(1, Ordering::Relaxed)));
        let button = action(&label);
        let before = writes.load(Ordering::Relaxed);
        let _first = button.to_html();
        let first = writes.load(Ordering::Relaxed);
        let _second = button.to_html();
        let second = writes.load(Ordering::Relaxed);
        ([before, first, second] == [0, 1, 2]).then_some(()).ok_or("expected one write per render")
    }

    #[test]
    fn text_is_escaped_once_in_a_streamed_fragment() -> Result<(), &'static str> {
        let text = Slot::from("<&\">");
        let event = sofi::sse::event("label", &text.to_html());
        (event == "event: label\ndata: &lt;&amp;&quot;&gt;\n\n")
            .then_some(())
            .ok_or("unexpected SSE encoding")
    }
}
