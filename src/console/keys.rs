//! Keyboard logic of the console that does not depend on the platform:
//! scancodes, lock keys, deciding whether a key press belongs to the guest or
//! to this computer, and turning text into keystrokes.

use std::collections::HashMap;

/// A key of the guest's keyboard, identified by its set 1 scancode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub code: u8,
    /// Scancode sent with the `E0` prefix (arrows, right Ctrl, keypad Enter…).
    pub extended: bool,
}

impl Key {
    pub const fn new(code: u8) -> Self {
        Self { code, extended: false }
    }

    pub const fn ext(code: u8) -> Self {
        Self { code, extended: true }
    }

    pub const ESC: Key = Key::new(0x01);
    pub const BACKSPACE: Key = Key::new(0x0E);
    pub const TAB: Key = Key::new(0x0F);
    pub const ENTER: Key = Key::new(0x1C);
    pub const LEFT_CTRL: Key = Key::new(0x1D);
    pub const RIGHT_CTRL: Key = Key::ext(0x1D);
    pub const LEFT_SHIFT: Key = Key::new(0x2A);
    pub const RIGHT_SHIFT: Key = Key::new(0x36);
    pub const LEFT_ALT: Key = Key::new(0x38);
    pub const RIGHT_ALT: Key = Key::ext(0x38);
    pub const CAPS_LOCK: Key = Key::new(0x3A);
    pub const NUM_LOCK: Key = Key::new(0x45);
    pub const SCROLL_LOCK: Key = Key::new(0x46);
    pub const DELETE: Key = Key::ext(0x53);
    pub const F4: Key = Key::new(0x3E);
    pub const LEFT_WIN: Key = Key::ext(0x5B);
    /// Print Screen, as keyboards send it without the made-up Shift.
    pub const PRINT_SCREEN: Key = Key::ext(0x37);

    pub fn is_ctrl(self) -> bool {
        self.code == 0x1D
    }

    pub fn is_alt(self) -> bool {
        self.code == 0x38
    }

    pub fn is_shift(self) -> bool {
        !self.extended && (self.code == 0x2A || self.code == 0x36)
    }
}

/// State of the keyboard's lock keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Locks {
    pub num: bool,
    pub caps: bool,
    pub scroll: bool,
}

/// The key taps that bring the guest's lock keys in line with this
/// computer's.
pub fn lock_fix(host: Locks, guest: Locks) -> Vec<Key> {
    let mut taps = Vec::new();
    if host.num != guest.num {
        taps.push(Key::NUM_LOCK);
    }
    if host.caps != guest.caps {
        taps.push(Key::CAPS_LOCK);
    }
    if host.scroll != guest.scroll {
        taps.push(Key::SCROLL_LOCK);
    }
    taps
}

/// What one side of the keypad produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keypad {
    Char(char),
    Navigation(&'static str),
}

/// What a keypad key means for the given NumLock state, or `None` when the
/// key is not on the keypad.
pub fn keypad(key: Key, num_lock: bool) -> Option<Keypad> {
    use Keypad::{Char, Navigation};
    if key.extended {
        return match key.code {
            0x35 => Some(Char('/')),
            0x1C => Some(Char('\n')),
            _ => None,
        };
    }
    let (digit, navigation) = match key.code {
        0x37 => return Some(Char('*')),
        0x4A => return Some(Char('-')),
        0x4E => return Some(Char('+')),
        0x47 => ('7', "Home"),
        0x48 => ('8', "Up"),
        0x49 => ('9', "Page Up"),
        0x4B => ('4', "Left"),
        0x4C => ('5', "Centre"),
        0x4D => ('6', "Right"),
        0x4F => ('1', "End"),
        0x50 => ('2', "Down"),
        0x51 => ('3', "Page Down"),
        0x52 => ('0', "Insert"),
        0x53 => ('.', "Delete"),
        _ => return None,
    };
    Some(if num_lock { Char(digit) } else { Navigation(navigation) })
}

// -- text ----------------------------------------------------------------------

/// One character as a key press with its modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub key: Key,
    pub shift: bool,
    pub alt_gr: bool,
}

/// (scancode, plain, shifted) for the US layout.
const US_LAYOUT: &[(u8, char, char)] = &[
    (0x02, '1', '!'),
    (0x03, '2', '@'),
    (0x04, '3', '#'),
    (0x05, '4', '$'),
    (0x06, '5', '%'),
    (0x07, '6', '^'),
    (0x08, '7', '&'),
    (0x09, '8', '*'),
    (0x0A, '9', '('),
    (0x0B, '0', ')'),
    (0x0C, '-', '_'),
    (0x0D, '=', '+'),
    (0x10, 'q', 'Q'),
    (0x11, 'w', 'W'),
    (0x12, 'e', 'E'),
    (0x13, 'r', 'R'),
    (0x14, 't', 'T'),
    (0x15, 'y', 'Y'),
    (0x16, 'u', 'U'),
    (0x17, 'i', 'I'),
    (0x18, 'o', 'O'),
    (0x19, 'p', 'P'),
    (0x1A, '[', '{'),
    (0x1B, ']', '}'),
    (0x1E, 'a', 'A'),
    (0x1F, 's', 'S'),
    (0x20, 'd', 'D'),
    (0x21, 'f', 'F'),
    (0x22, 'g', 'G'),
    (0x23, 'h', 'H'),
    (0x24, 'j', 'J'),
    (0x25, 'k', 'K'),
    (0x26, 'l', 'L'),
    (0x27, ';', ':'),
    (0x28, '\'', '"'),
    (0x29, '`', '~'),
    (0x2B, '\\', '|'),
    (0x2C, 'z', 'Z'),
    (0x2D, 'x', 'X'),
    (0x2E, 'c', 'C'),
    (0x2F, 'v', 'V'),
    (0x30, 'b', 'B'),
    (0x31, 'n', 'N'),
    (0x32, 'm', 'M'),
    (0x33, ',', '<'),
    (0x34, '.', '>'),
    (0x35, '/', '?'),
    (0x39, ' ', ' '),
];

/// The key press that types `ch` on a US keyboard.
pub fn us_stroke(ch: char) -> Option<Stroke> {
    let plain = |key| Stroke { key, shift: false, alt_gr: false };
    match ch {
        '\n' => return Some(plain(Key::ENTER)),
        '\t' => return Some(plain(Key::TAB)),
        _ => {}
    }
    US_LAYOUT.iter().find_map(|&(code, normal, shifted)| {
        if ch == normal {
            Some(plain(Key::new(code)))
        } else if ch == shifted {
            Some(Stroke { key: Key::new(code), shift: true, alt_gr: false })
        } else {
            None
        }
    })
}

/// The character a key of the main block types on a US keyboard.
pub fn us_char(key: Key, shift: bool, caps_lock: bool) -> Option<char> {
    if key.extended {
        return None;
    }
    let &(_, normal, shifted) = US_LAYOUT.iter().find(|(code, ..)| *code == key.code)?;
    let upper = if normal.is_ascii_alphabetic() { shift != caps_lock } else { shift };
    Some(if upper { shifted } else { normal })
}

/// Key transitions that type the given strokes one after another.
pub fn strokes_to_keys(strokes: &[Stroke]) -> Vec<(Key, bool)> {
    let mut keys = Vec::with_capacity(strokes.len() * 4);
    for stroke in strokes {
        if stroke.shift {
            keys.push((Key::LEFT_SHIFT, true));
        }
        if stroke.alt_gr {
            keys.push((Key::RIGHT_ALT, true));
        }
        keys.push((stroke.key, true));
        keys.push((stroke.key, false));
        if stroke.alt_gr {
            keys.push((Key::RIGHT_ALT, false));
        }
        if stroke.shift {
            keys.push((Key::LEFT_SHIFT, false));
        }
    }
    keys
}

/// Line endings as the Enter key expects them.
pub fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

// -- who gets a key ------------------------------------------------------------

/// Windows virtual key codes the translator cares about.
pub mod vk {
    pub const CANCEL: u16 = 0x03;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0D;
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    pub const MENU: u16 = 0x12;
    pub const PAUSE: u16 = 0x13;
    pub const CAPITAL: u16 = 0x14;
    pub const ESCAPE: u16 = 0x1B;
    pub const END: u16 = 0x23;
    pub const LEFT: u16 = 0x25;
    pub const SNAPSHOT: u16 = 0x2C;
    pub const LWIN: u16 = 0x5B;
    pub const RWIN: u16 = 0x5C;
    pub const NUMLOCK: u16 = 0x90;
    pub const SCROLL: u16 = 0x91;
    pub const LSHIFT: u16 = 0xA0;
    pub const RSHIFT: u16 = 0xA1;
    pub const LCONTROL: u16 = 0xA2;
    pub const RCONTROL: u16 = 0xA3;
    pub const LMENU: u16 = 0xA4;
    pub const RMENU: u16 = 0xA5;
    /// Browser, volume, media and application launch keys.
    pub const MEDIA_FIRST: u16 = 0xA6;
    pub const MEDIA_LAST: u16 = 0xB7;
}

fn is_lock(code: u16) -> bool {
    matches!(code, vk::CAPITAL | vk::NUMLOCK | vk::SCROLL)
}

/// The presses and releases of a shortcut: every key down in order, then
/// up in reverse.
pub fn chord(keys: &[Key]) -> Vec<(Key, bool)> {
    let mut typed: Vec<(Key, bool)> = keys.iter().map(|key| (*key, true)).collect();
    typed.extend(keys.iter().rev().map(|key| (*key, false)));
    typed
}

/// A key event as the operating system reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawKey {
    pub vk: u16,
    /// Scancode; values above `0xFF` mark key presses Windows makes up.
    pub scan: u16,
    pub extended: bool,
    pub down: bool,
}

/// Something to send to the guest's keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestKey {
    Key { key: Key, down: bool },
    /// The Pause key, which has no simple scancode.
    Pause,
}

/// A shortcut meant for the console itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Give the keyboard back to this computer.
    Release,
    ToggleFullWindow,
}

/// What to do with one key event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Let this computer process the key as well.
    pub pass: bool,
    pub guest: Vec<GuestKey>,
    pub command: Option<Command>,
}

impl Outcome {
    fn pass() -> Self {
        Self { pass: true, ..Self::default() }
    }

    fn swallow() -> Self {
        Self::default()
    }
}

type Physical = (u16, bool);

#[derive(Clone, Copy)]
struct Held {
    /// What the guest received for this key, if anything.
    sent: Option<Key>,
    vk: u16,
}

/// Decides, key by key, whether a key press goes to the guest or stays on
/// this computer, while the console has the keyboard.
///
/// Keys sent to the guest are hidden from this computer, so that typing in
/// the guest never triggers anything here. Lock keys go to both, which keeps
/// their state in step. Unless `grab` is set, the Windows key, Print Screen,
/// Alt+Tab, Alt+Esc and Ctrl+Esc stay with this computer.
#[derive(Default)]
pub struct Translator {
    guest: HashMap<Physical, Held>,
    /// Windows keys held down for this computer: until they are released,
    /// every other key is part of its shortcut (Win+E, Win+Shift+S…).
    host_keys: Vec<Physical>,
}

impl Translator {
    /// Forgets every key. Returns whether the guest was holding any, in
    /// which case the caller has to release them there.
    pub fn clear(&mut self) -> bool {
        let held = self.guest.values().any(|held| held.sent.is_some());
        self.guest.clear();
        self.host_keys.clear();
        held
    }

    fn guest_holds(&self, test: impl Fn(Key) -> bool) -> bool {
        self.guest.values().any(|held| held.sent.is_some_and(&test))
    }

    /// Whether the guest holds the key with this scancode.
    pub fn holds(&self, scan: u16, extended: bool) -> bool {
        self.guest.get(&(scan, extended)).is_some_and(|held| held.sent.is_some())
    }

    /// Releases everything in the guest while remembering which physical
    /// keys are down, so that their release stays hidden from this computer.
    fn release_guest(&mut self, out: &mut Outcome) {
        for held in self.guest.values_mut() {
            if let Some(key) = held.sent.take() {
                out.guest.push(GuestKey::Key { key, down: false });
            }
        }
    }

    /// Whether the translator has seen the press of this key, sent to the
    /// guest or not, and still waits for its release.
    pub fn knows(&self, scan: u16, extended: bool) -> bool {
        self.guest.contains_key(&(scan, extended))
    }

    /// Whether pressing this key now makes a shortcut that Windows keeps for
    /// itself and never shows to a window: the Windows key, Print Screen,
    /// Alt+Tab, Alt+Esc and Ctrl+Esc.
    pub fn is_host_chord(&self, raw: RawKey) -> bool {
        let alt = self.guest_holds(Key::is_alt);
        let ctrl = self.guest_holds(Key::is_ctrl);
        match raw.vk {
            vk::LWIN | vk::RWIN | vk::SNAPSHOT => true,
            vk::TAB => alt,
            vk::ESCAPE => alt || ctrl,
            _ => false,
        }
    }

    pub fn feed(&mut self, raw: RawKey, grab: bool) -> Outcome {
        let id: Physical = (raw.scan, raw.extended);

        if !raw.down {
            if let Some(index) = self.host_keys.iter().position(|held| *held == id) {
                self.host_keys.swap_remove(index);
                return Outcome::pass();
            }
            return match self.guest.remove(&id) {
                Some(held) => {
                    let mut out = Outcome { pass: is_lock(held.vk), ..Outcome::default() };
                    if let Some(key) = held.sent {
                        out.guest.push(GuestKey::Key { key, down: false });
                    }
                    out
                }
                // Pressed before the console had the keyboard, or left to
                // this computer.
                None => Outcome::pass(),
            };
        }

        // Keys without a scancode cannot be typed in the guest, and volume or
        // media keys control this computer.
        if raw.scan == 0 || (vk::MEDIA_FIRST..=vk::MEDIA_LAST).contains(&raw.vk) {
            return Outcome::pass();
        }
        let repeat = self.guest.contains_key(&id);
        let silent = Held { sent: None, vk: raw.vk };

        // Presses Windows makes up: the Ctrl in front of AltGr and the Shift
        // around some keypad keys. The guest works them out by itself.
        if raw.scan > 0xFF {
            self.guest.insert(id, silent);
            return Outcome::swallow();
        }

        // While this computer holds a Windows key, the shortcut is its own.
        if !self.host_keys.is_empty() && !repeat {
            if matches!(raw.vk, vk::LWIN | vk::RWIN) && !self.host_keys.contains(&id) {
                self.host_keys.push(id);
            }
            return Outcome::pass();
        }

        if self.guest_holds(Key::is_ctrl) && self.guest_holds(Key::is_alt) {
            let mut out = Outcome::swallow();
            match raw.vk {
                vk::LEFT => {
                    out.command = Some(Command::Release);
                    self.release_guest(&mut out);
                    self.guest.insert(id, silent);
                    return out;
                }
                vk::RETURN | vk::CANCEL | vk::PAUSE => {
                    if !repeat {
                        out.command = Some(Command::ToggleFullWindow);
                    }
                    self.guest.insert(id, silent);
                    return out;
                }
                // Ctrl+Alt+Del itself always goes to this computer.
                vk::END => {
                    self.guest.insert(id, Held { sent: Some(Key::DELETE), vk: raw.vk });
                    out.guest.push(GuestKey::Key { key: Key::DELETE, down: true });
                    return out;
                }
                _ => {}
            }
        }

        if is_lock(raw.vk) {
            let key = guest_key(raw);
            let mut out = Outcome::pass();
            if !repeat {
                out.guest.push(GuestKey::Key { key, down: true });
            }
            self.guest.insert(id, Held { sent: Some(key), vk: raw.vk });
            return out;
        }

        // Shortcuts of this computer. Its own view of the keyboard already
        // has the modifiers that go with them, so nothing needs handing
        // over; what the guest still holds is released when the shortcut
        // takes the window's focus away, or with the keys themselves.
        if !grab && !repeat && self.is_host_chord(raw) {
            if matches!(raw.vk, vk::LWIN | vk::RWIN) {
                self.host_keys.push(id);
            }
            return Outcome::pass();
        }

        if raw.vk == vk::PAUSE {
            let mut out = Outcome::swallow();
            if !repeat {
                out.guest.push(GuestKey::Pause);
            }
            self.guest.insert(id, silent);
            return out;
        }

        let key = guest_key(raw);
        self.guest.insert(id, Held { sent: Some(key), vk: raw.vk });
        Outcome { guest: vec![GuestKey::Key { key, down: true }], ..Outcome::swallow() }
    }
}

/// The guest scancode of a key. Windows reports NumLock and the right Shift
/// as extended keys, which they are not on the wire.
fn guest_key(raw: RawKey) -> Key {
    match raw.vk {
        vk::NUMLOCK => Key::NUM_LOCK,
        vk::RSHIFT => Key::RIGHT_SHIFT,
        _ => Key { code: raw.scan as u8, extended: raw.extended },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(vk: u16, scan: u16, extended: bool, down: bool) -> RawKey {
        RawKey { vk, scan, extended, down }
    }

    fn down(key: Key) -> GuestKey {
        GuestKey::Key { key, down: true }
    }

    fn up(key: Key) -> GuestKey {
        GuestKey::Key { key, down: false }
    }

    const A: (u16, u16) = (0x41, 0x1E);

    #[test]
    fn ordinary_keys_go_to_the_guest_only() {
        let mut t = Translator::default();
        let out = t.feed(raw(A.0, A.1, false, true), false);
        assert!(!out.pass);
        assert_eq!(out.guest, vec![down(Key::new(0x1E))]);
        // Auto-repeat is forwarded: the guest does not repeat keys itself.
        let out = t.feed(raw(A.0, A.1, false, true), false);
        assert_eq!(out.guest, vec![down(Key::new(0x1E))]);
        let out = t.feed(raw(A.0, A.1, false, false), false);
        assert!(!out.pass);
        assert_eq!(out.guest, vec![up(Key::new(0x1E))]);
    }

    #[test]
    fn a_release_without_its_press_stays_on_this_computer() {
        // Alt+Tab into the window: Alt was pressed before the console had the
        // keyboard, so its release must not vanish.
        let mut t = Translator::default();
        let out = t.feed(raw(vk::LMENU, 0x38, false, false), false);
        assert!(out.pass && out.guest.is_empty());
    }

    #[test]
    fn keypad_keys_keep_their_own_scancodes() {
        let mut t = Translator::default();
        // Keypad 7 (NumLock on) and Home share a scancode; only the flag differs.
        let out = t.feed(raw(0x67, 0x47, false, true), false);
        assert_eq!(out.guest, vec![down(Key::new(0x47))]);
        let out = t.feed(raw(0x24, 0x47, true, true), false);
        assert_eq!(out.guest, vec![down(Key::ext(0x47))]);
        // Keypad Enter is the extended Enter.
        let out = t.feed(raw(vk::RETURN, 0x1C, true, true), false);
        assert_eq!(out.guest, vec![down(Key::ext(0x1C))]);
    }

    #[test]
    fn lock_keys_reach_both_sides_once() {
        let mut t = Translator::default();
        // Windows reports NumLock as an extended key.
        let out = t.feed(raw(vk::NUMLOCK, 0x45, true, true), false);
        assert!(out.pass);
        assert_eq!(out.guest, vec![down(Key::NUM_LOCK)]);
        let repeat = t.feed(raw(vk::NUMLOCK, 0x45, true, true), false);
        assert!(repeat.pass && repeat.guest.is_empty());
        let out = t.feed(raw(vk::NUMLOCK, 0x45, true, false), false);
        assert!(out.pass);
        assert_eq!(out.guest, vec![up(Key::NUM_LOCK)]);

        let out = t.feed(raw(vk::CAPITAL, 0x3A, false, true), true);
        assert!(out.pass);
        assert_eq!(out.guest, vec![down(Key::CAPS_LOCK)]);
    }

    #[test]
    fn right_shift_is_not_extended_for_the_guest() {
        let mut t = Translator::default();
        let out = t.feed(raw(vk::RSHIFT, 0x36, true, true), false);
        assert_eq!(out.guest, vec![down(Key::RIGHT_SHIFT)]);
        let out = t.feed(raw(vk::RSHIFT, 0x36, true, false), false);
        assert_eq!(out.guest, vec![up(Key::RIGHT_SHIFT)]);
    }

    #[test]
    fn alt_gr_reaches_the_guest_without_the_made_up_ctrl() {
        let mut t = Translator::default();
        let fake = t.feed(raw(vk::LCONTROL, 0x21D, false, true), false);
        assert!(!fake.pass && fake.guest.is_empty());
        let alt = t.feed(raw(vk::RMENU, 0x38, true, true), false);
        assert_eq!(alt.guest, vec![down(Key::RIGHT_ALT)]);
        // AltGr+E must not look like Ctrl+Alt+E to the guest…
        let e = t.feed(raw(0x45, 0x12, false, true), false);
        assert_eq!(e.guest, vec![down(Key::new(0x12))]);
        // …and AltGr+Left is not the release shortcut.
        let left = t.feed(raw(vk::LEFT, 0x4B, true, true), false);
        assert_eq!(left.command, None);
        let fake_up = t.feed(raw(vk::LCONTROL, 0x21D, false, false), false);
        assert!(!fake_up.pass && fake_up.guest.is_empty());
    }

    #[test]
    fn alt_tab_stays_on_this_computer() {
        let mut t = Translator::default();
        let alt = t.feed(raw(vk::LMENU, 0x38, false, true), false);
        assert_eq!(alt.guest, vec![down(Key::LEFT_ALT)]);
        // Should the Tab arrive at all, it is this computer's and the guest
        // hears nothing of it.
        assert_eq!(t.feed(raw(vk::TAB, 0x0F, false, true), false), Outcome::pass());
        assert_eq!(t.feed(raw(vk::TAB, 0x0F, false, false), false), Outcome::pass());
        // The guest lets go of Alt with the key, or when the window loses
        // the keyboard.
        let alt = t.feed(raw(vk::LMENU, 0x38, false, false), false);
        assert!(!alt.pass);
        assert_eq!(alt.guest, vec![up(Key::LEFT_ALT)]);
        let a = t.feed(raw(A.0, A.1, false, true), false);
        assert_eq!(a.guest, vec![down(Key::new(0x1E))]);
    }

    /// With the system-wide hook, a key that also goes on to this computer
    /// (a lock key) is seen twice: by the hook, then at the window.
    #[test]
    fn a_key_seen_twice_reaches_the_guest_once() {
        let mut t = Translator::default();
        let first = t.feed(raw(vk::CAPITAL, 0x3A, false, true), true);
        assert!(first.pass);
        assert_eq!(first.guest, vec![down(Key::CAPS_LOCK)]);
        let again = t.feed(raw(vk::CAPITAL, 0x3A, false, true), false);
        assert!(again.pass);
        assert!(again.guest.is_empty());
        // The release is the window's alone; a second one changes nothing.
        let release = t.feed(raw(vk::CAPITAL, 0x3A, false, false), false);
        assert_eq!(release.guest, vec![up(Key::CAPS_LOCK)]);
        assert_eq!(t.feed(raw(vk::CAPITAL, 0x3A, false, false), false), Outcome::pass());
        // Media keys are nobody's, however often they are seen.
        assert_eq!(t.feed(raw(vk::MEDIA_FIRST, 0x6A, true, true), true), Outcome::pass());
        assert_eq!(t.feed(raw(vk::MEDIA_FIRST, 0x6A, true, true), false), Outcome::pass());
    }

    #[test]
    fn a_shortcut_is_pressed_in_order_and_released_in_reverse() {
        assert_eq!(
            chord(&[Key::LEFT_CTRL, Key::LEFT_ALT, Key::DELETE]),
            vec![
                (Key::LEFT_CTRL, true),
                (Key::LEFT_ALT, true),
                (Key::DELETE, true),
                (Key::DELETE, false),
                (Key::LEFT_ALT, false),
                (Key::LEFT_CTRL, false),
            ]
        );
        assert_eq!(chord(&[Key::LEFT_WIN]), vec![(Key::LEFT_WIN, true), (Key::LEFT_WIN, false)]);
    }

    #[test]
    fn grabbing_sends_system_shortcuts_to_the_guest() {
        let mut t = Translator::default();
        t.feed(raw(vk::LMENU, 0x38, false, true), true);
        let tab = t.feed(raw(vk::TAB, 0x0F, false, true), true);
        assert!(!tab.pass);
        assert_eq!(tab.guest, vec![down(Key::TAB)]);
        let win = t.feed(raw(vk::LWIN, 0x5B, true, true), true);
        assert_eq!(win.guest, vec![down(Key::ext(0x5B))]);
    }

    #[test]
    fn the_windows_key_stays_here_with_whatever_follows() {
        let mut t = Translator::default();
        let shift = t.feed(raw(vk::SHIFT, 0x2A, false, true), false);
        assert_eq!(shift.guest, vec![down(Key::LEFT_SHIFT)]);
        assert_eq!(t.feed(raw(vk::LWIN, 0x5B, true, true), false), Outcome::pass());
        // Win+Shift+S
        assert_eq!(t.feed(raw(0x53, 0x1F, false, true), false), Outcome::pass());
        assert_eq!(t.feed(raw(0x53, 0x1F, false, false), false), Outcome::pass());
        assert_eq!(t.feed(raw(vk::LWIN, 0x5B, true, false), false), Outcome::pass());
        // The Shift the guest was holding is released with the key.
        let shift = t.feed(raw(vk::SHIFT, 0x2A, false, false), false);
        assert!(!shift.pass);
        assert_eq!(shift.guest, vec![up(Key::LEFT_SHIFT)]);
        // Typing goes to the guest again.
        let a = t.feed(raw(A.0, A.1, false, true), false);
        assert_eq!(a.guest, vec![down(Key::new(0x1E))]);
        assert!(t.holds(A.1, false) && !t.holds(0x2A, false));
    }

    #[test]
    fn print_screen_and_media_keys_stay_here() {
        let mut t = Translator::default();
        assert_eq!(t.feed(raw(vk::SNAPSHOT, 0x37, true, true), false), Outcome::pass());
        assert_eq!(t.feed(raw(vk::SNAPSHOT, 0x37, true, false), false), Outcome::pass());
        // Volume up, even when the console grabs everything.
        assert_eq!(t.feed(raw(0xAF, 0x30, true, true), true), Outcome::pass());
    }

    #[test]
    fn ctrl_alt_left_releases_the_keyboard() {
        let mut t = Translator::default();
        t.feed(raw(vk::LCONTROL, 0x1D, false, true), true);
        t.feed(raw(vk::LMENU, 0x38, false, true), true);
        let left = t.feed(raw(vk::LEFT, 0x4B, true, true), true);
        assert_eq!(left.command, Some(Command::Release));
        assert!(!left.pass);
        let mut released = left.guest.clone();
        released.sort_by_key(|key| match key {
            GuestKey::Key { key, .. } => key.code,
            GuestKey::Pause => 0,
        });
        assert_eq!(released, vec![up(Key::LEFT_CTRL), up(Key::LEFT_ALT)]);
        // The physical releases stay hidden and send nothing more.
        for (code, scan, extended) in [(vk::LEFT, 0x4B, true), (vk::LMENU, 0x38, false), (vk::LCONTROL, 0x1D, false)] {
            assert_eq!(t.feed(raw(code, scan, extended, false), true), Outcome::swallow());
        }
    }

    #[test]
    fn ctrl_alt_end_is_ctrl_alt_del_in_the_guest() {
        let mut t = Translator::default();
        t.feed(raw(vk::RCONTROL, 0x1D, true, true), false);
        t.feed(raw(vk::LMENU, 0x38, false, true), false);
        let end = t.feed(raw(vk::END, 0x4F, true, true), false);
        assert_eq!(end.guest, vec![down(Key::DELETE)]);
        let end = t.feed(raw(vk::END, 0x4F, true, false), false);
        assert_eq!(end.guest, vec![up(Key::DELETE)]);
    }

    #[test]
    fn ctrl_alt_enter_toggles_the_full_window_view_once() {
        let mut t = Translator::default();
        t.feed(raw(vk::LCONTROL, 0x1D, false, true), false);
        t.feed(raw(vk::LMENU, 0x38, false, true), false);
        let enter = t.feed(raw(vk::RETURN, 0x1C, false, true), false);
        assert_eq!(enter.command, Some(Command::ToggleFullWindow));
        assert!(enter.guest.is_empty());
        let repeat = t.feed(raw(vk::RETURN, 0x1C, false, true), false);
        assert_eq!(repeat.command, None);
    }

    #[test]
    fn pause_is_sent_as_its_own_sequence() {
        let mut t = Translator::default();
        let out = t.feed(raw(vk::PAUSE, 0x45, false, true), false);
        assert_eq!(out.guest, vec![GuestKey::Pause]);
        assert_eq!(t.feed(raw(vk::PAUSE, 0x45, false, false), false), Outcome::swallow());
    }

    #[test]
    fn clearing_reports_keys_the_guest_still_holds() {
        let mut t = Translator::default();
        assert!(!t.clear());
        t.feed(raw(A.0, A.1, false, true), false);
        assert!(t.clear());
        // Afterwards the release belongs to this computer again.
        assert_eq!(t.feed(raw(A.0, A.1, false, false), false), Outcome::pass());
    }

    #[test]
    fn lock_fix_taps_only_what_differs() {
        let on = Locks { num: true, caps: false, scroll: false };
        assert!(lock_fix(on, on).is_empty());
        assert_eq!(lock_fix(on, Locks::default()), vec![Key::NUM_LOCK]);
        let all = Locks { num: false, caps: true, scroll: true };
        assert_eq!(lock_fix(all, on), vec![Key::NUM_LOCK, Key::CAPS_LOCK, Key::SCROLL_LOCK]);
    }

    #[test]
    fn keypad_follows_num_lock() {
        assert_eq!(keypad(Key::new(0x47), true), Some(Keypad::Char('7')));
        assert_eq!(keypad(Key::new(0x47), false), Some(Keypad::Navigation("Home")));
        assert_eq!(keypad(Key::new(0x4E), false), Some(Keypad::Char('+')));
        assert_eq!(keypad(Key::ext(0x35), false), Some(Keypad::Char('/')));
        // The arrow block is not the keypad.
        assert_eq!(keypad(Key::ext(0x47), true), None);
        assert_eq!(keypad(Key::new(0x1E), true), None);
    }

    #[test]
    fn text_round_trips_through_the_us_layout() {
        let text = "Hello, World! 42 {~}\n";
        let strokes: Vec<Stroke> = text.chars().map(|ch| us_stroke(ch).unwrap()).collect();
        let mut typed = String::new();
        let mut shift = false;
        for (key, down) in strokes_to_keys(&strokes) {
            if key.is_shift() {
                shift = down;
            } else if down {
                typed.push(if key == Key::ENTER { '\n' } else { us_char(key, shift, false).unwrap() });
            }
        }
        assert_eq!(typed, text);
        assert_eq!(us_stroke('é'), None);
        assert_eq!(us_char(Key::new(0x1E), false, true), Some('A'));
        assert_eq!(us_char(Key::new(0x1E), true, true), Some('a'));
        assert_eq!(us_char(Key::new(0x02), false, true), Some('1'));
        assert_eq!(normalize_text("a\r\nb\rc"), "a\nb\nc");
    }
}
