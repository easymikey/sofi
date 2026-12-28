mod model {
    #[derive(kitgen::Props)]
    pub struct LabelProps {
        pub text: String,
    }
}

use model::LabelProps as AliasProps;

#[kitgen::component]
fn label(props: AliasProps) -> maud::Markup {
    maud::html! { (props.text) }
}

fn main() {
    let _ = maud::Render::render(&Label::new());
}
