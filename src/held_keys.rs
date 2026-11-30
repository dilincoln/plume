//! Which modifier keys (Ctrl, Shift, Alt) are held right now, for wheel events that reach Plume
//! while another window has the keyboard.
//!
//! The problem: a window system only tells the window with keyboard focus about key presses. The
//! wheel still reaches the window under the pointer, so plain scrolling works everywhere, but
//! Ctrl+wheel (zoom) and Shift+wheel (sideways) arrive looking like plain wheel turns. On Wayland
//! there is no way to ask the compositor, so on Linux Plume asks the keyboards themselves: the
//! kernel's EVIOCGKEY query returns which keys are down at this moment. It needs read access to
//! /dev/input (the `input` group most desktops give their users); without it, nothing changes.
//!
//! Only that one query is made, and only the three modifier pairs are looked at: no key events
//! are read or kept, so typing is never seen.

use eframe::egui::Modifiers;

/// The modifier keys held at this moment, or None when the keyboards can't be asked.
pub fn held() -> Option<Modifiers> {
    imp::held()
}

#[cfg(target_os = "linux")]
mod imp {
    use eframe::egui::Modifiers;
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    const KEY_LEFTCTRL: usize = 29;
    const KEY_LEFTSHIFT: usize = 42;
    const KEY_LEFTALT: usize = 56;
    const KEY_RIGHTSHIFT: usize = 54;
    const KEY_RIGHTCTRL: usize = 97;
    const KEY_RIGHTALT: usize = 100;
    /// KEY_MAX (0x2ff) + 1 bits.
    const KEY_BYTES: usize = 96;
    /// Keyboards plugged in later are found at the next query after this long.
    const RESCAN: Duration = Duration::from_secs(10);

    struct Keyboards {
        files: Vec<File>,
        scanned: Option<Instant>,
    }

    static KEYBOARDS: Mutex<Keyboards> = Mutex::new(Keyboards { files: Vec::new(), scanned: None });

    /// Whether an input device has Ctrl and Shift keys, from the key bitmap the kernel publishes
    /// in sysfs (hex words, most significant first, one `long` each).
    fn is_keyboard(event: &str) -> bool {
        let Ok(caps) = std::fs::read_to_string(format!("/sys/class/input/{event}/device/capabilities/key")) else { return false };
        let words: Vec<u64> = caps.split_whitespace().rev().filter_map(|w| u64::from_str_radix(w, 16).ok()).collect();
        let bits = usize::BITS as usize;
        let has = |k: usize| words.get(k / bits).is_some_and(|w| w >> (k % bits) & 1 == 1);
        has(KEY_LEFTCTRL) && has(KEY_LEFTSHIFT)
    }

    fn scan() -> Vec<File> {
        let Ok(dir) = std::fs::read_dir("/dev/input") else { return vec![] };
        dir.flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("event") && is_keyboard(&e.file_name().to_string_lossy()))
            .filter_map(|e| File::open(e.path()).ok())
            .collect()
    }

    /// EVIOCGKEY(len): _IOC(_IOC_READ, 'E', 0x18, len).
    const fn eviocgkey(len: usize) -> u64 {
        (2u64 << 30) | ((len as u64) << 16) | ((b'E' as u64) << 8) | 0x18
    }

    pub fn held() -> Option<Modifiers> {
        let mut kb = KEYBOARDS.lock().ok()?;
        if kb.scanned.is_none_or(|t| t.elapsed() >= RESCAN) {
            kb.files = scan();
            kb.scanned = Some(Instant::now());
        }
        let mut down = [0u8; KEY_BYTES];
        let mut asked = false;
        for f in &kb.files {
            let mut bits = [0u8; KEY_BYTES];
            // SAFETY: EVIOCGKEY writes at most KEY_BYTES bytes into `bits`, which has that size.
            let r = unsafe { libc::ioctl(f.as_raw_fd(), eviocgkey(KEY_BYTES) as _, bits.as_mut_ptr()) };
            if r >= 0 {
                asked = true;
                for (d, b) in down.iter_mut().zip(bits) {
                    *d |= b;
                }
            }
        }
        if !asked {
            return None;
        }
        let on = |k: usize| down[k / 8] >> (k % 8) & 1 == 1;
        let ctrl = on(KEY_LEFTCTRL) || on(KEY_RIGHTCTRL);
        Some(Modifiers { alt: on(KEY_LEFTALT) || on(KEY_RIGHTALT), ctrl, shift: on(KEY_LEFTSHIFT) || on(KEY_RIGHTSHIFT), mac_cmd: false, command: ctrl })
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn request_number_matches_the_kernel_header() {
            // EVIOCGKEY(96) as the C macro gives it.
            assert_eq!(super::eviocgkey(96), 0x8060_4518);
        }

        /// Run by hand: prints what the keyboards report (hold Ctrl or Shift while it runs).
        #[test]
        #[ignore]
        fn ask_the_keyboards() {
            println!("keyboards: {}", super::scan().len());
            println!("held: {:?}", super::held());
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use eframe::egui::Modifiers;

    /// Other systems tell an unfocused window about modifiers with the wheel event itself.
    pub fn held() -> Option<Modifiers> {
        None
    }
}
