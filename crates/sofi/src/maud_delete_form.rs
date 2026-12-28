include!(concat!(env!("OUT_DIR"), "/elements.rs"));

fn delete_form() -> maud::Markup {
    maud::html! {
        form {
            (SlButton::new().variant(SlButtonVariant::Danger).children(maud::html! { "Delete" }))
        }
    }
}
