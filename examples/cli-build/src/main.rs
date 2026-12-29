sofi::slay!();
use slay::*;

fn main() {
    let page: maud::Markup = html! {
        html {
            head { (slay::head()) }
            body { x-button { "Save" } }
        }
    };
    println!("{}", page.into_string());
}
