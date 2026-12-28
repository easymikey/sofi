mod model {
    #[derive(kitgen::Props)]
    #[props(crate = kitgen)]
    pub struct LabelProps {
        pub text: String,
    }
}

use model::LabelProps as AliasProps;

#[kitgen::component(crate = kitgen)]
fn label(props: AliasProps) -> maud::Markup {
    maud::html! { (props.text) }
}

fn main() {
    let _ = maud::Render::render(&Label::new());
}
