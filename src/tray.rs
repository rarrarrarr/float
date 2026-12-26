//! The tray icon and its menu.

use std::error::Error;

use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
use tray_icon::{BadIcon, Icon, TrayIcon, TrayIconBuilder};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON, SendMessageW};

use crate::control::{Control, Look};
use crate::windows::taskbar_created;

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
    /// The look and tooltip that the icon has now.
    shown: Option<(Look, String)>,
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
            .with_icon(draw(Look::Idle)?)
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
        self.cast.set_text(cast);
        self.pause.set_text(if control.is_paused() {
            "Resume casting"
        } else {
            "Pause casting"
        });

        let now = (control.look(), tooltip);
        if self.shown.as_ref() == Some(&now) {
            return true;
        }
        let ok = self.icon.set_icon(draw(now.0).ok()).is_ok()
            && self.icon.set_tooltip(Some(&now.1)).is_ok();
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

fn draw(look: Look) -> Result<Icon, BadIcon> {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as u32;
    Icon::from_rgba(pixels(look, size), size, size)
}

fn pixels(look: Look, size: u32) -> Vec<u8> {
    // Each pixel is the average of a grid of points, which smooths the edges.
    const POINTS: u32 = 4;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut hits) = ([0u32; 3], 0);
            for point in 0..POINTS * POINTS {
                let at = |pixel: u32, part: u32| {
                    (pixel as f32 + (part as f32 + 0.5) / POINTS as f32) / size as f32
                };
                if let Some(color) = color_at(look, at(x, point % POINTS), at(y, point / POINTS)) {
                    hits += 1;
                    for (total, part) in sum.iter_mut().zip(color) {
                        *total += u32::from(part);
                    }
                }
            }
            rgba.extend(sum.map(|total| total.checked_div(hits).unwrap_or(0) as u8));
            rgba.push((hits * 255 / (POINTS * POINTS)) as u8);
        }
    }
    rgba
}

/// Draws a TV: filled in while casting, with a "!" if there's a problem, and otherwise
/// empty. `x` and `y` go from 0 to 1, and None is see-through.
fn color_at(look: Look, x: f32, y: f32) -> Option<[u8; 3]> {
    // Shows up on both a light and a dark taskbar.
    const FRAME: [u8; 3] = [140, 140, 140];
    const GREEN: [u8; 3] = [46, 170, 80];
    const RED: [u8; 3] = [220, 60, 50];
    const WHITE: [u8; 3] = [255, 255, 255];
    let within = |left: f32, top: f32, right: f32, bottom: f32| {
        (left..right).contains(&x) && (top..bottom).contains(&y)
    };

    if within(0.125, 0.1875, 0.875, 0.6875) {
        let mark = within(0.4375, 0.25, 0.5625, 0.5) || within(0.4375, 0.5625, 0.5625, 0.625);
        match look {
            Look::Casting => Some(GREEN),
            Look::Problem if mark => Some(WHITE),
            Look::Problem => Some(RED),
            Look::Idle => None,
        }
    } else if within(0.0, 0.0625, 1.0, 0.8125) || within(0.25, 0.875, 0.75, 1.0) {
        Some(FRAME)
    } else {
        None
    }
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

    #[test]
    fn each_look_is_different_at_any_size() {
        for size in [16, 20, 24, 32] {
            let [casting, idle, problem] =
                [Look::Casting, Look::Idle, Look::Problem].map(|look| pixels(look, size));
            assert_eq!(casting.len(), (size * size * 4) as usize);
            assert!(casting != idle && idle != problem && casting != problem);
        }
    }
}
