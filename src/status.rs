//! Reads cast's status file, which says how each TV is doing. screed's README describes it.

use std::str::Chars;

/// Where cast keeps its files, in screed's folder.
pub const CAST_FOLDER: &str = ".cast";
pub const FILE_NAME: &str = "status.json";

#[derive(Debug, Clone, PartialEq)]
pub struct Tv {
    pub name: String,
    pub state: TvState,
    /// Why, for people.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TvState {
    /// The page is up, as far as cast can tell.
    Casting,
    Failed,
    /// It isn't up, but nothing is wrong: cast is starting, or the TV is in use.
    Waiting,
}

/// Finds the TVs in the file's JSON. It's only a list of objects that hold text, so this
/// doesn't need all of JSON. It skips anything it doesn't know, in case screed adds more.
pub fn parse(json: &str) -> Vec<Tv> {
    let mut tvs = Vec::new();
    let (mut name, mut state, mut text) = (None, None, None);
    let (mut last, mut key) = (None, None);
    let mut chars = json.chars();
    while let Some(char) = chars.next() {
        match char {
            '"' => {
                let string = read_string(&mut chars);
                match key.take().as_deref() {
                    None => last = Some(string),
                    Some("name") => name = Some(string),
                    Some("state") => state = Some(string),
                    Some("text") => text = Some(string),
                    Some(_) => {}
                }
            }
            ':' => key = last.take(),
            '{' | '[' | ',' => key = None,
            '}' => {
                if let (Some(name), Some(state), Some(text)) =
                    (name.take(), state.take(), text.take())
                {
                    let state = match state.as_str() {
                        "casting" => TvState::Casting,
                        "failed" => TvState::Failed,
                        _ => TvState::Waiting,
                    };
                    tvs.push(Tv { name, state, text });
                }
            }
            _ => {}
        }
    }
    tvs
}

/// Reads up to the closing quote.
fn read_string(chars: &mut Chars) -> String {
    let mut units = Vec::new(); // UTF-16, because that's what \u has.
    while let Some(char) = chars.next() {
        let char = match char {
            '"' => break,
            '\\' => match chars.next() {
                Some('u') => {
                    let code: String = chars.by_ref().take(4).collect();
                    units.push(u16::from_str_radix(&code, 16).unwrap_or(0xfffd));
                    continue;
                }
                // Line breaks and the like, which don't fit in a menu.
                Some('n' | 'r' | 't' | 'b' | 'f') => ' ',
                Some(other) => other,
                None => break,
            },
            char => char,
        };
        units.extend_from_slice(char.encode_utf16(&mut [0; 2]));
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tv(name: &str, state: TvState, text: &str) -> Tv {
        let (name, text) = (name.to_owned(), text.to_owned());
        Tv { name, state, text }
    }

    #[test]
    fn reads_what_screed_writes() {
        let json = r#"{
  "tvs": [
    {
      "name": "Office TV",
      "state": "casting",
      "text": "Casting."
    },
    {
      "name": "Den",
      "state": "failed",
      "text": "Couldn't cast: no"
    },
    {
      "name": "Attic",
      "state": "starting",
      "text": "Looking for the Chromecast."
    }
  ]
}
"#;
        assert_eq!(
            parse(json),
            [
                tv("Office TV", TvState::Casting, "Casting."),
                tv("Den", TvState::Failed, "Couldn't cast: no"),
                tv("Attic", TvState::Waiting, "Looking for the Chromecast."),
            ]
        );
    }

    #[test]
    fn copes_with_awkward_text() {
        let json = r#"{"tvs":[{"name":"\"Big\" {TV}, é","state":"waiting",
            "text":"A\\B:\n\u0007\ud83d\udcfa"}]}"#;
        assert_eq!(
            parse(json),
            [tv(
                "\"Big\" {TV}, é",
                TvState::Waiting,
                "A\\B: \u{7}\u{1f4fa}"
            )]
        );
    }

    #[test]
    fn skips_what_it_does_not_know() {
        let json = r#"{"version":2,"by":"cast","tvs":[{"name":"A","since":5,"tags":["x","y"],
            "state":"asleep","ok":true,"text":"Zzz"},{"name":"B"}]}"#;
        assert_eq!(parse(json), [tv("A", TvState::Waiting, "Zzz")]);
    }

    #[test]
    fn finds_nothing_in_a_broken_file() {
        for json in ["", "{", "hello", r#"{"tvs":[]}"#, r#"{"tvs":[{"name":"A\"#] {
            assert_eq!(parse(json), []);
        }
    }
}
