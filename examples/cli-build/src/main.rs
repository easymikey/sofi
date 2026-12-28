mod ui {
    include!(concat!(env!("OUT_DIR"), "/ui.rs"));
}

fn main() {
    println!("{}", ui::bundle_head_markup());
    println!("{}", ui::StarterNotice::new().children("Hello from Rust!"));
}
