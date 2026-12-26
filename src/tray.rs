//! The tray icon and its menu.

use std::error::Error;

use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
use tray_icon::{BadIcon, Icon, TrayIcon, TrayIconBuilder};
use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;

use crate::control::Control;
use crate::icon::{Look, pixels};
use crate::windows::{taskbar_created, tray_icon_size};

/// What the menu can do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    OpenGlance,
    CastNow,
    TogglePause,
    OpenLogs,
    Quit,
}

impl Command {
    /// With the ID of each one's menu item.
    const ALL: [(Command, &str); 5] = [
        (Command::OpenGlance, "glance"),
        (Command::CastNow, "cast"),
        (Command::TogglePause, "pause"),
        (Command::OpenLogs, "logs"),
        (Command::Quit, "quit"),
    ];

    pub fn from_id(id: &str) -> Option<Self> {
        let found = Self::ALL.iter().find(|(_, other)| *other == id);
        found.map(|(command, _)| *command)
    }

    pub fn from_number(number: usize) -> Option<Self> {
        Self::ALL.get(number).map(|(command, _)| *command)
    }

    fn item(self, text: &str) -> MenuItem {
        MenuItem::with_id(Self::ALL[self as usize].1, text, true, None)
    }
}

pub struct Tray {
    icon: TrayIcon,
    server: MenuItem,
    cast: MenuItem,
    pause: MenuItem,
    /// The look, size and tooltip that the icon has now.
    shown: Option<(Look, u32, String)>,
}

impl Tray {
    pub fn new() -> Result<Self, Box<dyn Error>> {
        let server = MenuItem::new("Server", false, None);
        let cast = MenuItem::new("Cast", false, None);
        let pause = Command::TogglePause.item("Pause casting");
        let menu = Menu::with_items(&[
            &server,
            &cast,
            &PredefinedMenuItem::separator(),
            &Command::OpenGlance.item("Open Glance"),
            &Command::CastNow.item("Cast now"),
            &pause,
            &Command::OpenLogs.item("Open logs"),
            &PredefinedMenuItem::separator(),
            &Command::Quit.item("Quit"),
        ])?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_icon(draw(Look::Idle, tray_icon_size())?)
            .build()?;
        Ok(Self {
            icon,
            server,
            cast,
            pause,
            shown: None,
        })
    }

    /// Shows what's going on, if that has changed. False if Windows has no icon to change.
    pub fn show(&mut self, control: &Control) -> bool {
        let server = format!("Server: {}", control.server_status());
        let cast = format!("Cast: {}", control.cast_status());
        // Windows has room for 127 characters, and tray-icon doesn't check.
        let tooltip: String = format!("{server}\n{cast}").chars().take(120).collect();
        self.server.set_text(server);
        // One "&" would underline the next letter. An app or TV can have one in its name.
        self.cast.set_text(cast.replace('&', "&&"));
        self.pause.set_text(if control.is_paused() {
            "Resume casting"
        } else {
            "Pause casting"
        });

        let now = (control.look(), tray_icon_size(), tooltip);
        if self.shown.as_ref() == Some(&now) {
            return true;
        }
        let ok = self.icon.set_icon(draw(now.0, now.1).ok()).is_ok()
            && self.icon.set_tooltip(Some(&now.2)).is_ok();
        // If it didn't work, tray-icon forgot these, so they have to be set again.
        self.shown = ok.then_some(now);
        ok
    }

    /// Adds the icon again, in case Windows lost it or never had it.
    pub fn add_again(&mut self) {
        self.shown = None;
        // tray-icon adds it when it gets this message. Windows sends that for a new taskbar,
        // but not if adding the icon failed because the taskbar was busy.
        unsafe { SendMessageW(self.icon.window_handle(), taskbar_created(), 0, 0) };
    }
}

fn draw(look: Look, size: u32) -> Result<Icon, BadIcon> {
    Icon::from_rgba(pixels(look, size), size, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_survive_the_trip_through_a_message() {
        for (command, id) in Command::ALL {
            assert_eq!(Command::from_id(id), Some(command));
            assert_eq!(Command::from_number(command as usize), Some(command));
        }
        assert_eq!(Command::from_id("other"), None);
        assert_eq!(Command::from_number(99), None);
    }
}
