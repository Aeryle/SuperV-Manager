//! Keyboard capture for the console.
//!
//! While the console has the keyboard, keys are read where every Windows
//! program reads them: from the key messages of the application's own
//! window, before the interface gets to see them. They carry their real
//! scancodes (the keypad and the navigation keys stay distinct, modifiers
//! are keys of their own) and go to the guest from there, without waiting
//! for the next frame of the interface. This works for whatever puts keys in
//! the window: a keyboard, an on-screen keyboard, or the remote control
//! software somebody uses to reach this computer.
//!
//! The shortcuts Windows keeps for itself (the Windows key, Alt+Tab,
//! Ctrl+Esc, Print Screen) never reach a window. Only when those are meant
//! for the guest too is a system-wide keyboard hook installed, on a thread
//! of its own, and only for as long as that is wanted.
//!
//! While it is installed and this program's window is in front, the hook
//! reads *every* key, not just those shortcuts. A shortcut is two keys, and
//! they have to be seen in the order they were pressed: with Alt read at
//! the window and Tab read by the hook, a quick Alt+Tab reached the hook
//! before the window had got round to Alt, and went to this computer. One
//! reader keeps the order. The window keeps reading whatever the hook does
//! not take, so typing still does not depend on the hook: without it, or if
//! Windows drops it, keys arrive the first way.

use super::keys::{Command, GuestKey, Key, Outcome, RawKey, Translator, vk};
use super::platform::{self, Layout};
use super::{Input, InputSink, Waker, window};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, MAPVK_VK_TO_VSC_EX, MAPVK_VSC_TO_VK_EX, MapVirtualKeyW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageTime, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, KillTimer, LLKHF_EXTENDED, MSG, PM_NOREMOVE,
    PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_CHAR, WM_KEYDOWN, WM_KEYFIRST,
    WM_KEYLAST, WM_KEYUP, WM_SYSCHAR, WM_SYSKEYDOWN, WM_TIMER, WM_USER,
};

const INSTALL: u32 = WM_APP + 1;
const REMOVE: u32 = WM_APP + 2;
/// How often the hook is put in again while it is wanted. Windows removes a
/// hook that once took too long to answer, without saying so; on a computer
/// busy running virtual machines that can happen.
const RENEW_MS: u32 = 15_000;
/// "The input method has taken this key": not a key press to forward.
const VK_PROCESSKEY: u16 = 0xE5;
/// A key message that carries text instead of a key: touch and on-screen
/// keyboards, and programs that type on somebody's behalf.
const VK_PACKET: u16 = 0xE7;
/// Marks, in the scancode, the key presses Windows makes up.
const MADE_UP: u16 = 0x200;

struct Target {
    sink: InputSink,
    commands: Sender<Command>,
    wake: Waker,
    /// The shortcuts Windows keeps for itself go to the guest too.
    system_keys: bool,
}

#[derive(Default)]
struct State {
    target: Option<Target>,
    translator: Translator,
    /// The last key press went to the guest, so the text it produces must
    /// not reach the interface.
    swallow_text: bool,
    /// The last key press carried text instead of a key: the characters
    /// that follow are typed in the guest.
    text_follows: bool,
    high_surrogate: Option<u16>,
    /// Keys the hook took, whose releases are its own as well.
    hooked: Vec<(u16, bool)>,
    /// The keyboard was given back with the release shortcut: the hook
    /// leaves every key alone until a console takes the keyboard again.
    suspended: bool,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);
/// Whether a console has the keyboard, for the window to check at no cost.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Key presses handed to a guest since the program started.
static SENT: AtomicU64 = AtomicU64::new(0);
/// Key presses the system-wide hook read, of those.
static HOOKED: AtomicU64 = AtomicU64::new(0);
/// What became of the system-wide hook: see [`HookStatus`].
static HOOK: AtomicU8 = AtomicU8::new(0);
/// Whether the hook thread could be started.
static STARTED: OnceLock<bool> = OnceLock::new();
/// The hook thread's id once it can receive messages, 0 before.
static THREAD: AtomicU32 = AtomicU32::new(0);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// How many key presses have been handed to a guest so far. For telling
/// whether typing leaves this computer at all.
pub fn keys_sent() -> u64 {
    SENT.load(Ordering::Relaxed)
}

/// How many of those the system-wide hook read.
pub fn keys_hooked() -> u64 {
    HOOKED.load(Ordering::Relaxed)
}

/// What became of the hook that reads the shortcuts of Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookStatus {
    /// Not asked for.
    Off,
    Installed,
    /// Windows refused it: the shortcuts stay with this computer.
    Refused,
}

pub fn hook_status() -> HookStatus {
    match HOOK.load(Ordering::SeqCst) {
        1 => HookStatus::Installed,
        2 => HookStatus::Refused,
        _ => HookStatus::Off,
    }
}

/// Gives the keyboard to the guest behind `sink`. Shortcuts meant for the
/// console itself arrive on `commands`. Returns `false` when the window's
/// keys are not being read ([`window::attach`]), in which case the caller
/// has to forward what it can itself.
pub fn capture(sink: InputSink, commands: Sender<Command>, wake: Waker) -> bool {
    if !window::attached() {
        return false;
    }
    let mut state = state();
    if state.translator.clear()
        && let Some(previous) = &state.target
    {
        (previous.sink)(Input::ReleaseAll);
    }
    state.target = Some(Target { sink, commands, wake, system_keys: false });
    state.swallow_text = false;
    state.text_follows = false;
    state.high_surrogate = None;
    state.hooked.clear();
    state.suspended = false;
    ACTIVE.store(true, Ordering::SeqCst);
    true
}

/// Whether the shortcuts Windows keeps for itself (the Windows key,
/// Alt+Tab…) go to the guest. This is what the system-wide hook is for.
pub fn set_system_keys(on: bool) {
    let changed = match &mut state().target {
        Some(target) if target.system_keys != on => {
            target.system_keys = on;
            true
        }
        _ => false,
    };
    if !changed {
        return;
    }
    if on {
        // The thread installs the hook as soon as it runs.
        if start_thread() {
            post(INSTALL);
        }
    } else {
        post(REMOVE);
    }
}

/// Returns the keyboard to this computer.
pub fn release() {
    {
        let mut state = state();
        state.translator.clear();
        state.hooked.clear();
        state.suspended = false;
        if let Some(target) = state.target.take() {
            (target.sink)(Input::ReleaseAll);
        }
        ACTIVE.store(false, Ordering::SeqCst);
    }
    post(REMOVE);
}

/// Puts key messages in the window's queue as if they had been typed. They
/// take the same way as real ones from there on. For the screenshot tour
/// and tests: nothing outside this program's own window is touched.
pub fn post_keys(keys: &[(Key, bool)]) {
    for (key, down) in keys {
        let (virtual_key, parameter) = message_for(*key, *down);
        window::post(if *down { WM_KEYDOWN } else { WM_KEYUP }, virtual_key, parameter);
    }
}

/// The key message Windows would post for a key.
fn message_for(key: Key, down: bool) -> (WPARAM, LPARAM) {
    let scan = u32::from(key.code) | if key.extended { 0xE000 } else { 0 };
    // SAFETY: a table lookup without pointers.
    let specific = unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK_EX) } as u16;
    // Messages name both keys of a pair by one code.
    let virtual_key = match specific {
        vk::LSHIFT | vk::RSHIFT => vk::SHIFT,
        vk::LCONTROL | vk::RCONTROL => vk::CONTROL,
        vk::LMENU | vk::RMENU => vk::MENU,
        other => other,
    };
    let mut parameter: u32 = 1 | (u32::from(key.code) << 16);
    if key.extended {
        parameter |= 1 << 24;
    }
    if !down {
        parameter |= (1 << 30) | (1 << 31);
    }
    (usize::from(virtual_key), parameter as i32 as LPARAM)
}

// -- keys from the window ------------------------------------------------------

/// A key message, taken apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MessageKey {
    vk: u16,
    scan: u16,
    extended: bool,
    down: bool,
}

impl MessageKey {
    fn new(message: u32, wparam: WPARAM, lparam: LPARAM) -> Self {
        Self {
            vk: wparam as u16,
            scan: ((lparam >> 16) & 0xFF) as u16,
            extended: lparam & (1 << 24) != 0,
            down: matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN),
        }
    }
}

/// What a key message means to the translator. `made_up_ctrl` tells that
/// the message is the Ctrl that Windows puts in front of AltGr.
fn raw_key(key: MessageKey, made_up_ctrl: bool) -> RawKey {
    let MessageKey { vk: code, mut scan, mut extended, down } = key;
    if scan == 0 {
        // Messages made by programs may come without a scancode.
        // SAFETY: a table lookup without pointers.
        let mapped = unsafe { MapVirtualKeyW(u32::from(code), MAPVK_VK_TO_VSC_EX) };
        scan = (mapped & 0xFF) as u16;
        extended |= mapped & 0xFF00 == 0xE000;
    }
    if code == vk::SHIFT && extended {
        match scan {
            // The Shift that Windows presses and releases around keypad
            // keys while NumLock is on.
            0x2A => scan |= MADE_UP,
            // Some input methods mark the right Shift as extended.
            _ => extended = false,
        }
    }
    if code == vk::CONTROL && !extended && made_up_ctrl {
        scan |= MADE_UP;
    }
    RawKey { vk: code, scan, extended, down }
}

/// Whether the key message being handled is followed by the press of the
/// right Alt key, generated at the same instant: the mark of the Ctrl that
/// Windows makes up for AltGr.
fn right_alt_follows() -> bool {
    // SAFETY: reads the time of the message this thread is handling and
    // looks at the next keyboard message without removing it.
    unsafe {
        let time = GetMessageTime() as u32;
        let mut next: MSG = std::mem::zeroed();
        PeekMessageW(&mut next, std::ptr::null_mut(), WM_KEYFIRST, WM_KEYLAST, PM_NOREMOVE) != 0
            && matches!(next.message, WM_KEYDOWN | WM_SYSKEYDOWN)
            && next.wParam as u16 == vk::MENU
            && next.lParam & (1 << 24) != 0
            && next.time == time
    }
}

/// Sends what the translator decided for one key. Returns the console's
/// wake-up call when a shortcut was meant for it.
fn deliver(target: &Target, outcome: &Outcome) -> Option<Waker> {
    for key in &outcome.guest {
        (target.sink)(match *key {
            GuestKey::Key { key, down } => {
                if down {
                    SENT.fetch_add(1, Ordering::Relaxed);
                }
                Input::Key { key, down }
            }
            GuestKey::Pause => Input::Pause,
        });
    }
    outcome.command.map(|command| {
        let _ = target.commands.send(command);
        target.wake.clone()
    })
}

/// Handles a key message. Returns whether the guest took it.
pub(super) fn key_message(message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    if !ACTIVE.load(Ordering::SeqCst) {
        return false;
    }
    let key = MessageKey::new(message, wparam, lparam);
    if key.vk == VK_PROCESSKEY {
        return false;
    }
    // Looking at the queue may run other message handlers of this window,
    // so it happens before the state is locked.
    let left_ctrl = key.vk == vk::CONTROL && !key.extended;
    let alt_gr_follows = left_ctrl && key.down && right_alt_follows();
    // Releasing one Shift while the other is still down is not reported;
    // the next Shift release stands for both.
    let shifts_up: Vec<u16> = if !key.down && key.vk == vk::SHIFT {
        // SAFETY: reads this thread's view of the keyboard.
        let up = |code: u16| unsafe { GetKeyState(i32::from(code)) } >= 0;
        [(vk::LSHIFT, 0x2A), (vk::RSHIFT, 0x36)].into_iter().filter(|(code, _)| up(*code)).map(|(_, scan)| scan).collect()
    } else {
        Vec::new()
    };

    let (taken, wake) = {
        let mut state = state();
        let State { target, translator, swallow_text, text_follows, high_surrogate, .. } = &mut *state;
        let Some(target) = target else { return false };
        if key.vk == VK_PACKET {
            // The key is only the envelope; its text follows.
            *text_follows = key.down;
            *high_surrogate = None;
            return true;
        }
        // A release belongs to whatever its press was taken for.
        let made_up_ctrl = if key.down { alt_gr_follows } else { left_ctrl && translator.knows(0x1D | MADE_UP, false) };
        let raw = raw_key(key, made_up_ctrl);
        // A shortcut of Windows that shows up here was not taken by the
        // hook, so Windows is acting on it: it is never the guest's.
        let outcome = translator.feed(raw, false);
        let wake = deliver(target, &outcome);
        for scan in shifts_up {
            if scan != raw.scan && translator.holds(scan, false) {
                let other = translator.feed(RawKey { vk: vk::SHIFT, scan, extended: false, down: false }, false);
                deliver(target, &other);
            }
        }
        if key.down {
            *swallow_text = !outcome.pass;
            *text_follows = false;
        }
        (!outcome.pass, wake)
    };
    // Outside the lock: the interface must not hold up the next key.
    if let Some(wake) = wake {
        wake();
    }
    taken
}

/// Handles the text a key press produced. Returns whether to keep it from
/// the interface.
pub(super) fn text_message(message: u32, wparam: WPARAM) -> bool {
    if !ACTIVE.load(Ordering::SeqCst) {
        return false;
    }
    let mut state = state();
    let State { target, swallow_text, text_follows, high_surrogate, .. } = &mut *state;
    let Some(target) = target else { return false };
    if !*text_follows {
        return *swallow_text;
    }
    if !matches!(message, WM_CHAR | WM_SYSCHAR) {
        return true;
    }
    let unit = wparam as u16;
    let character = match (high_surrogate.take(), unit) {
        (Some(high), 0xDC00..=0xDFFF) => char::decode_utf16([high, unit]).next().and_then(Result::ok),
        (_, 0xD800..=0xDBFF) => {
            *high_surrogate = Some(unit);
            None
        }
        _ => char::from_u32(u32::from(unit)),
    };
    if let Some(character) = character {
        // Typed with the keys that make this character on this computer's
        // layout, like text from the clipboard.
        let text = if character == '\r' { "\n".to_owned() } else { character.to_string() };
        let (typed, _) = platform::text_to_keys(&text, Layout::Host);
        if !typed.is_empty() {
            SENT.fetch_add(1, Ordering::Relaxed);
            (target.sink)(Input::Type(typed));
        }
    }
    true
}

/// The window no longer has the keyboard: nothing may stay pressed in the
/// guest, since the releases will not arrive here.
pub(super) fn focus_lost() {
    let mut state = state();
    state.hooked.clear();
    state.swallow_text = false;
    state.text_follows = false;
    state.high_surrogate = None;
    if state.translator.clear()
        && let Some(target) = &state.target
    {
        (target.sink)(Input::ReleaseAll);
    }
}

// -- the system-wide hook ------------------------------------------------------

/// Starts the hook thread on first use, without waiting for it. Returns
/// whether there is one.
fn start_thread() -> bool {
    *STARTED.get_or_init(|| std::thread::Builder::new().name("console-keyboard".into()).spawn(hook_thread).is_ok())
}

/// Tells the hook thread to look at [`STATE`] again. Callers change the state
/// first: a thread that is still starting has no id yet and reads the state
/// by itself once it has published one, so no request falls between the two.
fn post(message: u32) {
    let thread = THREAD.load(Ordering::SeqCst);
    if thread != 0 {
        // SAFETY: posting a thread message has no memory safety requirements.
        unsafe { PostThreadMessageW(thread, message, 0, 0) };
    }
}

fn hook_wanted() -> bool {
    state().target.as_ref().is_some_and(|target| target.system_keys)
}

/// Installs the hook on the calling thread. Without it the system's own
/// shortcuts simply stay with this computer.
fn install() -> HHOOK {
    // SAFETY: `hook_proc` has the signature the system expects, and the
    // module handle of the executable is always valid.
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), GetModuleHandleW(std::ptr::null()), 0) };
    HOOK.store(if hook.is_null() { 2 } else { 1 }, Ordering::SeqCst);
    hook
}

fn remove(hook: HHOOK) {
    // SAFETY: `hook` came from `install` on this thread and is removed once.
    unsafe { UnhookWindowsHookEx(hook) };
    HOOK.store(0, Ordering::SeqCst);
}

fn hook_thread() {
    // SAFETY: an ordinary message loop; the hook handle is created and
    // destroyed on this thread only.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        // Thread messages need the queue to exist before the id is published.
        PeekMessageW(&mut message, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
        THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
        let mut hook: HHOOK = std::ptr::null_mut();
        let mut timer = 0;
        // Asked for while this thread was starting.
        if hook_wanted() {
            hook = install();
        }
        loop {
            // The timer runs for as long as there is a hook to renew.
            if !hook.is_null() && timer == 0 {
                timer = SetTimer(std::ptr::null_mut(), 0, RENEW_MS, None);
            } else if hook.is_null() && timer != 0 {
                KillTimer(std::ptr::null_mut(), timer);
                timer = 0;
            }
            if GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) <= 0 {
                break;
            }
            match message.message {
                INSTALL if hook.is_null() => {
                    if hook_wanted() {
                        hook = install();
                    }
                }
                REMOVE if !hook.is_null() => {
                    // It may have been asked for again in the meantime.
                    if !hook_wanted() {
                        remove(hook);
                        hook = std::ptr::null_mut();
                    }
                }
                // Put the hook in afresh, in case Windows dropped it. Not
                // while it holds a key: the release would go astray.
                WM_TIMER if !hook.is_null() && hook_wanted() && state().hooked.is_empty() => {
                    let fresh = install();
                    if !fresh.is_null() {
                        UnhookWindowsHookEx(hook);
                        hook = fresh;
                    } else {
                        // The old one may still be there; it is kept.
                        HOOK.store(1, Ordering::SeqCst);
                    }
                }
                _ => {}
            }
        }
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION the system passes a valid KBDLLHOOKSTRUCT.
        let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if let Some(raw) = hook_raw(info.vkCode, info.scanCode, info.flags & LLKHF_EXTENDED != 0, down)
            && hooked_key(raw)
        {
            return 1;
        }
    }
    // SAFETY: forwards the unchanged arguments, as the hook contract asks.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// Whether this program's own window is the one being typed into. Not any
/// window of the program: a file dialog must keep its keys.
fn foreground_is_ours() -> bool {
    let ours = window::handle();
    // SAFETY: only reads which window is in front.
    ours != 0 && unsafe { GetForegroundWindow() } as isize == ours
}

/// What a key seen by the hook means to the translator, described the way
/// the same key is when it comes as a message of the window, so that a key
/// pressed on one way and released on the other is still one key. `None`
/// for what is not a key press to forward.
fn hook_raw(vk_code: u32, scan_code: u32, flagged_extended: bool, down: bool) -> Option<RawKey> {
    let code = vk_code.min(0xFFFF) as u16;
    if matches!(code, VK_PACKET | VK_PROCESSKEY) {
        // Text, or a key an input method has taken: the window's business.
        return None;
    }
    let mut scan = scan_code.min(0xFFFF) as u16;
    let mut extended = flagged_extended;
    if scan == 0 {
        // Programs that type on somebody's behalf may leave it out.
        // SAFETY: a table lookup without pointers.
        let mapped = unsafe { MapVirtualKeyW(vk_code, MAPVK_VK_TO_VSC_EX) };
        scan = (mapped & 0xFF) as u16;
        extended |= mapped & 0xFF00 == 0xE000;
    }
    // The hook is told that the right Shift is an extended key; it is not.
    if code == vk::RSHIFT {
        extended = false;
    }
    Some(RawKey { vk: code, scan, extended, down })
}

/// Whether the hook, and not the window, deals with a key. A key belongs to
/// whoever took its press: one that went down before the hook was there is
/// finished by the window, so that Windows sees the release of every press
/// it saw.
fn hook_owns(hooked: &[(u16, bool)], translator: &Translator, raw: RawKey) -> bool {
    let id = (raw.scan, raw.extended);
    if hooked.contains(&id) {
        return true;
    }
    raw.down && !translator.knows(raw.scan, raw.extended)
}

/// Handles one key seen by the hook. Returns whether to hide it from this
/// computer.
fn hooked_key(raw: RawKey) -> bool {
    let (taken, wake) = {
        let mut state = state();
        let State { target, translator, hooked, suspended, .. } = &mut *state;
        let Some(target) = target else { return false };
        if !target.system_keys || *suspended || !foreground_is_ours() {
            return false;
        }
        if !hook_owns(hooked, translator, raw) {
            return false;
        }
        let id = (raw.scan, raw.extended);
        let outcome = translator.feed(raw, true);
        hooked.retain(|held| *held != id);
        if raw.down && !outcome.pass {
            hooked.push(id);
            HOOKED.fetch_add(1, Ordering::Relaxed);
        }
        if outcome.command == Some(Command::Release) {
            // Whatever happens to the interface, the keyboard is this
            // computer's again from the next key on.
            *suspended = true;
        }
        (!outcome.pass, deliver(target, &outcome))
    };
    if let Some(wake) = wake {
        wake();
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::mpsc::channel;
    use crate::console::cursor;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GetCursor, HTCAPTION, HTCLIENT, HWND_MESSAGE, PM_REMOVE, PostMessageW, SendMessageW,
        TranslateMessage, WM_KILLFOCUS, WM_MOUSEMOVE, WM_SETCURSOR, WM_SYSKEYUP,
    };

    fn message_key(code: u16, scan: u16, extended: bool, down: bool) -> MessageKey {
        MessageKey { vk: code, scan, extended, down }
    }

    #[test]
    fn key_messages_are_taken_apart() {
        // "A" pressed: repeat count 1, scancode 0x1E.
        let key = MessageKey::new(WM_KEYDOWN, 0x41, 0x001E_0001);
        assert_eq!(key, message_key(0x41, 0x1E, false, true));
        // Right arrow released: extended, with the two release bits.
        let key = MessageKey::new(WM_KEYUP, 0x27, 0xC14D_0001_u32 as i32 as LPARAM);
        assert_eq!(key, message_key(0x27, 0x4D, true, false));
        let key = MessageKey::new(WM_SYSKEYDOWN, usize::from(vk::MENU), 0x2038_0001);
        assert_eq!(key, message_key(vk::MENU, 0x38, false, true));
    }

    #[test]
    fn keys_keep_their_scancodes_and_made_up_ones_are_marked() {
        let plain = |code, scan, extended| raw_key(message_key(code, scan, extended, true), false);
        // Keypad 4 and the left arrow share a scancode and differ by the flag.
        assert_eq!(plain(0x64, 0x4B, false), RawKey { vk: 0x64, scan: 0x4B, extended: false, down: true });
        assert_eq!(plain(vk::LEFT, 0x4B, true), RawKey { vk: vk::LEFT, scan: 0x4B, extended: true, down: true });
        // Both Shift keys are their own keys…
        assert_eq!(plain(vk::SHIFT, 0x2A, false).scan, 0x2A);
        assert_eq!(plain(vk::SHIFT, 0x36, false).scan, 0x36);
        // …the Shift made up around keypad keys is marked…
        assert_eq!(plain(vk::SHIFT, 0x2A, true).scan, 0x2A | MADE_UP);
        // …and a right Shift that an input method calls extended is not one.
        assert_eq!(plain(vk::SHIFT, 0x36, true), RawKey { vk: vk::SHIFT, scan: 0x36, extended: false, down: true });
        // Ctrl is Ctrl, unless it is the one in front of AltGr.
        assert_eq!(plain(vk::CONTROL, 0x1D, false).scan, 0x1D);
        assert_eq!(raw_key(message_key(vk::CONTROL, 0x1D, false, true), true).scan, 0x1D | MADE_UP);
        assert_eq!(raw_key(message_key(vk::CONTROL, 0x1D, true, true), true).scan, 0x1D);
        // A message without a scancode gets the one of its key.
        assert_eq!(plain(vk::RETURN, 0, false).scan, 0x1C);
        assert_eq!(plain(vk::TAB, 0, false).scan, 0x0F);
    }

    #[test]
    fn keys_from_the_hook_are_described_like_keys_from_the_window() {
        let key = |code: u16, scan: u32, extended: bool| hook_raw(u32::from(code), scan, extended, true).unwrap();
        assert_eq!(key(0x41, 0x1E, false), RawKey { vk: 0x41, scan: 0x1E, extended: false, down: true });
        assert_eq!(hook_raw(0x41, 0x1E, false, false).unwrap().down, false);
        // The hook calls the right Shift an extended key. The window does
        // not, and both must mean the same key.
        let hooked = key(vk::RSHIFT, 0x36, true);
        let windowed = raw_key(message_key(vk::SHIFT, 0x36, false, true), false);
        assert_eq!((hooked.scan, hooked.extended), (windowed.scan, windowed.extended));
        // The Ctrl that Windows puts in front of AltGr arrives marked.
        let made_up = key(vk::LCONTROL, 0x21D, false);
        let windowed = raw_key(message_key(vk::CONTROL, 0x1D, false, true), true);
        assert_eq!((made_up.scan, made_up.extended), (windowed.scan, windowed.extended));
        assert!(made_up.scan > 0xFF);
        // Arrows and the keypad stay apart.
        assert_eq!(key(vk::LEFT, 0x4B, true), RawKey { vk: vk::LEFT, scan: 0x4B, extended: true, down: true });
        assert_eq!(key(0x64, 0x4B, false).extended, false);
        // Programs that type for somebody may leave the scancode out.
        assert_eq!(key(vk::RETURN, 0, false).scan, 0x1C);
        assert_eq!(key(vk::LWIN, 0, false), RawKey { vk: vk::LWIN, scan: 0x5B, extended: true, down: true });
        // Text and keys taken by an input method are the window's business.
        assert_eq!(hook_raw(u32::from(VK_PACKET), 0x263A, false, true), None);
        assert_eq!(hook_raw(u32::from(VK_PROCESSKEY), 0x1E, false, true), None);
    }

    #[test]
    fn a_key_belongs_to_whoever_took_its_press() {
        let raw = |code: u16, scan: u16, down: bool| RawKey { vk: code, scan, extended: false, down };
        let mut translator = Translator::default();
        let mut hooked: Vec<(u16, bool)> = Vec::new();
        // A went down at the window, before the hook was there.
        translator.feed(raw(0x41, 0x1E, true), false);
        assert!(!hook_owns(&hooked, &translator, raw(0x41, 0x1E, true)), "its repeats stay with the window");
        assert!(!hook_owns(&hooked, &translator, raw(0x41, 0x1E, false)), "and so does its release");
        // A new key is the hook's, press and release.
        assert!(hook_owns(&hooked, &translator, raw(0x42, 0x30, true)));
        translator.feed(raw(0x42, 0x30, true), true);
        hooked.push((0x30, false));
        assert!(hook_owns(&hooked, &translator, raw(0x42, 0x30, true)));
        assert!(hook_owns(&hooked, &translator, raw(0x42, 0x30, false)));
        // The release of a key nobody saw go down is left alone.
        assert!(!hook_owns(&hooked, &translator, raw(0x43, 0x2E, false)));
    }

    /// Alt+Tab and the Windows key, read by the hook alone: the guest gets
    /// every key in the order it was pressed and this computer gets none.
    #[test]
    fn shortcuts_read_by_the_hook_arrive_whole_and_in_order() {
        let mut translator = Translator::default();
        let mut hooked: Vec<(u16, bool)> = Vec::new();
        let mut guest = Vec::new();
        let mut passed = 0;
        let mut press = |vk_code: u16, scan: u32, extended: bool, down: bool| {
            let raw = hook_raw(u32::from(vk_code), scan, extended, down).unwrap();
            assert!(hook_owns(&hooked, &translator, raw), "{raw:?}");
            let outcome = translator.feed(raw, true);
            let id = (raw.scan, raw.extended);
            hooked.retain(|held| *held != id);
            if raw.down && !outcome.pass {
                hooked.push(id);
            }
            passed += usize::from(outcome.pass);
            guest.extend(outcome.guest);
        };
        press(vk::LMENU, 0x38, false, true);
        press(vk::TAB, 0x0F, false, true);
        press(vk::TAB, 0x0F, false, false);
        press(vk::LMENU, 0x38, false, false);
        press(vk::LWIN, 0x5B, true, true);
        press(0x45, 0x12, false, true);
        press(0x45, 0x12, false, false);
        press(vk::LWIN, 0x5B, true, false);
        let key = |key, down| GuestKey::Key { key, down };
        assert_eq!(
            guest,
            vec![
                key(Key::LEFT_ALT, true),
                key(Key::TAB, true),
                key(Key::TAB, false),
                key(Key::LEFT_ALT, false),
                key(Key::ext(0x5B), true),
                key(Key::new(0x12), true),
                key(Key::new(0x12), false),
                key(Key::ext(0x5B), false),
            ]
        );
        assert_eq!(passed, 0);
        assert!(hooked.is_empty());
    }

    #[test]
    fn posted_messages_look_like_typed_ones() {
        let (code, parameter) = message_for(Key::new(0x1E), true);
        assert_eq!(MessageKey::new(WM_KEYDOWN, code, parameter).scan, 0x1E);
        let (code, parameter) = message_for(Key::LEFT_SHIFT, false);
        assert_eq!(MessageKey::new(WM_KEYUP, code, parameter), message_key(vk::SHIFT, 0x2A, false, false));
        let (code, parameter) = message_for(Key::RIGHT_ALT, true);
        assert_eq!(MessageKey::new(WM_KEYDOWN, code, parameter), message_key(vk::MENU, 0x38, true, true));
        let (code, parameter) = message_for(Key::ext(0x1C), true);
        assert_eq!(MessageKey::new(WM_KEYDOWN, code, parameter), message_key(vk::RETURN, 0x1C, true, true));
    }

    /// Handles everything in this thread's message queue, the way the
    /// program's own message loop does.
    fn pump() {
        // SAFETY: an ordinary message loop on the thread that owns the window.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    fn post(window: HWND, message: u32, code: u16, scan: u16, extended: bool) {
        let mut parameter: u32 = 1 | (u32::from(scan) << 16);
        if extended {
            parameter |= 1 << 24;
        }
        if matches!(message, WM_KEYUP | WM_SYSKEYUP) {
            parameter |= (1 << 30) | (1 << 31);
        }
        // SAFETY: posting to a window of this thread.
        unsafe { PostMessageW(window, message, usize::from(code), parameter as i32 as LPARAM) };
    }

    /// The whole way of a key through a real window: message queue, text
    /// translation, the window procedure, the translator and the guest's
    /// input. One test, because the window and who has the keyboard are
    /// process-wide.
    #[test]
    fn keys_typed_into_the_window_reach_the_guest() {
        // A message-only window: never shown, never focused, and reachable
        // by nothing but the messages this test posts to it.
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: creates a window of a system class, owned by this thread.
        let window = unsafe {
            CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
        };
        assert!(!window.is_null());
        assert!(!capture(Arc::new(|_| {}), channel().0, Arc::new(|| {})), "nothing is captured before a window is attached");
        assert!(window::attach(window as isize));
        assert!(window::attach(window as isize), "attaching twice is harmless");

        let (inputs_tx, inputs) = channel();
        let sink: InputSink = Arc::new(move |input| {
            let _ = inputs_tx.send(input);
        });
        let (commands_tx, commands) = channel();
        let taken = || -> Vec<Input> { inputs.try_iter().collect() };
        let key = |key, down| Input::Key { key, down };

        // Nobody has the keyboard: keys pass through untouched.
        post(window, WM_KEYDOWN, 0x41, 0x1E, false);
        post(window, WM_KEYUP, 0x41, 0x1E, false);
        pump();
        assert!(taken().is_empty());

        let before = keys_sent();
        assert!(capture(sink, commands_tx, Arc::new(|| {})));

        // A letter, a keypad key, the arrow with the same scancode, Enter on
        // the keypad.
        for (code, scan, extended) in [(0x41, 0x1E, false), (0x64, 0x4B, false), (vk::LEFT, 0x4B, true), (vk::RETURN, 0x1C, true)] {
            post(window, WM_KEYDOWN, code, scan, extended);
            post(window, WM_KEYUP, code, scan, extended);
        }
        pump();
        assert_eq!(
            taken(),
            vec![
                key(Key::new(0x1E), true),
                key(Key::new(0x1E), false),
                key(Key::new(0x4B), true),
                key(Key::new(0x4B), false),
                key(Key::ext(0x4B), true),
                key(Key::ext(0x4B), false),
                key(Key::ext(0x1C), true),
                key(Key::ext(0x1C), false),
            ]
        );
        assert_eq!(keys_sent() - before, 4);

        // Shift+2, then both Alt keys as system key messages.
        post(window, WM_KEYDOWN, vk::SHIFT, 0x2A, false);
        post(window, WM_KEYDOWN, 0x32, 0x03, false);
        post(window, WM_KEYUP, 0x32, 0x03, false);
        post(window, WM_KEYUP, vk::SHIFT, 0x2A, false);
        post(window, WM_SYSKEYDOWN, vk::MENU, 0x38, false);
        post(window, WM_SYSKEYDOWN, 0x46, 0x21, false);
        post(window, WM_SYSKEYUP, 0x46, 0x21, false);
        post(window, WM_KEYUP, vk::MENU, 0x38, false);
        pump();
        assert_eq!(
            taken(),
            vec![
                key(Key::LEFT_SHIFT, true),
                key(Key::new(0x03), true),
                key(Key::new(0x03), false),
                key(Key::LEFT_SHIFT, false),
                key(Key::LEFT_ALT, true),
                key(Key::new(0x21), true),
                key(Key::new(0x21), false),
                key(Key::LEFT_ALT, false),
            ]
        );

        // AltGr: Windows posts a Ctrl in front of the right Alt, both made at
        // the same instant, and the guest must get the Alt alone. The two
        // posts here can fall on either side of a clock tick, so try again
        // when they did.
        let mut alt_gr_alone = false;
        for _ in 0..20 {
            post(window, WM_KEYDOWN, vk::CONTROL, 0x1D, false);
            post(window, WM_KEYDOWN, vk::MENU, 0x38, true);
            pump();
            post(window, WM_KEYUP, vk::CONTROL, 0x1D, false);
            post(window, WM_KEYUP, vk::MENU, 0x38, true);
            pump();
            let got = taken();
            assert!(got.contains(&key(Key::RIGHT_ALT, true)) && got.contains(&key(Key::RIGHT_ALT, false)), "{got:?}");
            if got == vec![key(Key::RIGHT_ALT, true), key(Key::RIGHT_ALT, false)] {
                alt_gr_alone = true;
                break;
            }
        }
        assert!(alt_gr_alone);

        // The lock keys reach both sides; the Windows key and what follows
        // it stay here.
        post(window, WM_KEYDOWN, vk::NUMLOCK, 0x45, true);
        post(window, WM_KEYUP, vk::NUMLOCK, 0x45, true);
        post(window, WM_KEYDOWN, vk::LWIN, 0x5B, true);
        post(window, WM_KEYDOWN, 0x45, 0x12, false);
        post(window, WM_KEYUP, 0x45, 0x12, false);
        post(window, WM_KEYUP, vk::LWIN, 0x5B, true);
        pump();
        assert_eq!(taken(), vec![key(Key::NUM_LOCK, true), key(Key::NUM_LOCK, false)]);

        // Text that arrives without a key is typed with this computer's
        // layout: whatever the keys are, the same ones go down and up.
        post(window, WM_KEYDOWN, VK_PACKET, 0, false);
        // SAFETY: posting to a window of this thread.
        unsafe { PostMessageW(window, WM_CHAR, 'a' as usize, 1) };
        post(window, WM_KEYUP, VK_PACKET, 0, false);
        pump();
        let typed = taken();
        match typed.as_slice() {
            [Input::Type(keys)] => {
                assert!(!keys.is_empty() && keys.len() % 2 == 0, "{keys:?}");
                assert_eq!(keys.iter().filter(|(_, down)| *down).count(), keys.len() / 2);
            }
            other => panic!("expected typed text, got {other:?}"),
        }

        // Ctrl+Alt+Left gives the keyboard back: the guest lets go of both
        // keys and the console is told.
        post(window, WM_KEYDOWN, vk::CONTROL, 0x1D, false);
        pump();
        post(window, WM_SYSKEYDOWN, vk::MENU, 0x38, false);
        post(window, WM_SYSKEYDOWN, vk::LEFT, 0x4B, true);
        pump();
        let got = taken();
        assert_eq!(got.len(), 4, "{got:?}");
        assert!(got.contains(&key(Key::LEFT_CTRL, false)) && got.contains(&key(Key::LEFT_ALT, false)));
        assert_eq!(commands.try_recv(), Ok(Command::Release));

        // A key held when the window loses the keyboard is released.
        release();
        assert!(taken().contains(&Input::ReleaseAll));
        let (inputs_tx, inputs) = channel();
        let sink: InputSink = Arc::new(move |input| {
            let _ = inputs_tx.send(input);
        });
        assert!(capture(sink, channel().0, Arc::new(|| {})));
        post(window, WM_KEYDOWN, 0x41, 0x1E, false);
        pump();
        // SAFETY: a message to a window of this thread.
        unsafe { SendMessageW(window, WM_KILLFOCUS, 0, 0) };
        assert_eq!(inputs.try_iter().collect::<Vec<_>>(), vec![key(Key::new(0x1E), true), Input::ReleaseAll]);
        // Its release then belongs to this computer and sends nothing more.
        post(window, WM_KEYUP, 0x41, 0x1E, false);
        pump();
        assert!(inputs.try_iter().next().is_none());

        // After the keyboard is returned nothing is taken any more.
        release();
        let _ = inputs.try_iter().count();
        post(window, WM_KEYDOWN, 0x41, 0x1E, false);
        post(window, WM_KEYUP, 0x41, 0x1E, false);
        pump();
        assert!(inputs.try_iter().next().is_none());

        // The window also answers for the console's pointer: over its
        // contents the console's is the one to show, over its frame not.
        let current = || unsafe { GetCursor() } as isize;
        let ask = |over: u32| unsafe { SendMessageW(window, WM_SETCURSOR, window as WPARAM, (over | (WM_MOUSEMOVE << 16)) as LPARAM) };
        let pointer = cursor::NativeCursor::new(&cursor::Picture::blank()).expect("an invisible pointer");
        assert!(cursor::available() && cursor::show(Some(&pointer)));
        assert_eq!(cursor::shown(), pointer.handle());
        assert_eq!(current(), pointer.handle());
        ask(HTCAPTION);
        assert_ne!(current(), pointer.handle(), "the frame keeps its own pointer");
        assert_eq!(ask(HTCLIENT), 1);
        assert_eq!(current(), pointer.handle());
        // Whatever sets another pointer at the end of a frame is corrected
        // by the message `show` leaves in the queue.
        ask(HTCAPTION);
        cursor::show(Some(&pointer));
        assert_eq!(current(), pointer.handle());
        ask(HTCAPTION);
        pump();
        assert_eq!(current(), pointer.handle());
        // Given back, the window chooses again.
        assert!(cursor::show(None));
        pump();
        assert_ne!(current(), pointer.handle());
        ask(HTCLIENT);
        assert_ne!(current(), pointer.handle());
        // A pointer that is destroyed while shown is not shown any more.
        cursor::show(Some(&pointer));
        let handle = pointer.handle();
        drop(pointer);
        assert_eq!(cursor::shown(), 0);
        assert_ne!(current(), handle);
        pump();

        // SAFETY: the window was created above on this thread.
        unsafe { DestroyWindow(window) };
    }
}
