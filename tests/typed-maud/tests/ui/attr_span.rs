mod store_ui {
    use kitgen::prelude::*;

    #[derive(Props)]
    #[props(crate = kitgen)]
    pub struct BadgeProps<'a> {
        #[prop(into)]
        pub label: std::borrow::Cow<'a, str>,
        pub count: u32,
        pub note: Option<u16>,
        pub active: bool,
    }

    #[component(crate = kitgen)]
    pub fn badge(props: BadgeProps<'_>) -> Markup {
        html! { span data-count=(props.count) data-active?[props.active] { (props.label) } }
    }
}

fn main() {
    use {kitgen::prelude::*, store_ui::badge as store_ui_badge};

    let bad_opt = Some("not-a-number");
    let _ = html! { store-ui-badge label="ok" count="bad"; };
    let _ = html! { store-ui-badge label="ok" count=(1_u32) note=[bad_opt]; };
    let _ = html! { store-ui-badge label="ok" count=(1_u32) active?[123]; };
    let _ = html! { store-ui-badge label="ok" count=@if true { "bad" }; };
    let _ = html! { store-ui-badge label="ok" count=(1_u32) unknown="x"; };
    let _ = html! { store-ui-badge label=(123_u32) count=(1_u32); };
}
