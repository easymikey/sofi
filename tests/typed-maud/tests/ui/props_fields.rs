#[derive(kitgen::Props)]
#[props(crate = kitgen)]
struct BadProps {
    new: String,
    children: String,
    active: bool,
    active_if: bool,
}

fn main() {}
