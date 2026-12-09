fn main() {
    if let Err(error) = brewhale::cli::public_main() {
        eprintln!("Error: {error}");
        std::process::exit(1);
    }
}
