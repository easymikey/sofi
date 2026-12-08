// Private filesystem helpers and banner are sealed inside `sofi`.
fn main() {
    let _ = sofi::__private::GENERATED_HEADER;
    let _ = sofi::__private::remove_under;
    let _ = sofi::__private::replace_file;
    let _ = sofi::__private::target_files;
    let _ = sofi::__private::write_under;
}
