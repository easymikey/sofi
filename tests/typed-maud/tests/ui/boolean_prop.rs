use kitgen::prelude::*;

#[component(crate = kitgen)]
fn local_panel(open: bool, note: Option<bool>) -> Markup {
    html! { div data-open?[open] data-note?[note.unwrap_or_default()] {} }
}

fn main() {
    let enabled = true;
    let _ = html! { local-panel open[!enabled] note=(enabled); };
    let _ = html! { local-panel open?[enabled] note=[Some(enabled)]; };
    let _ = html! { local-panel open?(enabled); };
    let _ = html! { local-panel open[]; };
    let _ = html! { local-panel open?[]; };
    let _ = html! { local-panel open=(); };
    let _ = html! { local-panel note=[]; };
}
