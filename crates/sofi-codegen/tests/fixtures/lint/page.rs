use maud::{Markup, html};

pub fn page(name: &str) -> Markup {
    html! {
        // sl-ignored varient="x" {}
        sl-button.wide #ok variant="primary" data-x="1" href=(name) {
            img src="a.png" slot="prefix";
            "Fine " (name)
        }
        @if name.is_empty() {
            sl-button
                varient="primary" { "Typo" }
        }
        sl-button variant="huge" disabled { "Bad value" }
        sl-button { span slot="footr" { "x" } }
        sl-buton {}
        my-widget anything="goes" {}
    }
}
