fn main() -> Result<(), sofi::cli_build::CliBuildError> {
    sofi::cli_build::sync_out_dir(std::path::Path::new("."))
}
