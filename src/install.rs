//! Puts a copy of float where it can stay, away from the build folder. So building a new
//! version doesn't need float to quit, and cleaning up doesn't stop it starting at login.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use std::{env, fs, io, thread};

use crate::app::PAUSED_FILE;
use crate::{settings, windows};

/// Where programs go that are only for one user, so this needs no admin rights.
fn folder() -> Result<PathBuf, Box<dyn Error>> {
    let local = env::var_os("LOCALAPPDATA").ok_or("Windows didn't say where LOCALAPPDATA is.")?;
    Ok(PathBuf::from(local).join(r"Programs\float"))
}

/// Installs this copy of float, or updates the installed one, and starts it. The result is
/// what to tell the user.
pub fn install() -> Result<String, Box<dyn Error>> {
    let source = env::current_exe()?;
    let folder = folder()?;
    let target = folder.join("float.exe");
    let is_new = !target.exists();
    if !is_new && fs::canonicalize(&source)? == fs::canonicalize(&target)? {
        return Err("This is the installed float. Run --install with a new build.".into());
    }

    // Everything that can go wrong comes before the running float quits.
    let its_settings = folder.join(settings::FILE_NAME);
    if its_settings.exists() {
        settings::load(&its_settings)?;
    } else {
        let settings = settings::find(&source)?;
        settings::load(&settings)?;
        fs::create_dir_all(&folder)?;
        if settings.with_file_name(PAUSED_FILE).exists() {
            fs::write(folder.join(PAUSED_FILE), "")?;
        }
        fs::copy(settings, its_settings)?;
    }
    let new = folder.join("float.new.exe");
    fs::copy(&source, &new)?;

    windows::quit_running()?;
    let replaced = replace(&new, &target);
    if replaced.is_ok() && is_new {
        // Only the first time, in case the user has turned it off since.
        windows::start_at_login(Some(&target))?;
    }
    if target.exists() {
        // Even if it's still the old one.
        Command::new(&target)
            .current_dir(&folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    }
    replaced?;

    let what = if is_new {
        "float is installed and running, and will start when you sign in to Windows."
    } else {
        "float is updated and running."
    };
    let folder = folder.display();
    Ok(format!("{what}\n\nIts settings and log are in {folder}."))
}

/// Windows, or a virus scanner, can hold on to a program for a moment after it quits.
fn replace(new: &Path, old: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(new, old) {
            Err(_) if tries < 50 => tries += 1,
            result => return result,
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// The float to start at login: the installed one, or this one if there is none.
pub fn installed_or_this() -> Result<PathBuf, Box<dyn Error>> {
    let installed = folder()?.join("float.exe");
    if installed.exists() {
        return Ok(installed);
    }
    Ok(env::current_exe()?)
}
