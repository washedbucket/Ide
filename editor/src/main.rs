//! Starts Cascade IDE: the window, the interface and the command line.

#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

fn main() {
    if let Some(code) = cascade_ide::command_line() {
        std::process::exit(code);
    }
    let builder = lwlaf::Builder::new().background_color("#141414").setup(|app| app.set_title("Cascade IDE"));
    let options = lwlaf::Options { source: interface(), ..Default::default() };
    match cascade_ide::mount(builder).run_with(options) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("cascade-ide: {e}");
            std::process::exit(1);
        }
    }
}

/// The interface folder: `CASCADE_IDE_UI`, else `ui/` beside the program, else the source tree's in a debug build.
/// `None` leaves LwLaF to find the pack appended to the executable.
fn interface() -> Option<std::path::PathBuf> {
    let beside = std::env::current_exe().ok().map(|e| e.with_file_name("ui"));
    let tree = cfg!(debug_assertions).then(|| std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/ui")));
    std::env::var_os("CASCADE_IDE_UI")
        .map(std::path::PathBuf::from)
        .into_iter()
        .chain(beside)
        .chain(tree)
        .find(|ui| ui.join("lwlaf.json").is_file())
}
