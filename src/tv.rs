//! Turns off a Samsung TV over the network, by pressing a button on its remote. This is
//! how phone apps did it for TVs from about 2010 to 2013. Newer ones work differently.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Where these TVs listen.
pub const PORT: u16 = 55000;
/// The TV remembers who it has allowed by this name, and shows it when it asks.
const NAME: &str = "float";
/// Only turns the TV off. The remote's own button, `KEY_POWER`, would also turn it on.
const OFF: &str = "KEY_POWEROFF";
const CONNECT_TIME: Duration = Duration::from_secs(5);
/// The first time, someone has to find the TV's remote and allow it.
const ALLOW_TIME: Duration = Duration::from_secs(60);

/// Takes up to a minute if the TV has to ask someone. `cancelled` is checked after that,
/// because the TV may be wanted again by then.
pub fn turn_off(address: SocketAddr, cancelled: &AtomicBool) -> Result<(), String> {
    let mut stream = TcpStream::connect_timeout(&address, CONNECT_TIME)
        .map_err(|error| format!("it can't be reached, or is already off: {error}"))?;
    talk(&mut stream, cancelled).map_err(|error| error.to_string())
}

/// These TVs leave the network when they're off. This doesn't say who's asking, so the TV
/// has nothing to show.
pub fn is_on(address: SocketAddr) -> bool {
    TcpStream::connect_timeout(&address, CONNECT_TIME).is_ok()
}

fn talk(stream: &mut TcpStream, cancelled: &AtomicBool) -> io::Result<()> {
    let this_pc = stream.local_addr()?.ip().to_string();
    stream.set_read_timeout(Some(ALLOW_TIME))?;
    let hello = [&[0x64, 0], &*text(&this_pc), &*text(NAME), &*text(NAME)].concat();
    stream.write_all(&packet(&hello))?;
    loop {
        match read_answer(stream)?[..] {
            [0x64, 0, 1, ..] => break,
            [0x64, ..] => return Err(io::Error::other("it doesn't allow float")),
            [0x65, ..] => return Err(io::Error::other("nobody allowed float on the TV")),
            _ => {} // It's asking someone, or it's about something else.
        }
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::Error::other("it's wanted again"));
    }
    stream.set_read_timeout(Some(CONNECT_TIME))?;
    stream.write_all(&packet(&[&[0, 0, 0], &*text(OFF)].concat()))?;
    // Hanging up before it answers could lose the press.
    while !read_answer(stream)?.starts_with(&[0]) {}
    Ok(())
}

/// A message, with an empty name for the app that it's from.
fn packet(body: &[u8]) -> Vec<u8> {
    [&[0, 0, 0], &*with_length(body)].concat()
}

fn text(text: &str) -> Vec<u8> {
    with_length(base64(text.as_bytes()).as_bytes())
}

/// Only for short things, so the length always fits.
fn with_length(bytes: &[u8]) -> Vec<u8> {
    [&(bytes.len() as u16).to_le_bytes(), bytes].concat()
}

/// Each answer is a byte, the TV's name for the app, and what it says.
fn read_answer(stream: &mut impl Read) -> io::Result<Vec<u8>> {
    stream.read_exact(&mut [0])?;
    read_with_length(stream)?;
    read_with_length(stream)
}

fn read_with_length(stream: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut length = [0; 2];
    stream.read_exact(&mut length)?;
    let mut bytes = vec![0; u16::from_le_bytes(length).into()];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for three in bytes.chunks(3) {
        let at = |i| u32::from(*three.get(i).unwrap_or(&0));
        let bits = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..4 {
            text.push(if i > three.len() {
                '='
            } else {
                DIGITS[(bits >> (18 - 6 * i) & 63) as usize].into()
            });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_base64() {
        for (bytes, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("KEY_POWEROFF", "S0VZX1BPV0VST0ZG"),
        ] {
            assert_eq!(base64(bytes.as_bytes()), expected);
        }
    }

    #[test]
    fn reads_one_answer_at_a_time() {
        // What a real TV said, with a name added to the first one.
        let mut stream = &b"\x00\x02\x00tv\x06\x00\x0a\x00\x02\x00\x00\x00\
            \x00\x00\x00\x04\x00\x64\x00\x01\x00\x00\x00"[..];
        assert_eq!(read_answer(&mut stream).unwrap(), [10, 0, 2, 0, 0, 0]);
        assert_eq!(read_answer(&mut stream).unwrap(), [0x64, 0, 1, 0]);
        assert!(read_answer(&mut stream).is_err(), "it was cut short");
    }
}
