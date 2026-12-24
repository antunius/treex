#[cfg(not(unix))]
compile_error!("treex needs tmux, which doesn't run on native Windows: build and run it inside WSL");

pub mod app;
pub mod config;
pub mod git;
pub mod hooks;
pub mod i18n;
pub mod launch;
pub mod mascot;
pub mod tmux;
pub mod ui;
pub mod update;
pub mod util;
pub mod workspace;
