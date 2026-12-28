fn main() {
    if let Err(err) = fanbar::cli_main() {
        eprintln!("fanbar: {err}");
        std::process::exit(1);
    }
}
