//! What the console needs from this computer: the state of its lock keys,
//! the clipboard and the keyboard layout. Everything has a stand-in on other
//! systems, where only the simulated guest exists.

use super::keys::{self, Key, Locks, Stroke};

/// Which keyboard layout the guest is assumed to use when typing text for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// The layout this computer types with: right whenever the guest uses
    /// the same one, which is the usual case.
    Host,
    Us,
}

/// Key transitions that type `text`, and how many characters have no key
/// in the layout and were left out.
pub fn text_to_keys(text: &str, layout: Layout) -> (Vec<(Key, bool)>, usize) {
    let mut strokes = Vec::new();
    let mut skipped = 0;
    for ch in keys::normalize_text(text).chars() {
        let stroke = match layout {
            Layout::Host => host_stroke(ch),
            Layout::Us => keys::us_stroke(ch),
        };
        match stroke {
            Some(stroke) => strokes.push(stroke),
            None => skipped += 1,
        }
    }
    (keys::strokes_to_keys(&strokes), skipped)
}

#[cfg(not(windows))]
fn host_stroke(ch: char) -> Option<Stroke> {
    keys::us_stroke(ch)
}

/// The lock keys of this computer's keyboard.
#[cfg(not(windows))]
pub fn host_locks() -> Locks {
    // There is no real keyboard to ask here; pretend the keypad is on, which
    // is what the simulated guest is then brought in line with.
    Locks { num: true, caps: false, scroll: false }
}

#[cfg(not(windows))]
pub fn clipboard_text() -> Option<String> {
    None
}

/// The keyboard layout's identifier out of its name as Windows gives it:
/// eight hexadecimal digits, such as `0000040C`.
pub fn layout_from_name(name: &str) -> u32 {
    let name = name.trim_end_matches('\0').trim();
    if name.len() == 8 { u32::from_str_radix(name, 16).unwrap_or(0) } else { 0 }
}

#[cfg(windows)]
pub use windows::{clipboard_text, host_locks, keyboard_layout};
#[cfg(windows)]
use windows::host_stroke;

#[cfg(windows)]
mod windows {
    use super::{Key, Locks, Stroke};
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, GetKeyboardLayout, GetKeyboardLayoutNameW, MAPVK_VK_TO_VSC_EX, MapVirtualKeyExW, VK_CAPITAL, VK_NUMLOCK, VK_SCROLL, VkKeyScanExW,
    };

    const CF_UNICODETEXT: u32 = 13;
    /// More than anybody wants to watch being typed.
    const MAX_CLIPBOARD_CHARS: usize = 64 * 1024;

    pub fn host_locks() -> Locks {
        // SAFETY: GetKeyState only reads the calling thread's keyboard state.
        let on = |key: u16| unsafe { GetKeyState(i32::from(key)) } & 1 != 0;
        Locks {
            num: on(VK_NUMLOCK),
            caps: on(VK_CAPITAL),
            scroll: on(VK_SCROLL),
        }
    }

    pub(super) fn host_stroke(ch: char) -> Option<Stroke> {
        let plain = |key| Stroke { key, shift: false, alt_gr: false };
        match ch {
            '\n' => return Some(plain(Key::ENTER)),
            '\t' => return Some(plain(Key::TAB)),
            _ => {}
        }
        let mut units = [0u16; 2];
        let [unit] = ch.encode_utf16(&mut units) else { return None };
        // SAFETY: plain calls without pointers; the layout handle comes from
        // the system and is only passed back to it.
        let (combination, scan) = unsafe {
            let layout = GetKeyboardLayout(0);
            let combination = VkKeyScanExW(*unit, layout);
            if combination == -1 {
                return None;
            }
            let virtual_key = (combination as u16) & 0xFF;
            (combination as u16, MapVirtualKeyExW(u32::from(virtual_key), MAPVK_VK_TO_VSC_EX, layout))
        };
        let code = (scan & 0xFF) as u8;
        if code == 0 {
            return None;
        }
        let extended = scan & 0xFF00 == 0xE000;
        let modifiers = combination >> 8;
        // 1 = Shift, 2 = Ctrl, 4 = Alt; Ctrl+Alt together is AltGr. Anything
        // else (Ctrl alone, the Japanese layout keys) is not plain typing.
        let (shift, ctrl, alt) = (modifiers & 1 != 0, modifiers & 2 != 0, modifiers & 4 != 0);
        if modifiers & !7 != 0 || ctrl != alt {
            return None;
        }
        Some(Stroke { key: Key { code, extended }, shift, alt_gr: ctrl && alt })
    }

    /// The identifier of the keyboard layout the calling thread types with,
    /// or 0 when Windows does not tell: what a guest is asked to use for
    /// its own session.
    pub fn keyboard_layout() -> u32 {
        // KL_NAMELENGTH characters, the terminator included.
        let mut name = [0u16; 9];
        // SAFETY: the buffer has the length the function requires.
        if unsafe { GetKeyboardLayoutNameW(name.as_mut_ptr()) } == 0 {
            return 0;
        }
        super::layout_from_name(&String::from_utf16_lossy(&name))
    }

    pub fn clipboard_text() -> Option<String> {
        // SAFETY: the clipboard is opened and closed on this thread; the
        // memory block is only read while locked and within its size.
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let mut text = None;
            let handle = GetClipboardData(CF_UNICODETEXT);
            if !handle.is_null() {
                let data = GlobalLock(handle).cast::<u16>();
                if !data.is_null() {
                    let capacity = (GlobalSize(handle) / 2).min(MAX_CLIPBOARD_CHARS);
                    let units = std::slice::from_raw_parts(data, capacity);
                    let length = units.iter().position(|unit| *unit == 0).unwrap_or(capacity);
                    text = Some(String::from_utf16_lossy(&units[..length]));
                    GlobalUnlock(handle);
                }
            }
            CloseClipboard();
            text.filter(|text| !text.is_empty())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_becomes_key_transitions() {
        let (typed, skipped) = text_to_keys("aB\r\n", Layout::Us);
        assert_eq!(skipped, 0);
        assert_eq!(
            typed,
            vec![
                (Key::new(0x1E), true),
                (Key::new(0x1E), false),
                (Key::LEFT_SHIFT, true),
                (Key::new(0x30), true),
                (Key::new(0x30), false),
                (Key::LEFT_SHIFT, false),
                (Key::ENTER, true),
                (Key::ENTER, false),
            ]
        );
        let (typed, skipped) = text_to_keys("é☃", Layout::Us);
        assert!(typed.is_empty());
        assert_eq!(skipped, 2);
    }

    #[test]
    fn layout_names_become_identifiers() {
        assert_eq!(layout_from_name("00000409"), 0x409);
        assert_eq!(layout_from_name("0000040C\0"), 0x40C);
        assert_eq!(layout_from_name("00010409"), 0x0001_0409);
        assert_eq!(layout_from_name(""), 0);
        assert_eq!(layout_from_name("zzzzzzzz"), 0);
        assert_eq!(layout_from_name("409"), 0);
    }
}
