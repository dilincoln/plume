//! What the desktop app and the browser client say to each other (see `backend` and `client`).
//!
//! The client is this same program built for the browser. It draws on its own, so moving around
//! the canvas never waits for the network, and asks the desktop app for what a browser can't
//! get by itself:
//!
//! - `GET /feed`: a stream of server-sent events of two kinds. The plain one is the open
//!   document, sent each time it changes. The one named `desk` is what surrounds it: the tabs,
//!   the open tab's file and chat, the recent files, the settings (which providers have a key,
//!   never the keys), the skills and the last thing the person was told;
//! - `POST /edit`: one numbered request, so the feed can say which ones it already shows. Either
//!   what the client changed in the document (see `sync`) or, with `cmd`, something for the
//!   desktop app to do as if it had been done in its own window: `undo`, `redo`; `tab.new`,
//!   `tab.open`, `tab.close`, `tab.reopen`; `open`, `open.sample`, `recent.clear`, `save`,
//!   `save_as`; `export.text` (the client wrote the SVG or HTML), `export.picture` (the desktop
//!   draws the PNG or JPEG); `chat.send`, `chat.stop`, `chat.new`, `chat.open`, `chat.delete`;
//!   `settings` (the choices that changed, and a key when one was typed). What is about one
//!   design (history, file, exports, chat) is dropped when the desktop has moved to another tab
//!   since; `backend::run_command` has the arguments;
//! - `GET /ls?dir=&exts=`: a folder of the desktop's disk for the client's file dialog (folders
//!   and the files with those extensions; no `dir`: beside the open design);
//! - `GET /font?family=&weight=&italic=`: the font file a text style resolves to on the desktop
//!   (the document's own fonts, the computer's, Google's), with how to use it in headers;
//! - `GET /uifont?weight=`: the interface font (400, 500 or 700), which also draws text that
//!   names no family;
//! - `GET /iconfont?family=`: an icon family's font file;
//! - `GET /image?url=`: a picture a fill points at, read beside the design file.
//!
//! Every address takes the link's key as `k`, like the mirror's.

/// The port asked for first ("PLUM" on a phone keypad). Another one is taken when it is busy.
pub const DEFAULT_PORT: u16 = 7586;

/// The font file's key in the font registry (percent-encoded: it holds paths and addresses).
pub const FONT_KEY: &str = "X-Font-Key";
/// The face's number in a font collection file.
pub const FONT_INDEX: &str = "X-Font-Index";
/// The weight to set a variable font to (or the static file's own).
pub const FONT_WEIGHT: &str = "X-Font-Weight";
/// "1" when the family has no italic and the upright face is slanted instead.
pub const FONT_SLANT: &str = "X-Font-Slant";

/// Text made safe for an address or a header: everything but letters, digits and `-_.~` as %XX.
pub fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The text `pct_encode` was given (`+` reads as a space, as forms write it). A broken escape is
/// kept as it is.
pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        match b[i] {
            b'%' if b.get(i + 1).copied().and_then(hex).is_some() && b.get(i + 2).copied().and_then(hex).is_some() => {
                out.push(hex(b[i + 1]).unwrap_or(0) * 16 + hex(b[i + 2]).unwrap_or(0));
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_survives_the_trip_through_an_address() {
        for s in ["Big Shoulders Stencil", "pf:sys:/usr/share/fonts/Ação é.ttf#0:400:0", "a+b&c=d%", "", "100%"] {
            assert_eq!(pct_decode(&pct_encode(s)), s);
        }
        assert_eq!(pct_encode("a b/ç"), "a%20b%2F%C3%A7");
        assert_eq!(pct_decode("Noto+Sans"), "Noto Sans");
        assert_eq!(pct_decode("50%"), "50%");
        assert_eq!(pct_decode("%zz"), "%zz");
    }
}
