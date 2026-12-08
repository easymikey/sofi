// Private filesystem helpers, banner, and `__private` module are sealed inside `sofi`.
fn main() {
    let _ = sofi::__private::link_under;
    let _ = sofi::GENERATED_HEADER;
    let _ = sofi::remove_under;
    let _ = sofi::replace_file;
    let _ = sofi::target_files;
    let _ = sofi::write_under;
}
