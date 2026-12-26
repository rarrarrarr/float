//! A tray app that runs screed's server and cast with no windows, and takes the
//! dashboard off the TV while this PC is locked. It can turn the TV off then too.

#![windows_subsystem = "windows"]

mod app;
mod control;
mod icon;
mod install;
mod log;
mod process;
mod settings;
mod status;
mod tray;
mod tv;
mod windows;

use std::env;
use std::error::Error;

use app::App;

fn main() {
    let result = match env::args().nth(1).as_deref() {
        None => run(),
        Some("--install") => install::install().map(|text| windows::tell(&text)),
        Some("--start-at-login") => install::installed_or_this()
            .and_then(|program| windows::start_at_login(Some(&program)))
            .map(|()| windows::tell("float will start when you sign in to Windows.")),
        Some("--no-start-at-login") => windows::start_at_login(None)
            .map(|()| windows::tell("float won't start when you sign in to Windows.")),
        Some(other) => Err(format!("float doesn't know \"{other}\".").into()),
    };
    if let Err(error) = result {
        log::write(&format!("Can't run: {error}"));
        windows::tell(&error.to_string());
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let Some(_only_one) = windows::only_one() else {
        windows::tell("float is already running. Look for its icon in the taskbar.");
        return Ok(());
    };
    let file = settings::find(&env::current_exe()?)?;
    let settings = settings::load(&file)?;
    let folder = file
        .parent()
        .ok_or("The settings file isn't in a folder.")?;
    log::start(&folder.join("float.log"));

    windows::prepare();
    let window = windows::create_window()?;
    let app = App::new(window, settings, folder)?;
    windows::run(app);
    log::write("Stopped.");
    Ok(())
}
