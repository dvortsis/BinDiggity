//! `BinDiggity.exe`: the application with its own window. `bindiggity-app` is the same
//! application for a console, a service or Docker.
#![allow(non_snake_case)]
#![windows_subsystem = "windows"]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    bindiggity_desktop::shell::run()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("The app window is for Windows. Run bindiggity-app and open it in a browser.");
    std::process::ExitCode::FAILURE
}
