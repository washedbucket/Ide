//! The crate's modules, `mount` (state, language loading, language server setup and every command, on a LwLaF builder) and `command_line` (runs the command line mode when asked). `cascade-ide` and the Cascade desktop app share `mount`.
#![allow(clippy::type_complexity, clippy::result_large_err)]

use cascade_ide_extension::{diagnostics, extensions, languages};
use cascade_ide_term::{process, pty, which};

mod buildcache;
mod cli;
mod db;
mod debug;
mod devserver;
mod features;
mod ipc;
mod lang;
mod lsp;
mod lsp_server;
mod markdown;
mod net;
mod preview;
mod settings;
mod templates;
mod toolchain;
mod walkdir;

pub fn command_line() -> Option<i32> {
    cli::wants_cli().then(cli::run)
}

pub fn mount(builder: lwlaf::Builder) -> lwlaf::Builder {
    let state = ipc::AppState::default();
    ipc::init(&state);
    let config_dir = settings::config_dir();
    let project = std::env::args().nth(1).map(std::path::PathBuf::from);
    let mut dirs = vec![config_dir.as_path()];
    let project_cfg = project.as_ref().map(|p| p.join(".cascade-ide"));
    if let Some(p) = &project_cfg {
        dirs.push(p.as_path());
    }
    let errors = lang::user::load(&dirs);
    for e in &errors {
        eprintln!("cascade-ide: {e}");
    }
    std::thread::spawn(|| {
        lang::languages();
    });
    let builder = builder
        .manage(state)
        .manage(db::commands::DbState::default())
        .manage(features::commands::FeatureState::default())
        .plugin(lwlaf::Plugin::new("ide").setup(|app| lsp::init(app.clone())));
    features::commands::lwlaf_commands(db::commands::lwlaf_commands(ipc::lwlaf_commands(builder)))
}
