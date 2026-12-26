//! Reads float.conf, which has a `name = value` on each line.

use std::error::Error;
use std::fs;
use std::net::{AddrParseError, IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use crate::tv;

pub const FILE_NAME: &str = "float.conf";

#[derive(Debug, PartialEq)]
pub struct Settings {
    pub bun: PathBuf,
    pub screed: PathBuf,
    pub port: u16,
    /// The TV to turn off when the PC is locked, if any.
    pub samsung_tv: Option<SocketAddr>,
}

/// The settings file in the program's folder, or the nearest folder above it. So a build
/// in `target\release` finds the one at the top of the project.
pub fn find(program: &Path) -> Result<PathBuf, String> {
    program
        .ancestors()
        .skip(1)
        .map(|folder| folder.join(FILE_NAME))
        .find(|file| file.is_file())
        .ok_or_else(|| {
            format!("There's no {FILE_NAME} next to float or in a folder above it. See README.md.")
        })
}

/// Reads the file, and checks that Bun and screed are where it says.
pub fn load(file: &Path) -> Result<Settings, Box<dyn Error>> {
    let settings = parse(&fs::read_to_string(file)?)
        .map_err(|error| format!("Can't use {}: {error}", file.display()))?;
    for path in [&settings.bun, &settings.screed] {
        if !path.exists() {
            let (file, path) = (file.display(), path.display());
            return Err(format!("{file} says {path}, which isn't there.").into());
        }
    }
    Ok(settings)
}

fn parse(text: &str) -> Result<Settings, String> {
    let (mut bun, mut screed, mut port, mut samsung_tv) = (None, None, 4321, None);
    // Notepad may put a byte order mark at the start.
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            return Err(format!("This line has no \"=\": {line}"));
        };
        let value = value.trim();
        match name.trim() {
            "bun" => bun = Some(PathBuf::from(value)),
            "screed" => screed = Some(PathBuf::from(value)),
            "port" => {
                port = value
                    .parse()
                    .ok()
                    .filter(|port| *port != 0)
                    .ok_or_else(|| format!("This isn't a port: {value}"))?;
            }
            "samsung-tv" => {
                // With a port, it's a test's made-up TV.
                let address = value.parse().or_else(|_| {
                    let address = value.parse::<IpAddr>()?;
                    Ok::<_, AddrParseError>(SocketAddr::new(address, tv::PORT))
                });
                samsung_tv =
                    Some(address.map_err(|_| format!("This isn't an IP address: {value}"))?);
            }
            other => return Err(format!("There's no setting named \"{other}\".")),
        }
    }
    Ok(Settings {
        bun: bun.ok_or("\"bun\" is missing.")?,
        screed: screed.ok_or("\"screed\" is missing.")?,
        port,
        samsung_tv,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_example() {
        let settings = parse(include_str!("../float.example.conf")).unwrap();
        assert_eq!(settings.bun, Path::new(r"C:\path\to\bun.exe"));
        assert_eq!(settings.screed, Path::new(r"C:\path\to\screed"));
        assert_eq!(settings.port, 4321);
        assert_eq!(settings.samsung_tv, None);
    }

    #[test]
    fn reads_the_address_of_a_tv() {
        let tv = |value: &str| parse(&format!("bun = a\nscreed = b\nsamsung-tv = {value}"));
        for (value, expected) in [
            ("192.0.2.10", "192.0.2.10:55000"),
            ("127.0.0.1:5000", "127.0.0.1:5000"),
        ] {
            let expected = expected.parse().unwrap();
            assert_eq!(tv(value).unwrap().samsung_tv, Some(expected));
        }
        assert!(tv("Office TV").unwrap_err().contains("Office TV"));
        assert!(tv("").is_err());
    }

    #[test]
    fn copes_with_windows_line_endings_and_a_byte_order_mark() {
        let settings = parse("\u{feff}bun=a b.exe\r\nscreed = c\r\nport = 5000\r\n").unwrap();
        assert_eq!(settings.bun, Path::new("a b.exe"));
        assert_eq!(settings.port, 5000);
    }

    #[test]
    fn says_what_is_wrong() {
        assert!(parse("bun = a").unwrap_err().contains("screed"));
        assert!(parse("bun = a\nscreed = b\nport = x").is_err());
        assert!(parse("bnu = a").unwrap_err().contains("bnu"));
        assert!(parse("hello").unwrap_err().contains("hello"));
    }
}
