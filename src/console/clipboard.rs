//! The clipboard shared with a guest in an enhanced session.
//!
//! Hyper-V has no guest tools for this. What Virtual Machine Connection
//! calls an enhanced session is a remote desktop session with the guest's
//! own remote desktop service, and the shared clipboard is that protocol's
//! clipboard channel: each side announces what it holds whenever that
//! changes, and hands the data over when something is pasted on the other
//! side. Text, pictures and files travel this way, in both directions.
//!
//! This computer's side has to live on a thread that handles window
//! messages, which is the interface's. It exists for as long as the session
//! it belongs to: once that is gone nothing could deliver what the guest
//! had promised, and a paste on this computer would wait for it in vain.

use ironrdp_cliprdr::backend::{ClipboardMessage, ClipboardMessageProxy, CliprdrBackendFactory};
use ironrdp_cliprdr_native::WinClipboard;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, EnumThreadWindows, GetClassNameW, SendMessageW, WM_ACTIVATE, WM_ACTIVATEAPP, WM_NCDESTROY};

/// The class of the window the clipboard library listens with.
const MONITOR_CLASS: &str = "IronRDPClipboardMonitor";
/// Tells this module's addition to that window from the library's own.
const SUBCLASS_ID: usize = 0x5356;

/// Hands what the clipboard wants sent over to the session's thread.
#[derive(Debug)]
struct Forward(UnboundedSender<ClipboardMessage>);

impl ClipboardMessageProxy for Forward {
    fn send_clipboard_message(&self, message: ClipboardMessage) {
        // Nobody listening means the session is over.
        let _ = self.0.send(message);
    }
}

/// This computer's side of a shared clipboard. Stays on the thread that
/// made it, and takes the guest's data off the clipboard when it goes.
pub struct Shared {
    clipboard: Option<WinClipboard>,
    monitors: Vec<isize>,
}

/// The session's side: what builds the clipboard channel, and what this
/// computer's clipboard wants sent through it.
pub struct Channel {
    pub factory: Box<dyn CliprdrBackendFactory + Send>,
    pub messages: UnboundedReceiver<ClipboardMessage>,
}

/// Starts sharing this computer's clipboard. Call on the thread that handles
/// the application's window messages.
pub fn share() -> Result<(Shared, Channel), String> {
    let before = monitors();
    let (sender, messages) = unbounded_channel();
    let clipboard = WinClipboard::with_file_transfer(Forward(sender), true).map_err(|error| error.to_string())?;
    let monitors: Vec<isize> = monitors().into_iter().filter(|window| !before.contains(window)).collect();
    for monitor in &monitors {
        always_announce(*monitor);
    }
    let factory = clipboard.backend_factory();
    Ok((Shared { clipboard: Some(clipboard), monitors }, Channel { factory, messages }))
}

impl Drop for Shared {
    fn drop(&mut self) {
        drop(self.clipboard.take());
        // The library lets go of its window without closing it. Left alone
        // it would remain the owner of whatever the guest put on the
        // clipboard; closing it takes those empty promises off.
        for monitor in self.monitors.drain(..) {
            // SAFETY: the window was made on this thread by the clipboard
            // that was just dropped; a handle that is no longer valid is
            // refused by the system.
            unsafe { DestroyWindow(monitor as HWND) };
        }
    }
}

/// The library's listening windows on this thread.
fn monitors() -> Vec<isize> {
    unsafe extern "system" fn collect(window: HWND, found: LPARAM) -> i32 {
        let mut name = [0u16; 64];
        // SAFETY: the buffer is as long as stated, and `found` is the list
        // `monitors` passed for the duration of the enumeration.
        unsafe {
            let length = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32);
            if length > 0 && String::from_utf16_lossy(&name[..length as usize]) == MONITOR_CLASS {
                (*(found as *mut Vec<isize>)).push(window as isize);
            }
        }
        1
    }
    let mut found: Vec<isize> = Vec::new();
    // SAFETY: the callback only runs during this call, with the list above.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(collect), &raw mut found as LPARAM) };
    found
}

/// The library only tells the guest about something new on the clipboard
/// while this program is in the background, taking any change made while it
/// is in front for the guest's own. That would miss everything put there by
/// a program that never comes to the front, such as the remote control
/// software the computer is used through, and whatever is copied in this
/// program's own windows. The guest's own changes are recognised without
/// that rule (the library is then the clipboard's owner), so the listening
/// window is told once that the program is in the background and never
/// hears otherwise.
fn always_announce(monitor: isize) {
    unsafe extern "system" fn quiet(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, id: usize, _data: usize) -> LRESULT {
        match message {
            WM_ACTIVATE | WM_ACTIVATEAPP => 0,
            WM_NCDESTROY => {
                // SAFETY: removing this procedure from within itself is the
                // documented way to end a subclass with its window.
                unsafe {
                    RemoveWindowSubclass(window, Some(quiet), id);
                    DefSubclassProc(window, message, wparam, lparam)
                }
            }
            // SAFETY: passes the message on unchanged.
            _ => unsafe { DefSubclassProc(window, message, wparam, lparam) },
        }
    }
    // SAFETY: the window belongs to this thread; the procedure is a static
    // function that needs no data, and removes itself with the window.
    unsafe {
        SendMessageW(monitor as HWND, WM_ACTIVATEAPP, 0, 0);
        SetWindowSubclass(monitor as HWND, Some(quiet), SUBCLASS_ID, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp_cliprdr::pdu::ClipboardFormatId;

    #[test]
    fn what_the_clipboard_wants_sent_reaches_the_session() {
        let (sender, mut messages) = unbounded_channel();
        let forward = Forward(sender);
        forward.send_clipboard_message(ClipboardMessage::SendInitiatePaste(ClipboardFormatId::CF_UNICODETEXT));
        assert!(matches!(messages.try_recv(), Ok(ClipboardMessage::SendInitiatePaste(format)) if format == ClipboardFormatId::CF_UNICODETEXT));
        // A session that is gone is not an error for the clipboard.
        drop(messages);
        forward.send_clipboard_message(ClipboardMessage::SendInitiateCopy(Vec::new()));
    }

    #[test]
    fn sharing_starts_and_ends_without_leaving_a_window() {
        let before = monitors();
        let (shared, mut channel) = share().expect("the clipboard can be shared");
        assert_eq!(shared.monitors.len(), 1, "one listening window per shared clipboard");
        assert!(monitors().contains(&shared.monitors[0]));
        // A second one, as when a new session replaces the previous one,
        // keeps to its own window.
        let (second, _second_channel) = share().expect("a second clipboard can be shared");
        assert_ne!(second.monitors, shared.monitors);
        drop(shared);
        assert!(monitors().contains(&second.monitors[0]), "the other session's window stays");
        drop(second);
        assert_eq!(monitors(), before);
        // Building the channel's end works from here, as it does from the
        // session's thread.
        let _ = channel.messages.try_recv();
        drop(channel.factory);
    }
}
