#[derive(kitgen::Props)]
struct LabelProps {
    text: String,
}

#[kitgen::component]
fn label(
    #[props]
    #[props]
    #[props(typo)]
    #[props = true]
    input: LabelProps,
) -> maud::Markup {
    maud::html! { (input.text) }
}

fn main() {}
