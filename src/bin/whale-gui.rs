#[path = "../gui/mod.rs"]
mod gui;

fn main() {
    if std::env::args().skip(1).any(|arg| arg == "--version") {
        println!("whale-gui {}", whale::VERSION);
        return;
    }
    gui::run();
}
