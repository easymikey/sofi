// Only a plan writes or prints; an `Elements` description cannot.
fn main() {
    sofi::html::Elements::new("x.json").run();
}
