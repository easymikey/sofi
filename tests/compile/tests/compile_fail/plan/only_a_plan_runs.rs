// Only a plan writes or prints; an `Elements` description cannot.
fn main() {
    sofi::maud::Elements::new("x.json").run();
}
