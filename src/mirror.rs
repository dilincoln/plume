//! The web mirror: the open Plume window, shown and driven from a browser.
//!
//! Turned on in Settings › Web. Plume then listens on a port and serves one page; the page shows
//! pictures of the window as it is drawn and sends the pointer and the keyboard back, so the
//! browser works the same window the desktop shows (same tabs, same chat, same file dialogs).
//!
//! How it fits together:
//! - a listener thread accepts connections, one thread each, speaking plain HTTP/1.1;
//! - `GET /` is the page, `GET /frame` waits for the next picture (JPEG while things move, a
//!   lossless PNG once they rest), `POST /input` takes what the person did in the browser;
//! - a pacing thread asks egui for a screenshot while a browser is watching: about 30 a second
//!   while the picture changes or the person is working, 2 a second at rest. A screenshot request
//!   also makes a hidden or minimized window draw, so the mirror works with Plume in the
//!   background;
//! - the interface thread adds the browser's input to its own in `raw_input_hook`.
//!
//! Every request must carry the key from the link (`?k=`). Without it any web page open in a
//! browser on this computer could post input to the port, and the mirror reaches everything the
//! window does, the file dialogs included. "Only on this computer" binds 127.0.0.1; without it
//! the port is open to the network (0.0.0.0) and the key is the only guard, sent in the clear.

use eframe::egui::{self, ColorImage};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Between pictures while the window changes or the browser sends input.
const HOT_GAP: Duration = Duration::from_millis(33);
/// Between pictures at rest.
const IDLE_GAP: Duration = Duration::from_millis(500);
/// How long a change or an input keeps the fast pace.
const HOT_FOR: Duration = Duration::from_millis(1000);
/// A picture that hasn't changed for this long is sent again without JPEG's smear.
const SHARP_AFTER: Duration = Duration::from_millis(350);
/// A `/frame` request with nothing new is answered empty after this long (the page asks again).
const POLL_FOR: Duration = Duration::from_secs(25);
/// A browser that hasn't asked for this long is gone.
const VIEWER_GONE: Duration = Duration::from_secs(3);
/// A screenshot that never arrived (the window was closing) stops blocking the next one.
const CAPTURE_LOST: Duration = Duration::from_secs(2);
const MAX_HEADER: usize = 16 * 1024;
/// Room for a browser client's changes: a pasted design travels whole.
const MAX_BODY: usize = 16 * 1024 * 1024;
const JPEG_QUALITY: u8 = 88;

const PAGE: &str = include_str!("mirror.html");

/// What the browser reports, before it is placed in the window (positions are 0..1 of it).
#[derive(Clone, Debug, PartialEq)]
pub enum Remote {
    Move { x: f32, y: f32 },
    Button { x: f32, y: f32, button: egui::PointerButton, pressed: bool, mods: egui::Modifiers },
    Wheel { dx: f32, dy: f32, unit: egui::MouseWheelUnit, mods: egui::Modifiers },
    Key { key: egui::Key, pressed: bool, repeat: bool, mods: egui::Modifiers },
    Text(String),
    Paste(String),
    Copy,
    Cut,
    /// The modifier keys held in the browser changed.
    Mods(egui::Modifiers),
    /// The pointer left the page.
    Leave,
    /// The page lost the keyboard: nothing is held any more.
    Blur,
}

/// Modifier keys from the page's bit set: 1 Alt, 2 Ctrl, 4 Shift, 8 Meta (Cmd, Windows key).
/// A Mac's Cmd counts as the command key here too, so Cmd+S from a Mac saves on any computer.
pub fn mods_from_bits(bits: u64) -> egui::Modifiers {
    let (alt, ctrl, shift, meta) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
    if cfg!(target_os = "macos") {
        egui::Modifiers { alt, ctrl, shift, mac_cmd: meta, command: meta }
    } else {
        egui::Modifiers { alt, ctrl, shift, mac_cmd: false, command: ctrl || meta }
    }
}

/// One entry of the page's input list, or None when it isn't one this Plume understands.
pub fn parse_remote(v: &Value) -> Option<Remote> {
    let num = |k: &str| v.get(k).and_then(|x| x.as_f64()).map(|x| x as f32).filter(|x| x.is_finite());
    let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
    let flag = |k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    let mods = mods_from_bits(v.get("m").and_then(|x| x.as_u64()).unwrap_or(0));
    let at = || Some((num("x")?.clamp(0.0, 1.0), num("y")?.clamp(0.0, 1.0)));
    Some(match v.get("t")?.as_str()? {
        "move" => {
            let (x, y) = at()?;
            Remote::Move { x, y }
        }
        "down" | "up" => {
            let (x, y) = at()?;
            // DOM `button`: 0 main, 1 middle, 2 secondary, 3 back, 4 forward.
            let button = match v.get("b").and_then(|b| b.as_u64()).unwrap_or(0) {
                0 => egui::PointerButton::Primary,
                1 => egui::PointerButton::Middle,
                2 => egui::PointerButton::Secondary,
                3 => egui::PointerButton::Extra1,
                4 => egui::PointerButton::Extra2,
                _ => return None,
            };
            Remote::Button { x, y, button, pressed: v["t"] == "down", mods }
        }
        "wheel" => {
            // DOM `deltaMode`: 0 pixels, 1 lines, 2 pages. The DOM counts down and right as
            // positive; egui counts the content moving down and right, the opposite.
            let unit = match v.get("unit").and_then(|u| u.as_u64()).unwrap_or(0) {
                1 => egui::MouseWheelUnit::Line,
                2 => egui::MouseWheelUnit::Page,
                _ => egui::MouseWheelUnit::Point,
            };
            Remote::Wheel { dx: -num("dx").unwrap_or(0.0), dy: -num("dy").unwrap_or(0.0), unit, mods }
        }
        "key" => Remote::Key { key: egui::Key::from_name(&text("k")?)?, pressed: flag("down"), repeat: flag("repeat"), mods },
        "text" => Remote::Text(text("s").filter(|s| !s.is_empty())?),
        "paste" => Remote::Paste(text("s").filter(|s| !s.is_empty())?.replace("\r\n", "\n")),
        "copy" => Remote::Copy,
        "cut" => Remote::Cut,
        "mods" => Remote::Mods(mods),
        "leave" => Remote::Leave,
        "blur" => Remote::Blur,
        _ => return None,
    })
}

pub(crate) struct State {
    /// For browser clients (see `backend`): the open document as a feed message, its number, a
    /// fingerprint of what it was made from, when it was made, the folder its pictures are read
    /// from, and how many clients are listening.
    pub(crate) feed: Option<Arc<String>>,
    pub(crate) feed_seq: u64,
    pub(crate) feed_sig: Option<u64>,
    pub(crate) feed_at: Instant,
    pub(crate) feed_dir: Option<std::path::PathBuf>,
    pub(crate) feed_clients: usize,
    /// What browser clients asked to change, waiting for the interface thread, and the number
    /// of the last request made for each client (the feed tells them).
    pub(crate) edits: Vec<crate::backend::Edit>,
    pub(crate) acks: Vec<(String, u64)>,
    /// The same for requests that changed the settings (the client holds its own against the
    /// desktop's until then).
    pub(crate) choice_acks: Vec<(String, u64)>,
    /// What surrounds the document (tabs, chat, settings) as a feed message of its own, with
    /// its number, fingerprint and time like the document's.
    pub(crate) desk: Option<Arc<String>>,
    pub(crate) desk_seq: u64,
    pub(crate) desk_sig: Option<u64>,
    pub(crate) desk_at: Instant,
    /// What Plume last told the person (the toast), numbered so a client says each one once.
    pub(crate) notice: (u64, String),
    pub(crate) notice_showing: bool,
    /// The newest picture and its number (0 = none yet).
    seq: u64,
    frame: Option<Arc<ColorImage>>,
    hash: u64,
    /// A screenshot was asked for and hasn't arrived.
    capturing: Option<Instant>,
    /// Input waiting for the interface thread.
    events: Vec<Remote>,
    /// The modifier keys held in the browser, so they can be let go when it disappears.
    mods: egui::Modifiers,
    /// When the browser last sent input.
    input_at: Option<Instant>,
    /// The pointer shape the window wants, as a CSS cursor.
    cursor: &'static str,
    /// `/frame` requests waiting right now, and when one last arrived.
    waiters: usize,
    seen: Option<Instant>,
    hot_until: Instant,
}

pub(crate) struct Shared {
    token: String,
    stop: AtomicBool,
    state: Mutex<State>,
    pub(crate) changed: Condvar,
    pub(crate) ctx: egui::Context,
}

impl Shared {
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

fn watching(st: &State) -> bool {
    st.waiters > 0 || st.seen.is_some_and(|t| t.elapsed() < VIEWER_GONE)
}

/// A running mirror: its address and what it shares with its threads.
pub struct Server {
    pub(crate) shared: Arc<Shared>,
    pub addr: SocketAddr,
    pub local_only: bool,
}

/// The mirror as the window holds it: running, off, or why it couldn't start.
#[derive(Default)]
pub struct Mirror {
    pub server: Option<Server>,
    pub error: Option<String>,
}

impl Mirror {
    /// Start, stop or rebind so the mirror matches the settings. Cheap to call when nothing changed.
    pub fn apply(&mut self, ctx: &egui::Context, on: bool, local_only: bool, port: u16, token: &str) {
        let same = self.server.as_ref().is_some_and(|s| s.local_only == local_only && s.shared.token == token);
        if on && same {
            return;
        }
        self.stop();
        self.error = None;
        if !on {
            return;
        }
        match Server::start(ctx.clone(), local_only, port, token) {
            Ok(s) => self.server = Some(s),
            Err(e) => self.error = Some(e),
        }
    }

    pub fn stop(&mut self) {
        if let Some(s) = self.server.take() {
            s.stop();
        }
    }

    /// The links that open the browser client (the live canvas), like `links`. None when this
    /// Plume was built without the client.
    pub fn client_links(&self) -> Vec<String> {
        if !crate::backend::has_client() {
            return vec![];
        }
        self.links().into_iter().map(|l| l.replacen("/?k=", "/app/?k=", 1)).collect()
    }

    /// The links that open the mirror: this computer's first, then (when open to the network) the
    /// address other devices on the network reach it at.
    pub fn links(&self) -> Vec<String> {
        let Some(s) = &self.server else { return vec![] };
        let port = s.addr.port();
        let mut out = vec![format!("http://127.0.0.1:{port}/?k={}", s.shared.token)];
        if !s.local_only {
            if let Some(ip) = lan_ip() {
                out.push(format!("http://{ip}:{port}/?k={}", s.shared.token));
            }
        }
        out
    }

    /// A browser has the mirror or the live canvas open right now.
    pub fn watched(&self) -> bool {
        self.server.as_ref().is_some_and(|s| {
            let st = s.shared.lock();
            watching(&st) || st.feed_clients > 0
        })
    }

    /// Called from `raw_input_hook`: add what the browser sent to this frame's input.
    pub fn inject(&self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Some(s) = &self.server else { return };
        let (events, driving) = {
            let mut st = s.shared.lock();
            (std::mem::take(&mut st.events), st.input_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2)))
        };
        let rect = raw.screen_rect.unwrap_or_else(|| ctx.content_rect());
        let place = |x: f32, y: f32| egui::pos2(rect.left() + x * rect.width(), rect.top() + y * rect.height());
        let any = !events.is_empty();
        for e in events {
            let event = match e {
                Remote::Move { x, y } => egui::Event::PointerMoved(place(x, y)),
                Remote::Button { x, y, button, pressed, mods } => {
                    // The press lands where the pointer is: a touch sends no move before it.
                    raw.events.push(egui::Event::PointerMoved(place(x, y)));
                    egui::Event::PointerButton { pos: place(x, y), button, pressed, modifiers: mods }
                }
                Remote::Wheel { dx, dy, unit, mods } => {
                    egui::Event::MouseWheel { unit, delta: egui::vec2(dx, dy), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: mods }
                }
                Remote::Key { key, pressed, repeat, mods } => egui::Event::Key { key, physical_key: None, pressed, repeat, modifiers: mods },
                Remote::Text(t) => egui::Event::Text(t),
                Remote::Paste(t) => egui::Event::Paste(t),
                Remote::Copy => egui::Event::Copy,
                Remote::Cut => egui::Event::Cut,
                Remote::Leave => egui::Event::PointerGone,
                Remote::Mods(m) => egui::Event::ModifiersChanged(m),
                Remote::Blur => egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            };
            raw.events.push(event);
        }
        if any || driving {
            // A window without the keyboard gives its fields no focus, so typing from the
            // browser would go nowhere: while the browser drives, the window counts as focused.
            raw.focused = true;
        }
    }

    /// Called at the end of a frame: remember the pointer shape for the page.
    pub fn note_cursor(&self, ctx: &egui::Context) {
        let Some(s) = &self.server else { return };
        let css = css_cursor(ctx.output(|o| o.cursor_icon));
        s.shared.lock().cursor = css;
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Server {
    fn start(ctx: egui::Context, local_only: bool, port: u16, token: &str) -> Result<Server, String> {
        let ip = if local_only { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
        // The usual port, or any free one when another Plume window (or another program) has it.
        let listener = TcpListener::bind((ip, port)).or_else(|_| TcpListener::bind((ip, 0))).map_err(|e| format!("Couldn't open a port: {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared {
            token: token.to_string(),
            stop: AtomicBool::new(false),
            state: Mutex::new(State {
                feed: None,
                feed_seq: 0,
                feed_sig: None,
                feed_at: Instant::now(),
                feed_dir: None,
                feed_clients: 0,
                edits: Vec::new(),
                acks: Vec::new(),
                choice_acks: Vec::new(),
                desk: None,
                desk_seq: 0,
                desk_sig: None,
                desk_at: Instant::now(),
                notice: (0, String::new()),
                notice_showing: false,
                seq: 0,
                frame: None,
                hash: 0,
                capturing: None,
                events: Vec::new(),
                mods: egui::Modifiers::NONE,
                input_at: None,
                cursor: "default",
                waiters: 0,
                seen: None,
                hot_until: Instant::now(),
            }),
            changed: Condvar::new(),
            ctx,
        });
        let s = shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if s.stopped() {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let s = s.clone();
                std::thread::spawn(move || serve(stream, &s));
            }
        });
        let s = shared.clone();
        std::thread::spawn(move || pace(&s));
        Ok(Server { shared, addr, local_only })
    }

    fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.changed.notify_all();
        // The listener is waiting in `accept`: a connection lets it see the flag and close.
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.addr.port())), Duration::from_millis(300));
    }
}

/// The address other devices on the network reach this computer at. Nothing is sent: a UDP
/// socket is only pointed at an address reserved for documentation, to learn which of this
/// computer's addresses the system would send from.
fn lan_ip() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

/// A new key for the link: 128 bits from the system's random source where it has a file for
/// that, drawn the way the MCP bridge draws its token elsewhere.
pub fn new_token() -> String {
    let mut bytes = [0u8; 16];
    match std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)) {
        Ok(()) => bytes.iter().map(|b| format!("{b:02x}")).collect(),
        Err(_) => crate::mcp::random_hex(2),
    }
}

/// Ask for pictures while a browser is watching, quickly while they change.
fn pace(s: &Arc<Shared>) {
    let mut last = Instant::now() - IDLE_GAP;
    loop {
        let mut st = s.lock();
        if s.stopped() {
            return;
        }
        if !watching(&st) {
            // Nobody is looking: the last picture would be stale by the time somebody does.
            st.frame = None;
            if st.mods != egui::Modifiers::NONE {
                // The browser went away holding a key (a closed tab says nothing): let it go.
                st.mods = egui::Modifiers::NONE;
                st.events.push(Remote::Blur);
                s.ctx.request_repaint();
            }
            let _unused = s.changed.wait_timeout(st, Duration::from_millis(500));
            continue;
        }
        let now = Instant::now();
        let due = last + if now < st.hot_until { HOT_GAP } else { IDLE_GAP };
        if now < due {
            let _unused = s.changed.wait_timeout(st, due - now);
            continue;
        }
        if let Some(t) = st.capturing {
            if t.elapsed() < CAPTURE_LOST {
                let _unused = s.changed.wait_timeout(st, Duration::from_millis(8));
                continue;
            }
        }
        st.capturing = Some(now);
        last = now;
        drop(st);
        let back = s.clone();
        let shot = egui::ScreenshotCallback::new(move |img: Arc<ColorImage>| {
            let h = hash_image(&img);
            let mut st = back.lock();
            st.capturing = None;
            if st.frame.is_none() || h != st.hash {
                st.hash = h;
                st.seq += 1;
                st.frame = Some(img);
                st.hot_until = Instant::now() + HOT_FOR;
            }
            drop(st);
            back.changed.notify_all();
        });
        s.ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Screenshot(shot));
    }
}

/// A quick fingerprint of a picture, to tell whether the window changed (FNV-1a over the pixels).
fn hash_image(img: &ColorImage) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325 ^ ((img.size[0] as u64) << 32 | img.size[1] as u64);
    for p in &img.pixels {
        h = (h ^ u32::from_le_bytes(p.to_array()) as u64).wrapping_mul(0x100000001b3);
    }
    h
}

fn css_cursor(c: egui::CursorIcon) -> &'static str {
    use egui::CursorIcon as C;
    match c {
        C::PointingHand => "pointer",
        C::Text => "text",
        C::Crosshair => "crosshair",
        C::Grab => "grab",
        C::Grabbing => "grabbing",
        C::Move | C::AllScroll => "move",
        C::NotAllowed | C::NoDrop => "not-allowed",
        C::Wait => "wait",
        C::Progress => "progress",
        C::Help => "help",
        C::Copy => "copy",
        C::ZoomIn => "zoom-in",
        C::ZoomOut => "zoom-out",
        C::None => "none",
        C::ResizeHorizontal | C::ResizeColumn => "ew-resize",
        C::ResizeVertical | C::ResizeRow => "ns-resize",
        C::ResizeNeSw => "nesw-resize",
        C::ResizeNwSe => "nwse-resize",
        C::ResizeEast => "e-resize",
        C::ResizeWest => "w-resize",
        C::ResizeNorth => "n-resize",
        C::ResizeSouth => "s-resize",
        C::ResizeNorthEast => "ne-resize",
        C::ResizeNorthWest => "nw-resize",
        C::ResizeSouthEast => "se-resize",
        C::ResizeSouthWest => "sw-resize",
        _ => "default",
    }
}

// ---------------------------------------------------------------------------- HTTP

pub(crate) struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Request {
    /// A query value as it was written in the address (still percent-encoded).
    pub(crate) fn arg(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// Read one request, or None when the connection ended or sent something this server doesn't take.
fn read_request(r: &mut impl BufRead) -> Option<Request> {
    let mut line = String::new();
    let mut seen = 0;
    let mut read_line = |r: &mut dyn BufRead, line: &mut String| -> Option<()> {
        line.clear();
        let n = r.take((MAX_HEADER - seen) as u64 + 1).read_line(line).ok()?;
        seen += n;
        (n > 0 && seen <= MAX_HEADER && line.ends_with('\n')).then_some(())
    };
    read_line(r, &mut line)?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next()?.to_string(), parts.next()?.to_string());
    let (path, q) = target.split_once('?').unwrap_or((&target, ""));
    let query = q.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').unwrap_or((p, ""))).map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let mut length = 0usize;
    loop {
        read_line(r, &mut line)?;
        let h = line.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().ok()?;
            }
        }
    }
    if length > MAX_BODY {
        return None;
    }
    let mut body = vec![0; length];
    r.read_exact(&mut body).ok()?;
    Some(Request { method, path: path.to_string(), query, body })
}

pub(crate) fn respond(w: &mut impl Write, status: &str, kind: &str, extra: &str, body: &[u8]) -> std::io::Result<()> {
    write!(w, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n{extra}\r\n", body.len())?;
    w.write_all(body)?;
    w.flush()
}

/// The same key, compared without stopping at the first wrong character.
fn key_matches(given: Option<&str>, token: &str) -> bool {
    let Some(g) = given else { return false };
    g.len() == token.len() && g.bytes().zip(token.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
}

fn serve(stream: TcpStream, s: &Arc<Shared>) {
    let _ = stream.set_nodelay(true);
    // A browser keeps a connection open between requests; an idle one is dropped after a while.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(90)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(20)));
    let Ok(mut out) = stream.try_clone() else { return };
    let mut input = BufReader::new(stream);
    while !s.stopped() {
        let Some(req) = read_request(&mut input) else { return };
        if handle(&req, &mut out, s).is_err() {
            return;
        }
    }
}

fn handle(req: &Request, out: &mut impl Write, s: &Arc<Shared>) -> std::io::Result<()> {
    if !key_matches(req.arg("k"), &s.token) {
        return respond(out, "403 Forbidden", "text/plain; charset=utf-8", "", b"This link is missing its key. Copy the link again from Plume: Settings, Web.");
    }
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => respond(out, "200 OK", "text/html; charset=utf-8", "Referrer-Policy: no-referrer\r\n", PAGE.as_bytes()),
        ("GET", "/frame") => frame(req, out, s),
        // The browser client and what it asks the desktop app for (see `backend`).
        ("GET", "/app" | "/app/") => crate::backend::page(out),
        ("GET", "/app/plume.js") => crate::backend::script(out),
        ("GET", "/app/plume_bg.wasm") => crate::backend::program(out),
        ("GET", "/feed") => crate::backend::feed(out, s),
        ("POST", "/edit") => crate::backend::edit(req, out, s),
        ("GET", "/font") => crate::backend::font(req, out),
        ("GET", "/uifont") => crate::backend::interface_font(req, out),
        ("GET", "/iconfont") => crate::backend::icon_font(req, out),
        ("GET", "/image") => crate::backend::image(req, out, s),
        ("GET", "/ls") => crate::backend::folder(req, out, s),
        ("POST", "/input") => {
            let list: Vec<Remote> = serde_json::from_slice::<Value>(&req.body).ok().and_then(|v| v.as_array().map(|a| a.iter().filter_map(parse_remote).collect())).unwrap_or_default();
            if !list.is_empty() {
                let mut st = s.lock();
                for e in &list {
                    match e {
                        Remote::Mods(mods) => st.mods = *mods,
                        Remote::Blur => st.mods = egui::Modifiers::NONE,
                        _ => {}
                    }
                }
                st.events.extend(list);
                let now = Instant::now();
                st.input_at = Some(now);
                st.hot_until = now + HOT_FOR;
                drop(st);
                s.changed.notify_all();
                s.ctx.request_repaint();
            }
            respond(out, "204 No Content", "text/plain", "", b"")
        }
        _ => respond(out, "404 Not Found", "text/plain; charset=utf-8", "", b"Not found"),
    }
}

/// Wait for a picture newer than the one the page has (`after`), or, when that one has rested
/// for a moment and the page only has it as a JPEG (`sharp=0`), send it again as a PNG.
fn frame(req: &Request, out: &mut impl Write, s: &Arc<Shared>) -> std::io::Result<()> {
    let after: u64 = req.arg("after").and_then(|a| a.parse().ok()).unwrap_or(0);
    let has_sharp = req.arg("sharp") == Some("1");
    let started = Instant::now();
    let mut st = s.lock();
    st.waiters += 1;
    st.seen = Some(started);
    s.changed.notify_all();
    let picked = loop {
        if s.stopped() {
            break None;
        }
        // A page that has a later number than this window's was looking at an earlier run.
        let newer = st.seq != after;
        if let Some(img) = st.frame.clone().filter(|_| newer) {
            break Some((img, st.seq, false, st.cursor));
        }
        let waited = started.elapsed();
        if !has_sharp && st.seq == after && waited >= SHARP_AFTER {
            if let Some(img) = st.frame.clone() {
                break Some((img, st.seq, true, st.cursor));
            }
        }
        if waited >= POLL_FOR {
            break None;
        }
        let nap = if !has_sharp && waited < SHARP_AFTER { SHARP_AFTER - waited } else { POLL_FOR - waited };
        st = s.changed.wait_timeout(st, nap.max(Duration::from_millis(1))).unwrap_or_else(|e| e.into_inner()).0;
    };
    st.waiters -= 1;
    st.seen = Some(Instant::now());
    drop(st);
    let Some((img, seq, sharp, cursor)) = picked else {
        return respond(out, "204 No Content", "text/plain", "", b"");
    };
    let (kind, bytes) = match if sharp { encode_png(&img) } else { encode_jpeg(&img) } {
        Ok(b) => (if sharp { "image/png" } else { "image/jpeg" }, b),
        Err(e) => return respond(out, "500 Internal Server Error", "text/plain; charset=utf-8", "", e.as_bytes()),
    };
    respond(out, "200 OK", kind, &format!("X-Seq: {seq}\r\nX-Sharp: {}\r\nX-Cursor: {cursor}\r\n", sharp as u8), &bytes)
}

fn encode_jpeg(img: &ColorImage) -> Result<Vec<u8>, String> {
    let mut rgb = Vec::with_capacity(img.pixels.len() * 3);
    for p in &img.pixels {
        rgb.extend_from_slice(&[p.r(), p.g(), p.b()]);
    }
    let mut out = Vec::with_capacity(rgb.len() / 8);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode(&rgb, img.size[0] as u32, img.size[1] as u32, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

fn encode_png(img: &ColorImage) -> Result<Vec<u8>, String> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let mut rgb = Vec::with_capacity(img.pixels.len() * 3);
    for p in &img.pixels {
        rgb.extend_from_slice(&[p.r(), p.g(), p.b()]);
    }
    let mut out = Vec::with_capacity(rgb.len() / 4);
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive)
        .write_image(&rgb, img.size[0] as u32, img.size[1] as u32, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn get(addr: SocketAddr, target: &str) -> (String, Vec<u8>) {
        send(addr, &format!("GET {target} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"))
    }

    fn post(addr: SocketAddr, target: &str, body: &str) -> (String, Vec<u8>) {
        send(addr, &format!("POST {target} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{body}", body.len()))
    }

    /// One request on its own connection: the response's head and body.
    fn send(addr: SocketAddr, request: &str) -> (String, Vec<u8>) {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        c.write_all(request.as_bytes()).unwrap();
        let mut r = BufReader::new(c);
        let (mut head, mut line, mut len) = (String::new(), String::new(), 0usize);
        loop {
            line.clear();
            r.read_line(&mut line).unwrap();
            if line.trim_end().is_empty() {
                break;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap();
            }
            head.push_str(&line);
        }
        let mut body = vec![0; len];
        r.read_exact(&mut body).unwrap();
        (head, body)
    }

    /// A mirror on a free port with a browser counted as watching (as one that had just asked
    /// for a picture), so pictures and held keys are kept.
    fn started() -> Mirror {
        let mut m = Mirror::default();
        m.apply(&egui::Context::default(), true, true, 0, "secret");
        assert!(m.error.is_none(), "{:?}", m.error);
        m.server.as_ref().unwrap().shared.lock().seen = Some(Instant::now());
        m
    }

    fn show(m: &Mirror, color: egui::Color32) {
        let s = &m.server.as_ref().unwrap().shared;
        let mut st = s.lock();
        st.seq += 1;
        st.frame = Some(Arc::new(ColorImage::new([8, 6], vec![color; 48])));
        drop(st);
        s.changed.notify_all();
    }

    #[test]
    fn nothing_is_served_without_the_key() {
        let m = started();
        let addr = m.server.as_ref().unwrap().addr;
        assert!(addr.ip().is_loopback());
        for target in ["/", "/?k=wrong", "/?k=secre", "/frame", "/frame?k=", "/input?k=secret2"] {
            assert!(get(addr, target).0.starts_with("HTTP/1.1 403"), "{target}");
        }
        assert!(post(addr, "/input", "[{\"t\":\"copy\"}]").0.starts_with("HTTP/1.1 403"));
        assert!(m.server.as_ref().unwrap().shared.lock().events.is_empty());
        let (head, body) = get(addr, "/?k=secret");
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(String::from_utf8(body).unwrap().contains("<canvas"));
    }

    #[test]
    fn a_picture_comes_as_a_jpeg_and_again_sharp_once_it_rests() {
        let m = started();
        let addr = m.server.as_ref().unwrap().addr;
        show(&m, egui::Color32::from_rgb(200, 30, 30));
        let (head, body) = get(addr, "/frame?k=secret&after=0&sharp=0");
        assert!(head.contains("image/jpeg") && head.contains("X-Seq: 1") && head.contains("X-Sharp: 0"), "{head}");
        assert_eq!(image::load_from_memory(&body).unwrap().to_rgb8().dimensions(), (8, 6));
        // Nothing newer: after a moment the same picture comes back without loss.
        let (head, body) = get(addr, "/frame?k=secret&after=1&sharp=0");
        assert!(head.contains("image/png") && head.contains("X-Seq: 1") && head.contains("X-Sharp: 1"), "{head}");
        assert_eq!(image::load_from_memory(&body).unwrap().to_rgb8().get_pixel(3, 3).0, [200, 30, 30]);
        // A page that has the sharp one waits for the next picture.
        let waiting = std::thread::spawn(move || get(addr, "/frame?k=secret&after=1&sharp=1"));
        std::thread::sleep(Duration::from_millis(500));
        assert!(m.watched());
        show(&m, egui::Color32::from_rgb(10, 10, 240));
        let (head, _) = waiting.join().unwrap();
        assert!(head.contains("X-Seq: 2") && head.contains("image/jpeg"), "{head}");
    }

    #[test]
    fn input_from_the_page_reaches_the_window() {
        let m = started();
        let addr = m.server.as_ref().unwrap().addr;
        let body = json!([
            {"t": "move", "x": 0.5, "y": 0.25},
            {"t": "down", "x": 0.5, "y": 0.25, "b": 0, "m": 4},
            {"t": "mods", "m": 2},
            {"t": "key", "k": "s", "down": true, "m": 2},
            {"t": "text", "s": "ã"},
            {"t": "wheel", "dx": 0, "dy": 120, "unit": 0, "m": 2},
            {"t": "launch-missiles"},
        ]);
        assert!(post(addr, "/input?k=secret", &body.to_string()).0.starts_with("HTTP/1.1 204"));
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0))), focused: false, ..Default::default() };
        m.inject(&ctx, &mut raw);
        let at = egui::pos2(500.0, 200.0);
        assert_eq!(raw.events[0], egui::Event::PointerMoved(at));
        assert_eq!(raw.events[1], egui::Event::PointerMoved(at));
        assert_eq!(raw.events[2], egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::SHIFT });
        assert!(matches!(raw.events[3], egui::Event::ModifiersChanged(m) if m.ctrl && m.command && !m.shift));
        assert!(matches!(raw.events[4], egui::Event::Key { key: egui::Key::S, pressed: true, modifiers, .. } if modifiers.ctrl && modifiers.command));
        assert_eq!(raw.events[5], egui::Event::Text("ã".into()));
        assert!(matches!(raw.events[6], egui::Event::MouseWheel { delta, modifiers, .. } if delta == egui::vec2(0.0, -120.0) && modifiers.ctrl));
        assert_eq!(raw.events.len(), 7);
        // The window counts as focused while the browser drives it, or its fields take no typing.
        assert!(raw.focused);
        let mut next = egui::RawInput::default();
        m.inject(&ctx, &mut next);
        assert!(next.events.is_empty());
    }

    #[test]
    fn turning_it_off_closes_the_port_and_settings_choose_who_can_reach_it() {
        let mut m = started();
        let addr = m.server.as_ref().unwrap().addr;
        assert_eq!(m.links(), vec![format!("http://127.0.0.1:{}/?k=secret", addr.port())]);
        m.apply(&egui::Context::default(), false, true, 0, "secret");
        assert!(m.server.is_none() && m.links().is_empty());
        std::thread::sleep(Duration::from_millis(200));
        assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err());
        // Open to the network: every address of this computer answers.
        m.apply(&egui::Context::default(), true, false, 0, "secret");
        let s = m.server.as_ref().unwrap();
        assert!(s.addr.ip().is_unspecified() && !s.local_only);
    }

    #[test]
    fn keys_are_long_and_differ() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }
}
