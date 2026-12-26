//! A tray app that runs screed's server and cast with no windows, and takes the
//! dashboard off the TV while this PC is locked.

#![windows_subsystem = "windows"]

mod app;
mod control;
mod log;
mod process;
mod settings;
mod tray;
mod windows;

use std::error::Error;
use std::{env, fs};

use app::App;

fn main() {
    let result = match env::args().nth(1).as_deref() {
        None => run(),
        Some("--start-at-login") => windows::start_at_login(true)
            .map(|()| windows::tell("float will start when you sign in to Windows.")),
        Some("--no-start-at-login") => windows::start_at_login(false)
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
    let name = settings::FILE_NAME;
    let file = settings::find(&env::current_exe()?).ok_or_else(|| {
        format!("There's no {name} next to float or in a folder above it. See README.md.")
    })?;
    let settings = settings::parse(&fs::read_to_string(&file)?)
        .map_err(|error| format!("Can't use {}: {error}", file.display()))?;
    for path in [&settings.bun, &settings.screed] {
        if !path.exists() {
            return Err(format!("{name} says {}, which isn't there.", path.display()).into());
        }
    }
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
