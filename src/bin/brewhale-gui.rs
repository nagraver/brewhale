#[path = "../gui/mod.rs"]
mod gui;

fn main() {
    if std::env::args().skip(1).any(|arg| arg == "--version") {
        println!("brewhale-gui {}", brewhale::VERSION);
        return;
    }
    gui::run();
}
