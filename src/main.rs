//! monirust: a lightweight activity monitor for macOS that shows one row
//! per application. This binary opens the window; `monirust-cli` prints the
//! same table in a terminal.

mod app;
#[cfg(test)]
mod test_folder;

fn main() {
    app::run();
}
