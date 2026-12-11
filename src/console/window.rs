//! The application's window, where the console reads the keyboard and sets
//! the mouse pointer.
//!
//! The window belongs to the UI toolkit. Its window procedure is replaced
//! by one that looks at a handful of messages first (the keys while a
//! console has the keyboard, and the choice of pointer while one shows the
//! guest's) and passes everything else on untouched.

use super::{cursor, keyboard};
use std::sync::atomic::{AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GWLP_WNDPROC, HTCLIENT, PostMessageW, SetWindowLongPtrW, WM_APP, WM_CHAR, WM_DEADCHAR, WM_KEYDOWN, WM_KEYUP,
    WM_KILLFOCUS, WM_MOUSEMOVE, WM_SETCURSOR, WM_SYSCHAR, WM_SYSDEADCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDPROC,
};

/// Asks the window to set the mouse pointer again, after whatever the UI
/// toolkit did to it at the end of a frame.
pub(super) const REFRESH_POINTER: u32 = WM_APP + 0x356;

/// The application's window, once attached, and the window procedure that
/// was there before.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static PREVIOUS: AtomicIsize = AtomicIsize::new(0);

/// Starts looking at the messages of the application's window. Has to be
/// called on the thread that owns the window. Returns whether that worked;
/// without it the console forwards the keys the UI toolkit reports and draws
/// the guest's pointer itself.
pub fn attach(window: isize) -> bool {
    if window == 0 {
        return false;
    }
    let current = WINDOW.load(Ordering::SeqCst);
    if current != 0 {
        return current == window;
    }
    let procedure: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = window_proc;
    // SAFETY: the window belongs to this thread and lives as long as the
    // program uses it; `window_proc` has the signature of a window procedure
    // and passes on to the previous one whatever it does not take.
    let previous = unsafe { SetWindowLongPtrW(window as HWND, GWLP_WNDPROC, procedure as usize as isize) };
    if previous == 0 {
        return false;
    }
    PREVIOUS.store(previous, Ordering::SeqCst);
    WINDOW.store(window, Ordering::SeqCst);
    true
}

pub fn attached() -> bool {
    WINDOW.load(Ordering::SeqCst) != 0
}

/// The application's window, or 0 before one is attached.
pub(super) fn handle() -> isize {
    WINDOW.load(Ordering::SeqCst)
}

/// Puts a message in the window's queue. Does nothing without a window.
pub(super) fn post(message: u32, wparam: WPARAM, lparam: LPARAM) {
    let window = WINDOW.load(Ordering::SeqCst);
    if window != 0 {
        // SAFETY: posting to a window of this process; a window that is
        // gone makes the call fail and nothing else.
        unsafe { PostMessageW(window as HWND, message, wparam, lparam) };
    }
}

/// Hands a message to the window procedure of the UI toolkit.
fn pass_on(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let previous = PREVIOUS.load(Ordering::SeqCst);
    // SAFETY: `previous` is the window procedure this one replaced, called
    // on the window's own thread.
    unsafe {
        if previous == 0 {
            DefWindowProcW(window, message, wparam, lparam)
        } else {
            let previous: WNDPROC = std::mem::transmute::<isize, WNDPROC>(previous);
            CallWindowProcW(previous, window, message, wparam, lparam)
        }
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let answer = match message {
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => keyboard::key_message(message, wparam, lparam).then_some(0),
        WM_CHAR | WM_SYSCHAR | WM_DEADCHAR | WM_SYSDEADCHAR => keyboard::text_message(message, wparam).then_some(0),
        WM_KILLFOCUS => {
            keyboard::focus_lost();
            None
        }
        // Over the window's contents the console's pointer, if it shows
        // one, wins over the UI toolkit's.
        WM_SETCURSOR if (lparam & 0xFFFF) as u32 == HTCLIENT => cursor::apply().then_some(1),
        REFRESH_POINTER => {
            if !cursor::apply() {
                // The console has let go of the pointer: the UI toolkit
                // gets to choose its own again.
                let over_contents = (HTCLIENT | (WM_MOUSEMOVE << 16)) as LPARAM;
                pass_on(window, WM_SETCURSOR, window as WPARAM, over_contents);
            }
            Some(0)
        }
        _ => None,
    };
    answer.unwrap_or_else(|| pass_on(window, message, wparam, lparam))
}
