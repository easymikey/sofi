#[derive(kitgen::Props)]
#[props(crate = kitgen)]
struct LabelProps {
    text: String,
}

#[kitgen::component(crate = kitgen)]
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
