fn main() {
    if let Err(error) = brewhale::cli::helper_main() {
        eprintln!("Error: {error}");
        std::process::exit(1);
    }
}
