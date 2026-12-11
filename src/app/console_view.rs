//! The Console tab: the virtual machine's screen, keyboard and mouse inside
//! the application.

use super::theme::Palette;
use super::vm_view::VmTab;
use super::{App, Cmd, Selection, ToastKind, widgets};
use crate::backend::Action;
use crate::console::cursor::{self, NativeCursor};
use crate::console::keys::{self, Command};
use crate::console::platform::{self, Layout};
use crate::console::{self, Console, Event, Input, Key, Locks, MouseButton, Patch, Pointer, PointerShape, Request, Transport};
use crate::folders;
use crate::model::*;
use eframe::egui::{self, Align, Color32, CornerRadius, Rect, RichText, Sense, Ui, UiBuilder, pos2, vec2};
use egui_phosphor::regular as icons;
use serde::{Deserialize, Serialize};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// How long the guest's lock keys may differ from this computer's before
/// the console corrects them. Covers the moment between a key press and the
/// guest reporting its new state.
const LOCK_SETTLE: Duration = Duration::from_millis(400);
const LOCK_FIX_INTERVAL: Duration = Duration::from_millis(1500);
/// Corrections in a row before the console stops pressing lock keys in a
/// guest whose reported state does not follow them.
const MAX_LOCK_FIXES: u32 = 3;
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(3);
/// Failed attempts in a row before the console waits to be asked again.
const MAX_RETRIES: u32 = 3;
/// Longest text the console agrees to type.
const MAX_TYPED_CHARS: usize = 20_000;
/// How long the space for the guest's screen has to keep its size before
/// the guest of an enhanced session is asked to follow: a window being
/// dragged to a new size passes through many.
const RESIZE_SETTLE: Duration = Duration::from_millis(400);
/// For this long after an enhanced session ended, the guest going down is
/// taken for the reason, and the basic session is opened to watch it.
const ENHANCED_GRACE: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConsoleSettings {
    /// Scale the guest's screen to the space available instead of showing
    /// it pixel for pixel.
    pub fit: bool,
    /// Send the shortcuts Windows keeps for itself (the Windows key,
    /// Alt+Tab…) to the guest while it has the keyboard. Under a new name
    /// since it is on unless turned off: an earlier setting of the same
    /// kind was off unless turned on, and is not carried over.
    pub system_keys: bool,
    /// Keep the guest's lock keys in step with this computer's.
    pub sync_locks: bool,
    /// Never show this computer's arrow over the guest's screen, for guests
    /// that draw a pointer of their own without telling.
    pub hide_host_pointer: bool,
    /// Use an enhanced session whenever the guest offers one: its own
    /// remote desktop service, with a clipboard shared with this computer
    /// and a screen that follows the window.
    pub enhanced: bool,
}

impl Default for ConsoleSettings {
    fn default() -> Self {
        Self {
            fit: true,
            system_keys: true,
            sync_locks: true,
            hide_host_pointer: false,
            enhanced: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Nothing to connect to, or not asked to.
    Idle,
    Connecting,
    Connected,
    Closed { message: String, failed: bool },
}

/// State of the console of the selected virtual machine.
pub struct ConsoleView {
    pub vm_id: String,
    console: Option<Console>,
    pub status: Status,
    transport: Option<Transport>,
    texture: Option<egui::TextureHandle>,
    pointer: Pointer,
    /// The guest's pointer as this computer's own, and the size step it was
    /// made for.
    native_pointer: Option<(u32, NativeCursor)>,
    /// The guest's pointer has changed since `native_pointer` was made.
    native_stale: bool,
    /// This computer could not make a pointer from the guest's picture.
    native_failed: bool,
    /// An invisible pointer, for when only the guest's own is to be seen.
    blank_pointer: Option<NativeCursor>,
    /// This computer's pointer currently has the console's look, and the
    /// frame being drawn wants it to.
    native_shown: bool,
    native_wanted: bool,
    /// The guest's pointer as a picture to paint, where this computer's
    /// pointer cannot be given its look.
    pointer_texture: Option<egui::TextureHandle>,
    /// Lock keys as the guest reports them, if it does.
    guest_leds: Option<Locks>,
    /// The guest has the keyboard.
    pub captured: bool,
    /// Keys go to the guest straight from the window, as they arrive.
    direct_keys: bool,
    /// Reading keys at the window did not work; the UI toolkit's are used.
    #[cfg_attr(not(windows), allow(dead_code))]
    direct_keys_unavailable: bool,
    /// Keys the screenshot tour wants typed once the guest has the keyboard.
    demo_keys: Option<Vec<(Key, bool)>>,
    #[cfg_attr(not(windows), allow(dead_code))]
    commands_tx: Sender<Command>,
    commands_rx: Receiver<Command>,
    pub full_window: bool,
    /// Connect at the next opportunity. Cleared when the session was ended
    /// on purpose, by the user or by Hyper-V (which allows one viewer per
    /// virtual machine and closes the session of the previous one): the
    /// console then waits to be asked instead of taking the screen back.
    auto_connect: bool,
    retry_at: Option<Instant>,
    failures: u32,
    last_state: Option<VmState>,
    last_pointer: Option<(u16, u16)>,
    buttons: Vec<MouseButton>,
    wheel: [f32; 2],
    mismatch_since: Option<Instant>,
    last_fix: Option<Instant>,
    /// Corrections made since the guest last agreed with this computer, and
    /// the state of this computer they were made for.
    lock_fixes: u32,
    lock_fixes_for: Option<Locks>,
    /// Modifier state last forwarded when keys come from the UI events.
    modifiers: egui::Modifiers,
    toolbar_rect: Rect,
    /// The space there is for the guest's screen, in pixels of this
    /// display, and the scale this display draws at, in percent. Unknown
    /// until the console has been drawn once.
    room: Option<([u16; 2], u16)>,
    /// Why the guest did not take the enhanced session it was asked for.
    /// Kept until there is a reason to ask again.
    refused: Option<String>,
    /// The screen the guest of the enhanced session was last asked for.
    asked_screen: Option<([u16; 2], u16)>,
    /// A different one the space now calls for, and since when.
    pending_screen: Option<(([u16; 2], u16), Instant)>,
    /// When an enhanced session last ended without anything going wrong.
    enhanced_ended: Option<Instant>,
    last_availability: EnhancedSession,
}

impl Default for ConsoleView {
    fn default() -> Self {
        let (commands_tx, commands_rx) = channel();
        Self {
            vm_id: String::new(),
            console: None,
            status: Status::Idle,
            transport: None,
            texture: None,
            pointer: Pointer::Default,
            native_pointer: None,
            native_stale: false,
            native_failed: false,
            blank_pointer: None,
            native_shown: false,
            native_wanted: false,
            pointer_texture: None,
            guest_leds: None,
            captured: false,
            direct_keys: false,
            direct_keys_unavailable: false,
            demo_keys: None,
            commands_tx,
            commands_rx,
            full_window: false,
            auto_connect: true,
            retry_at: None,
            failures: 0,
            last_state: None,
            last_pointer: None,
            buttons: Vec::new(),
            wheel: [0.0; 2],
            mismatch_since: None,
            last_fix: None,
            lock_fixes: 0,
            lock_fixes_for: None,
            modifiers: egui::Modifiers::NONE,
            toolbar_rect: Rect::NOTHING,
            room: None,
            refused: None,
            asked_screen: None,
            pending_screen: None,
            enhanced_ended: None,
            last_availability: EnhancedSession::Unknown,
        }
    }
}

impl ConsoleView {
    pub fn connected(&self) -> bool {
        self.status == Status::Connected && self.console.is_some()
    }

    /// The picture has arrived and can be drawn.
    pub fn has_picture(&self) -> bool {
        self.texture.is_some()
    }

    /// The screen of the virtual machine `id` as the console last drew it,
    /// if it is the one the console is showing.
    pub fn picture_of(&self, id: &str) -> Option<egui::TextureHandle> {
        if self.vm_id == id { self.texture.clone() } else { None }
    }

    /// Connect as soon as the virtual machine allows it.
    fn ask_to_connect(&mut self) {
        self.auto_connect = true;
        self.retry_at = None;
        self.failures = 0;
        // A fresh start is a reason to ask the guest again.
        self.refused = None;
    }

    /// The session that is open is an enhanced one.
    fn enhanced(&self) -> bool {
        self.transport == Some(Transport::Enhanced)
    }

    /// Ends the session, if there is one, and opens a new one at the next
    /// opportunity.
    fn restart(&mut self) {
        if self.console.is_some() {
            self.close(Status::Idle);
        }
        self.ask_to_connect();
    }

    fn send(&self, input: Input) {
        if let Some(console) = &self.console {
            console.send(input);
        }
    }

    /// How keys get to the guest, and whether any did: for telling where
    /// typing gets lost when it does not arrive.
    fn keys_tip(&self) -> Option<String> {
        #[cfg(windows)]
        if self.direct_keys {
            use console::keyboard::HookStatus;
            let sent = console::keyboard::keys_sent();
            let mut tip = t!(
                "The keyboard is in the virtual machine. Keys are read as they arrive at this window and sent on at once.\nKey presses sent to virtual machines since the program started: {sent}",
                sent = sent
            );
            tip.push('\n');
            tip.push_str(&match console::keyboard::hook_status() {
                HookStatus::Installed => t!(
                    "The shortcuts of Windows (Windows key, Alt+Tab…) are read for the virtual machine too. Read that way so far: {count}",
                    count = console::keyboard::keys_hooked()
                ),
                HookStatus::Refused => t!("Windows did not let this program read its own shortcuts (Windows key, Alt+Tab…): they stay with this computer.").to_owned(),
                HookStatus::Off => t!("The shortcuts of Windows (Windows key, Alt+Tab…) stay with this computer.").to_owned(),
            });
            return Some(tip);
        }
        self.captured.then(|| t!("The keyboard is in the virtual machine. Keys are forwarded as the interface reports them.").to_owned())
    }

    fn tap(&self, key: Key) {
        self.send(Input::Key { key, down: true });
        self.send(Input::Key { key, down: false });
    }

    fn release_keyboard(&mut self) {
        self.captured = false;
        self.stop_direct_keys();
        self.modifiers = egui::Modifiers::NONE;
        self.buttons.clear();
        self.send(Input::ReleaseAll);
    }

    fn stop_direct_keys(&mut self) {
        if self.direct_keys {
            #[cfg(windows)]
            console::keyboard::release();
            self.direct_keys = false;
        }
    }

    fn set_pointer(&mut self, pointer: Pointer) {
        self.pointer = pointer;
        // What was made from the previous pointer stays until its
        // replacement is on screen.
        self.native_stale = true;
        self.native_failed = false;
        self.pointer_texture = None;
    }

    /// Gives this computer's pointer the guest's look, or makes it
    /// invisible when there is no `shape`. `scale` is in display pixels per
    /// guest pixel. Returns `false` when that is not possible here, in which
    /// case the console has to paint the guest's pointer itself.
    fn show_native_pointer(&mut self, shape: Option<&PointerShape>, scale: f32) -> bool {
        if !cursor::available() {
            return false;
        }
        let shown = match shape {
            Some(shape) => {
                let step = cursor::step(scale);
                let current = !self.native_stale && self.native_pointer.as_ref().is_some_and(|(made_for, _)| *made_for == step);
                if !current && !self.native_failed {
                    match NativeCursor::new(&cursor::picture(shape, step)) {
                        Some(made) => {
                            // Shown before the one it replaces is destroyed,
                            // so that no other pointer flashes in between.
                            cursor::show(Some(&made));
                            self.native_pointer = Some((step, made));
                            self.native_stale = false;
                        }
                        None => self.native_failed = true,
                    }
                }
                if self.native_failed {
                    return false;
                }
                self.native_pointer.as_ref().map(|(_, cursor)| cursor)
            }
            None => {
                if self.blank_pointer.is_none() {
                    self.blank_pointer = NativeCursor::new(&cursor::Picture::blank());
                }
                self.blank_pointer.as_ref()
            }
        };
        let Some(shown) = shown else { return false };
        if !cursor::show(Some(shown)) {
            return false;
        }
        self.native_shown = true;
        self.native_wanted = true;
        true
    }

    /// Gives this computer's pointer back when the frame that was just drawn
    /// did not want the console's.
    fn pointer_frame_done(&mut self) {
        if self.native_shown && !self.native_wanted {
            cursor::show(None);
            self.native_shown = false;
        }
        self.native_wanted = false;
    }

    /// Ends the session and forgets everything about it except why it ended.
    fn close(&mut self, status: Status) {
        self.stop_direct_keys();
        self.console = None;
        self.status = status;
        self.transport = None;
        self.texture = None;
        self.set_pointer(Pointer::Default);
        self.guest_leds = None;
        self.demo_keys = None;
        self.captured = false;
        self.last_pointer = None;
        self.buttons.clear();
        self.mismatch_since = None;
        self.lock_fixes = 0;
        self.modifiers = egui::Modifiers::NONE;
        self.asked_screen = None;
        self.pending_screen = None;
    }
}

impl Drop for ConsoleView {
    fn drop(&mut self) {
        self.stop_direct_keys();
        if self.native_shown {
            cursor::show(None);
        }
    }
}

fn map_button(button: egui::PointerButton) -> MouseButton {
    match button {
        egui::PointerButton::Primary => MouseButton::Left,
        egui::PointerButton::Secondary => MouseButton::Right,
        egui::PointerButton::Middle => MouseButton::Middle,
        egui::PointerButton::Extra1 => MouseButton::Back,
        egui::PointerButton::Extra2 => MouseButton::Forward,
    }
}

/// The guest key for a key reported by the UI toolkit. Used when keys cannot
/// be captured at the source; the keypad cannot be told apart from the main
/// block this way.
fn ui_key(key: egui::Key) -> Option<Key> {
    use egui::Key as K;
    let code = match key {
        K::Escape => 0x01,
        K::Num1 | K::Exclamationmark => 0x02,
        K::Num2 => 0x03,
        K::Num3 => 0x04,
        K::Num4 => 0x05,
        K::Num5 => 0x06,
        K::Num6 => 0x07,
        K::Num7 => 0x08,
        K::Num8 => 0x09,
        K::Num9 => 0x0A,
        K::Num0 => 0x0B,
        K::Minus => 0x0C,
        K::Equals | K::Plus => 0x0D,
        K::Backspace => 0x0E,
        K::Tab => 0x0F,
        K::Q => 0x10,
        K::W => 0x11,
        K::E => 0x12,
        K::R => 0x13,
        K::T => 0x14,
        K::Y => 0x15,
        K::U => 0x16,
        K::I => 0x17,
        K::O => 0x18,
        K::P => 0x19,
        K::OpenBracket | K::OpenCurlyBracket => 0x1A,
        K::CloseBracket | K::CloseCurlyBracket => 0x1B,
        K::Enter => 0x1C,
        K::ControlLeft => 0x1D,
        K::A => 0x1E,
        K::S => 0x1F,
        K::D => 0x20,
        K::F => 0x21,
        K::G => 0x22,
        K::H => 0x23,
        K::J => 0x24,
        K::K => 0x25,
        K::L => 0x26,
        K::Semicolon | K::Colon => 0x27,
        K::Quote => 0x28,
        K::Backtick => 0x29,
        K::ShiftLeft => 0x2A,
        K::Backslash | K::Pipe => 0x2B,
        K::Z => 0x2C,
        K::X => 0x2D,
        K::C => 0x2E,
        K::V => 0x2F,
        K::B => 0x30,
        K::N => 0x31,
        K::M => 0x32,
        K::Comma => 0x33,
        K::Period => 0x34,
        K::Slash | K::Questionmark => 0x35,
        K::ShiftRight => 0x36,
        K::AltLeft => 0x38,
        K::Space => 0x39,
        K::CapsLock => 0x3A,
        K::F1 => 0x3B,
        K::F2 => 0x3C,
        K::F3 => 0x3D,
        K::F4 => 0x3E,
        K::F5 => 0x3F,
        K::F6 => 0x40,
        K::F7 => 0x41,
        K::F8 => 0x42,
        K::F9 => 0x43,
        K::F10 => 0x44,
        K::NumLock => 0x45,
        K::ScrollLock => 0x46,
        K::IntlBackslash => 0x56,
        K::F11 => 0x57,
        K::F12 => 0x58,
        K::ControlRight => return Some(Key::RIGHT_CTRL),
        K::AltRight => return Some(Key::RIGHT_ALT),
        K::Home => return Some(Key::ext(0x47)),
        K::ArrowUp => return Some(Key::ext(0x48)),
        K::PageUp => return Some(Key::ext(0x49)),
        K::ArrowLeft => return Some(Key::ext(0x4B)),
        K::ArrowRight => return Some(Key::ext(0x4D)),
        K::End => return Some(Key::ext(0x4F)),
        K::ArrowDown => return Some(Key::ext(0x50)),
        K::PageDown => return Some(Key::ext(0x51)),
        K::Insert => return Some(Key::ext(0x52)),
        K::Delete => return Some(Key::DELETE),
        K::SuperLeft => return Some(Key::ext(0x5B)),
        K::SuperRight => return Some(Key::ext(0x5C)),
        K::Menu => return Some(Key::ext(0x5D)),
        _ => return None,
    };
    Some(Key::new(code))
}

/// A lock key indicator. Returns whether it was clicked.
fn lock_chip(ui: &mut Ui, p: &Palette, label: &str, on: bool, mismatch: bool, tip: &str) -> bool {
    let (fill, text) = match (on, mismatch) {
        (_, true) => (p.warn, p.on_accent),
        (true, false) => (p.accent, p.on_accent),
        (false, false) => (p.card, p.text_dim),
    };
    ui.add(egui::Button::new(RichText::new(label).size(11.0).strong().color(text)).fill(fill).corner_radius(CornerRadius::same(4)))
        .on_hover_text(tip)
        .clicked()
}

impl App {
    /// Whether the shortcuts Windows keeps for itself go to the guest.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn grab_system_keys(&self) -> bool {
        self.settings.console.system_keys || self.console.full_window
    }

    /// Shows the console of a VM, connecting if it is not already.
    pub(super) fn show_console(&mut self, id: &str) {
        self.select(Selection::Vm(id.to_owned()));
        self.vm_view.tab = VmTab::Console;
        if self.console.vm_id == id && self.console.console.is_none() {
            self.console.ask_to_connect();
        }
    }

    pub(super) fn set_console_full_window(&mut self, on: bool) {
        if self.console.full_window == on {
            return;
        }
        self.console.full_window = on;
        // The screenshot tour keeps its window as it is.
        if self.options.screenshots.is_none() {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        }
    }

    /// Whether the whole window currently belongs to the console.
    pub(super) fn console_fills_window(&self) -> bool {
        self.console.full_window && matches!(&self.selection, Selection::Vm(id) if *id == self.console.vm_id && self.vm(id).is_some())
    }

    /// Whether the console should ask this virtual machine for an enhanced
    /// session now.
    fn console_wants_enhanced(&self, vm: &VmSummary) -> bool {
        self.settings.console.enhanced && vm.state == VmState::Running && vm.enhanced_session.worth_trying() && self.console.refused.is_none()
    }

    fn console_connect(&mut self, vm: &VmSummary) {
        let mut request = Request::Basic;
        if self.console_wants_enhanced(vm) {
            // The guest's screen is made to fit the space it will be shown
            // in, which is known once the console has been drawn.
            let Some((size, scale)) = self.console.room else {
                self.ctx.request_repaint_after(Duration::from_millis(50));
                return;
            };
            request = Request::Enhanced { size, scale };
            self.console.asked_screen = Some((size, scale));
        }
        let ctx = self.ctx.clone();
        let wake: console::Waker = std::sync::Arc::new(move || ctx.request_repaint());
        self.console.console = Some(self.backend.open_console(&self.console.vm_id, wake, request));
        self.console.status = Status::Connecting;
        self.console.retry_at = None;
    }

    /// Types into the connected guest as if from the keyboard: some text,
    /// then keys of the keypad. For the screenshot tour. The keys are put in
    /// this window's own message queue where that is how keys are read, so
    /// that they take the way of real ones; nothing outside the window is
    /// touched.
    pub(super) fn console_demo_input(&mut self, text: &str, keypad: &[u8]) {
        let (mut typed, _) = platform::text_to_keys(text, Layout::Us);
        for code in keypad {
            typed.push((Key::new(*code), true));
            typed.push((Key::new(*code), false));
        }
        self.console.demo_keys = Some(typed);
        self.console.captured = true;
    }

    /// To be called when a frame has been drawn.
    pub(super) fn console_frame_done(&mut self) {
        self.console.pointer_frame_done();
    }

    /// Keeps the console session in step with the selection, the state of
    /// the VM and the window. Runs every frame before anything is drawn.
    pub(super) fn console_housekeeping(&mut self) {
        let selected = match &self.selection {
            Selection::Vm(id) => self.vm(id).cloned(),
            Selection::Folder(_) => None,
        };
        let Some(vm) = selected else {
            if !self.console.vm_id.is_empty() {
                self.set_console_full_window(false);
                self.console = ConsoleView::default();
            }
            return;
        };
        if self.console.vm_id != vm.id {
            // One console at a time: it follows the selected VM.
            self.set_console_full_window(false);
            self.console = ConsoleView::default();
            self.console.vm_id = vm.id.clone();
        }
        let showing = self.vm_view.tab == VmTab::Console;
        if !showing {
            self.set_console_full_window(false);
        }

        // -- what the session reports ----------------------------------------
        while let Some(event) = self.console.console.as_ref().and_then(Console::poll) {
            match event {
                Event::Connected(transport) => {
                    let first = self.console.status != Status::Connected;
                    self.console.status = Status::Connected;
                    self.console.transport = Some(transport);
                    self.console.failures = 0;
                    if first && self.settings.console.sync_locks {
                        self.console.send(Input::SyncLocks(platform::host_locks()));
                    }
                }
                Event::Pointer(pointer) => self.console.set_pointer(pointer),
                Event::Leds(locks) => self.console.guest_leds = Some(locks),
                Event::Refused(reason) => {
                    self.toast(ToastKind::Info, t!("The virtual machine did not take the enhanced session, so the basic one is shown. {reason}", reason = reason));
                    self.console.refused = Some(reason);
                    self.console.asked_screen = None;
                }
                Event::Notice(text) => self.toast(ToastKind::Info, text),
                Event::Closed(outcome) => {
                    let (message, failed) = match outcome {
                        Ok(reason) => (reason, false),
                        Err(error) => (error, true),
                    };
                    if !failed && self.console.enhanced() {
                        self.console.enhanced_ended = Some(Instant::now());
                    }
                    if failed {
                        self.console.failures += 1;
                        self.console.retry_at = Some(Instant::now() + RETRY_AFTER_FAILURE);
                    }
                    if !failed || self.console.failures >= MAX_RETRIES {
                        self.console.auto_connect = false;
                    }
                    self.console.close(Status::Closed { message, failed });
                }
            }
        }

        // -- shortcuts caught where the keys are read ------------------------
        while let Ok(command) = self.console.commands_rx.try_recv() {
            match command {
                Command::Release => self.console.release_keyboard(),
                Command::ToggleFullWindow => {
                    let on = !self.console.full_window;
                    self.set_console_full_window(on);
                }
            }
        }

        // -- the enhanced session ---------------------------------------------
        if self.console.last_availability != vm.enhanced_session {
            self.console.last_availability = vm.enhanced_session;
            if vm.enhanced_session == EnhancedSession::Available {
                // The guest has come up: whatever it refused before, it may
                // take now, and a basic session that was only there to watch
                // it start makes way.
                self.console.refused = None;
                let basic = self.console.connected() && matches!(self.console.transport, Some(Transport::Stream | Transport::SharedMemory));
                if basic && showing && self.console_wants_enhanced(&vm) {
                    self.console.restart();
                }
            }
        }
        if let Some(ended) = self.console.enhanced_ended {
            if self.console.console.is_some() || ended.elapsed() > ENHANCED_GRACE {
                self.console.enhanced_ended = None;
            } else if vm.enhanced_session == EnhancedSession::Unavailable && vm.state == VmState::Running {
                // The guest shut its session because it is going down (a
                // restart, most likely): the basic session shows what it
                // does next. Had another viewer taken the screen, the guest
                // would still be offering sessions, and the console would
                // wait to be asked rather than take the screen back.
                self.console.enhanced_ended = None;
                self.console.ask_to_connect();
            } else {
                self.ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
        if self.console.enhanced() && showing && let Some(room) = self.console.room {
            if self.console.asked_screen == Some(room) {
                self.console.pending_screen = None;
            } else {
                match self.console.pending_screen {
                    Some((pending, since)) if pending == room && since.elapsed() >= RESIZE_SETTLE => {
                        let ([width, height], scale) = room;
                        self.console.send(Input::Resize { width, height, scale });
                        self.console.asked_screen = Some(room);
                        self.console.pending_screen = None;
                    }
                    Some((pending, since)) if pending == room => self.ctx.request_repaint_after(RESIZE_SETTLE.saturating_sub(since.elapsed())),
                    _ => {
                        self.console.pending_screen = Some((room, Instant::now()));
                        self.ctx.request_repaint_after(RESIZE_SETTLE);
                    }
                }
            }
        }

        // -- connecting --------------------------------------------------------
        if self.console.last_state != Some(vm.state) {
            // A machine that was started, resumed or reset is worth another try.
            self.console.last_state = Some(vm.state);
            if self.console.console.is_none() {
                self.console.ask_to_connect();
            }
        }
        if !vm.state.is_active() {
            // Nothing to show; start afresh when the VM runs again.
            if self.console.console.is_some() || self.console.status != Status::Idle {
                self.console.close(Status::Idle);
            }
            self.console.ask_to_connect();
        } else if showing && self.console.console.is_none() && self.console.auto_connect && matches!(vm.state, VmState::Running | VmState::Paused) {
            match self.console.retry_at {
                Some(at) if Instant::now() < at => self.ctx.request_repaint_after(at - Instant::now()),
                _ => self.console_connect(&vm),
            }
        }

        // -- lock keys ---------------------------------------------------------
        if self.console.connected() && self.settings.console.sync_locks {
            let host = platform::host_locks();
            if self.console.lock_fixes_for != Some(host) {
                // A lock key pressed here is a fresh reason to try.
                self.console.lock_fixes_for = Some(host);
                self.console.lock_fixes = 0;
            }
            match self.console.guest_leds {
                // A guest whose report never comes round is left alone after
                // a few tries: pressing its lock keys for ever would only
                // get in the way of typing. The indicators keep warning.
                Some(guest) if guest != host && self.console.lock_fixes < MAX_LOCK_FIXES => {
                    let since = *self.console.mismatch_since.get_or_insert_with(Instant::now);
                    let rested = self.console.last_fix.is_none_or(|at| at.elapsed() >= LOCK_FIX_INTERVAL);
                    if since.elapsed() >= LOCK_SETTLE && rested {
                        for key in keys::lock_fix(host, guest) {
                            self.console.tap(key);
                        }
                        self.console.last_fix = Some(Instant::now());
                        self.console.mismatch_since = None;
                        self.console.lock_fixes += 1;
                    }
                    self.ctx.request_repaint_after(Duration::from_millis(150));
                }
                Some(guest) if guest != host => self.console.mismatch_since = None,
                _ => {
                    self.console.mismatch_since = None;
                    self.console.lock_fixes = 0;
                }
            }
        }

        // -- keyboard ----------------------------------------------------------
        // The screenshot tour types into its own window whether or not
        // somebody has clicked on it.
        let touring = self.options.screenshots.is_some();
        let focused = touring || self.ctx.input(|i| i.viewport().focused.unwrap_or(i.focused));
        let wanted = self.console.captured && self.console.connected() && showing && focused && self.dialog.is_none();
        if !wanted && self.console.captured && (!self.console.connected() || !showing) {
            self.console.release_keyboard();
        }
        #[cfg(windows)]
        {
            if wanted && !self.console.direct_keys && !self.console.direct_keys_unavailable {
                if let Some(session) = &self.console.console {
                    let ctx = self.ctx.clone();
                    let wake: console::Waker = std::sync::Arc::new(move || ctx.request_repaint());
                    let direct = console::keyboard::capture(session.sink(), self.console.commands_tx.clone(), wake);
                    self.console.direct_keys = direct;
                    self.console.direct_keys_unavailable = !direct;
                    // Lock keys may have changed while the keyboard was elsewhere.
                    if direct && self.settings.console.sync_locks && self.console.guest_leds.is_none() {
                        session.send(Input::SyncLocks(platform::host_locks()));
                    }
                }
            } else if !wanted && self.console.direct_keys {
                self.console.stop_direct_keys();
                self.console.send(Input::ReleaseAll);
            }
            if self.console.direct_keys {
                // The tour leaves the keyboard of whoever is using the
                // computer alone: no system-wide hook for it.
                console::keyboard::set_system_keys(self.grab_system_keys() && !touring);
            }
        }
        if wanted && let Some(typed) = self.console.demo_keys.take() {
            #[cfg(windows)]
            if self.console.direct_keys {
                console::keyboard::post_keys(&typed);
                return;
            }
            self.console.send(Input::Type(typed));
        }
    }

    // -- drawing ---------------------------------------------------------------

    pub(super) fn tab_console(&mut self, ui: &mut Ui, vm: &VmSummary, busy: bool) {
        let p = self.palette;
        let toolbar = ui.horizontal(|ui| self.console_toolbar(ui, vm)).response.rect;
        self.console.toolbar_rect = toolbar;
        ui.add_space(6.0);
        let (area, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let screen = if p.dark { Color32::from_rgb(0x0b, 0x0c, 0x10) } else { Color32::from_rgb(0x1a, 0x1d, 0x24) };
        ui.painter().rect_filled(area, CornerRadius::same(6), screen);
        self.console_screen(ui, vm, busy, area.shrink(1.0));
    }

    /// The console taking the whole window.
    pub(super) fn console_window_ui(&mut self, ui: &mut Ui) {
        let Selection::Vm(id) = self.selection.clone() else { return };
        let Some(vm) = self.vm(&id).cloned() else { return };
        let p = self.palette;
        let busy = self.vm_busy(&id);
        let strip = egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(folders::leaf(&vm.name)).strong());
                ui.add_space(6.0);
                self.console_toolbar(ui, &vm);
            });
        });
        self.console.toolbar_rect = strip.response.rect;
        let (area, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        ui.painter().rect_filled(area, CornerRadius::ZERO, Color32::BLACK);
        self.console_screen(ui, &vm, busy, area);
    }

    fn console_toolbar(&mut self, ui: &mut Ui, vm: &VmSummary) {
        let p = self.palette;
        let connected = self.console.connected();

        let (dot, text) = match &self.console.status {
            Status::Connected => (p.running, t!("Connected").to_owned()),
            Status::Connecting => (p.busy, t!("Connecting…").to_owned()),
            Status::Closed { failed: true, .. } => (p.danger, t!("Not connected").to_owned()),
            Status::Closed { .. } | Status::Idle => (p.off, if vm.state.is_active() { t!("Disconnected").to_owned() } else { vm.state.label().to_owned() }),
        };
        let transport = self.console.transport;
        let captured = self.console.captured;
        let keys_tip = self.console.keys_tip();
        let status = move |ui: &mut Ui| {
            ui.label(RichText::new("●").size(11.0).color(dot));
            let state = ui.label(RichText::new(text).strong());
            if connected {
                let (how, tip) = match transport {
                    Some(Transport::Enhanced) => (t!("enhanced session"), t!("The virtual machine's own remote desktop service shows its screen, and shares its clipboard with this computer: what is copied on one side can be pasted on the other, files included.")),
                    Some(Transport::SharedMemory) => (t!("shared memory"), t!("The picture is read straight from the frame buffer Hyper-V shares with this computer: nothing is encoded or sent over a connection.")),
                    Some(Transport::Simulated) => (t!("simulated guest"), t!("A pretend virtual machine, for trying the console without Hyper-V.")),
                    _ => (t!("direct stream"), t!("Screen updates arrive over the console connection to Hyper-V on this computer.")),
                };
                // The hint about the keyboard matters more than how the
                // picture travels, which stays one hover away.
                if ui.available_width() >= 330.0 {
                    ui.label(RichText::new(how).size(12.0).color(p.text_dim)).on_hover_text(tip);
                } else {
                    state.on_hover_text(t!("Picture: {how}.\n{tip}", how = how, tip = tip));
                }
                let (hint, color) = if captured {
                    (t!("Ctrl+Alt+← releases the keyboard"), p.accent)
                } else {
                    (t!("Click the screen to type in the VM"), p.text_dim)
                };
                let hint = ui.add(egui::Label::new(RichText::new(hint).size(12.0).color(color)).truncate());
                if let Some(tip) = &keys_tip {
                    hint.on_hover_text(tip);
                }
            }
        };

        // Right-to-left: the first widget added is the right-most one. The
        // status comes last and gets whatever room the buttons leave.
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let active = vm.state.is_active();
            if self.console.console.is_some() {
                if ui.button(widgets::icon_text(icons::PLUGS, t!("Disconnect"))).clicked() {
                    self.console.auto_connect = false;
                    self.console.close(Status::Closed { message: String::new(), failed: false });
                }
            } else if ui.add_enabled(active, egui::Button::new(widgets::icon_text(icons::PLUGS_CONNECTED, t!("Connect")))).clicked() {
                self.console.ask_to_connect();
            }

            let full = self.console.full_window;
            let (icon, tip) = if full {
                (icons::CORNERS_IN, t!("Leave full screen (Ctrl+Alt+Enter)"))
            } else {
                (icons::CORNERS_OUT, t!("Full screen (Ctrl+Alt+Enter)"))
            };
            if ui.button(RichText::new(icon).size(16.0)).on_hover_text(tip).clicked() {
                self.set_console_full_window(!full);
            }

            self.console_enhanced_toggle(ui, vm);

            let settings = &mut self.settings.console;
            let before = settings.clone();
            ui.toggle_value(&mut settings.fit, RichText::new(icons::ARROWS_OUT).size(16.0)).on_hover_text(
                t!("Scale the screen to the space available.\nWhen off, one pixel of the virtual machine is one pixel of this display."),
            );
            let mut grab = settings.system_keys || full;
            ui.add_enabled(!full, egui::Button::selectable(grab, RichText::new(icons::WINDOWS_LOGO).size(16.0)))
                .on_hover_text(t!("While the virtual machine has the keyboard, the Windows key, Alt+Tab, Alt+Esc, Ctrl+Esc and Print Screen go to it instead of this computer.\nCtrl+Alt+← gives the keyboard back. Always on in full screen.\n\nThrough remote control software these keys only get here if that software passes them on; the keyboard menu on the right sends them in any case."))
                .on_disabled_hover_text(t!("System shortcuts always go to the virtual machine in full screen."))
                .clicked()
                .then(|| grab = !grab);
            if !full {
                settings.system_keys = grab;
            }
            ui.toggle_value(&mut settings.hide_host_pointer, RichText::new(icons::CURSOR).size(16.0)).on_hover_text(
                t!("Never show this computer's arrow over the virtual machine's screen.\nTurn this on when two pointers are visible: the virtual machine is drawing its own without saying so."),
            );
            if *settings != before {
                self.cmds.push(Cmd::SaveSettings);
            }

            ui.separator();

            // Lock keys: this computer's state, which the guest follows.
            let host = platform::host_locks();
            let guest = self.console.guest_leds;
            let sync = self.settings.console.sync_locks;
            let describe = |name: &str, on: bool, guest_on: Option<bool>| {
                let mut tip = if on { t!("{name} is on on this computer.", name = name) } else { t!("{name} is off on this computer.", name = name) };
                match guest_on {
                    Some(g) if g != on => tip.push_str(if g { t!("\nThe virtual machine reports it on.") } else { t!("\nThe virtual machine reports it off.") }),
                    Some(_) => tip.push_str(t!("\nThe virtual machine agrees.")),
                    None => tip.push_str(t!("\nThe virtual machine does not report its own state.")),
                }
                if guest_on.is_none() || !sync {
                    tip.push_str(&t!("\n\nClick to press {name} in the virtual machine only, in case the two got out of step.", name = name));
                }
                tip
            };
            // With a guest that reports its state and follows this computer,
            // a press in the guest alone would be undone at once.
            let follows = sync && guest.is_some();
            ui.add_enabled_ui(connected, |ui| {
                let caps_guest = guest.map(|g| g.caps);
                if lock_chip(ui, &p, "CAPS", host.caps, caps_guest.is_some_and(|g| g != host.caps), &describe(t!("Caps Lock"), host.caps, caps_guest)) && !follows {
                    self.console.tap(Key::CAPS_LOCK);
                }
                let num_guest = guest.map(|g| g.num);
                if lock_chip(ui, &p, "NUM", host.num, num_guest.is_some_and(|g| g != host.num), &describe(t!("Num Lock"), host.num, num_guest)) && !follows {
                    self.console.tap(Key::NUM_LOCK);
                }
            });
            let mut follow = sync;
            ui.toggle_value(&mut follow, RichText::new(icons::NUMPAD).size(16.0)).on_hover_text(
                t!("Keep the virtual machine's Num Lock, Caps Lock and Scroll Lock in step with this computer's,\nso that the keypad types digits there whenever it does here."),
            );
            if follow != sync {
                self.settings.console.sync_locks = follow;
                self.cmds.push(Cmd::SaveSettings);
                if follow && connected {
                    self.console.send(Input::SyncLocks(host));
                }
            }

            ui.separator();

            ui.add_enabled_ui(connected, |ui| {
                if ui
                    .button(RichText::new(icons::CLIPBOARD_TEXT).size(16.0))
                    .on_hover_text(t!("Type the text on the clipboard into the virtual machine, key by key.\nWorks where nothing is shared with the guest: at a sign-in screen, in a boot menu, in the basic session. Uses this computer's keyboard layout, so the virtual machine should use the same one.\nFor Ctrl+V to paste what was copied on this computer, turn on the enhanced session."))
                    .clicked()
                {
                    self.console_type_clipboard();
                }
                // Shortcuts that may never get here from the keyboard: this
                // computer, or the software used to reach it, keeps them.
                let mut chord: Option<Vec<Key>> = None;
                ui.menu_button(RichText::new(icons::CARET_DOWN).size(13.0), |ui| {
                    ui.set_min_width(230.0);
                    let entries: [(&str, &[Key]); 8] = [
                        (t!("Windows key"), &[Key::LEFT_WIN]),
                        ("Alt+Tab", &[Key::LEFT_ALT, Key::TAB]),
                        ("Alt+F4", &[Key::LEFT_ALT, Key::F4]),
                        ("Ctrl+Esc", &[Key::LEFT_CTRL, Key::ESC]),
                        ("Ctrl+Shift+Esc", &[Key::LEFT_CTRL, Key::LEFT_SHIFT, Key::ESC]),
                        ("Win+R", &[Key::LEFT_WIN, Key::new(0x13)]),
                        ("Win+L", &[Key::LEFT_WIN, Key::new(0x26)]),
                        (t!("Print Screen"), &[Key::PRINT_SCREEN]),
                    ];
                    for (label, keys) in entries {
                        if ui.button(label).clicked() {
                            chord = Some(keys.to_vec());
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text(t!("Send a shortcut to the virtual machine"));
                if ui
                    .button(widgets::icon_text(icons::KEYBOARD, "Ctrl+Alt+Del"))
                    .on_hover_text(t!("Send Ctrl+Alt+Del to the virtual machine (Ctrl+Alt+End on the keyboard)."))
                    .clicked()
                {
                    chord = Some(vec![Key::LEFT_CTRL, Key::LEFT_ALT, Key::DELETE]);
                }
                if let Some(chord) = chord {
                    self.console.send(Input::Type(console::keys::chord(&chord)));
                }
            });

            ui.with_layout(egui::Layout::left_to_right(Align::Center), status);
        });
    }

    /// The switch between Hyper-V's two kinds of session, with what the
    /// guest currently makes of the enhanced one.
    fn console_enhanced_toggle(&mut self, ui: &mut Ui, vm: &VmSummary) {
        let p = self.palette;
        let on = self.settings.console.enhanced;
        let connected = self.console.connected();
        let mut tip = String::from(
            t!("Enhanced session: the virtual machine's own remote desktop service shows its screen.\nThe clipboard is then shared with this computer (copy on one side, Ctrl+V on the other; text, pictures and files), and the guest's screen takes the size of this window.\nNothing is installed in a Windows guest for it: it offers the session once it has started (not the Home editions). Linux guests need xrdp set up for Hyper-V, and may still not take it from this console."),
        );
        // On, but the session that is open is not one.
        let mut held_back = false;
        if on {
            let state = if self.console.enhanced() {
                t!("This session is an enhanced one.")
            } else if let Some(reason) = &self.console.refused {
                held_back = connected;
                tip.push_str(&t!("\n\nThis virtual machine did not take it: {reason}", reason = reason));
                t!("The basic session is shown instead. Disconnect and connect to ask again.")
            } else {
                match vm.enhanced_session {
                    EnhancedSession::NotAllowed => {
                        held_back = connected;
                        t!("Enhanced sessions are turned off for this computer (Host settings), so the basic session is shown.")
                    }
                    EnhancedSession::Unavailable if vm.state.is_active() => {
                        held_back = connected;
                        t!("This virtual machine does not offer one right now, so the basic session is shown. The console moves to the enhanced session by itself when it does.")
                    }
                    _ => t!("Used as soon as the virtual machine offers it."),
                }
            };
            tip.push_str("\n\n");
            tip.push_str(state);
        } else {
            tip.push_str(t!("\n\nOff: the basic session is used, which is there from the first instant of the boot and has the shortest path between a key press and the picture."));
        }
        let icon = RichText::new(icons::SWAP).size(16.0);
        let icon = if held_back { icon.color(p.warn) } else { icon };
        if ui.add(egui::Button::selectable(on, icon)).on_hover_text(tip).clicked() {
            self.settings.console.enhanced = !on;
            self.cmds.push(Cmd::SaveSettings);
            // The other kind of session is a different connection.
            if self.console.console.is_some() {
                self.console.restart();
            } else {
                self.console.refused = None;
            }
        }
    }

    fn console_type_clipboard(&mut self) {
        let simulated = self.console.transport == Some(Transport::Simulated);
        let text = match platform::clipboard_text() {
            Some(text) => text,
            // The demo has to work where there is no clipboard to read.
            None if simulated => "Hello from the clipboard! 0123456789".to_owned(),
            None => {
                self.toast(ToastKind::Info, t!("There is no text on the clipboard."));
                return;
            }
        };
        if text.chars().count() > MAX_TYPED_CHARS {
            self.toast(ToastKind::Error, t!("The clipboard holds more than {limit} characters, which is too much to type.", limit = MAX_TYPED_CHARS));
            return;
        }
        let layout = if simulated { Layout::Us } else { Layout::Host };
        let (typed, skipped) = platform::text_to_keys(&text, layout);
        if typed.is_empty() {
            self.toast(ToastKind::Error, t!("None of the clipboard's characters can be typed with this keyboard layout."));
            return;
        }
        self.console.send(Input::Type(typed));
        if skipped > 0 {
            self.toast(ToastKind::Info, t!("{skipped} characters have no key in this keyboard layout and were left out.", skipped = skipped));
        }
    }

    /// A message in the middle of the screen area, with optional actions.
    fn console_notice(&mut self, ui: &mut Ui, area: Rect, icon: &str, title: &str, detail: &str, add: impl FnOnce(&mut Self, &mut Ui)) {
        let dim = Color32::from_rgb(0x8a, 0x92, 0xa3);
        let width = area.width().min(560.0);
        let rect = Rect::from_center_size(area.center(), vec2(width, 220.0f32.min(area.height())));
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(20.0);
                ui.label(RichText::new(icon).size(40.0).color(dim));
                ui.add_space(6.0);
                ui.label(RichText::new(title).size(16.0).color(Color32::from_rgb(0xd6, 0xda, 0xe2)));
                if !detail.is_empty() {
                    ui.add_space(2.0);
                    ui.label(RichText::new(detail).size(12.5).color(dim));
                }
                ui.add_space(10.0);
                add(self, ui);
            });
        });
    }

    fn console_screen(&mut self, ui: &mut Ui, vm: &VmSummary, busy: bool, area: Rect) {
        let p = self.palette;
        let display_scale = ui.ctx().pixels_per_point();
        self.console.room = Some((console::screen_for([(area.width() * display_scale).floor(), (area.height() * display_scale).floor()]), console::scale_for(display_scale)));

        if !vm.state.is_active() {
            let (icon, title) = match vm.state {
                VmState::Saved => (icons::FLOPPY_DISK, t!("The virtual machine's state is saved")),
                VmState::Off => (icons::POWER, t!("The virtual machine is turned off")),
                _ => (icons::HOURGLASS_MEDIUM, vm.state.label()),
            };
            let (id, name) = (vm.id.clone(), vm.name.clone());
            let can_start = vm.state.can_start();
            self.console_notice(ui, area, icon, title, t!("The console connects by itself once it is running."), |app, ui| {
                if can_start && ui.add_enabled(!busy, widgets::primary(&p, widgets::icon_text(icons::PLAY, t!("Start")))).clicked() {
                    app.cmds.push(Cmd::Run(Action::Start { id, name }));
                }
            });
            return;
        }

        // -- the picture -------------------------------------------------------
        if let Some(session) = &self.console.console {
            let (patches, stale) = session.display.take();
            for patch in patches {
                match patch {
                    Patch::Full(image) => match &mut self.console.texture {
                        Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                        None => self.console.texture = Some(self.ctx.load_texture("console", image, egui::TextureOptions::LINEAR)),
                    },
                    Patch::Part { pos, image } => {
                        if let Some(texture) = &mut self.console.texture {
                            let [width, height] = image.resolution();
                            let [texture_width, texture_height] = texture.resolution();
                            // A part from before a resolution change no longer fits.
                            if pos[0] + width <= texture_width && pos[1] + height <= texture_height {
                                texture.set_partial(pos, image, egui::TextureOptions::LINEAR);
                            }
                        }
                    }
                }
            }
            if stale {
                session.send(Input::Refresh);
            }
        }

        let Some(texture) = self.console.texture.clone().filter(|_| self.console.connected()) else {
            match self.console.status.clone() {
                Status::Closed { message, failed } => {
                    let (icon, title) = if failed {
                        (icons::WARNING_CIRCLE, t!("The console could not connect"))
                    } else {
                        (icons::PLUGS, t!("Disconnected from the console"))
                    };
                    let detail = match (failed, self.console.auto_connect) {
                        (true, true) => t!("{message}\nTrying again…", message = message),
                        (true, false) => message,
                        // Hyper-V's own wording for an ordinary goodbye adds nothing.
                        (false, _) if message.is_empty() || message.contains("initiated disconnect") => String::new(),
                        (false, _) => t!("Hyper-V closed the session: {message}", message = message),
                    };
                    let real = self.backend.label() == "Hyper-V";
                    let (id, name) = (vm.id.clone(), vm.name.clone());
                    self.console_notice(ui, area, icon, title, &detail, |app, ui| {
                        ui.horizontal(|ui| {
                            // Centre the buttons under the text.
                            let buttons = if real && failed { 330.0 } else { 100.0 };
                            ui.add_space(((ui.available_width() - buttons) / 2.0).max(0.0));
                            if ui.add(widgets::primary(&p, widgets::icon_text(icons::ARROW_CLOCKWISE, t!("Connect")))).clicked() {
                                app.console.ask_to_connect();
                            }
                            if real && failed && ui.button(widgets::icon_text(icons::APP_WINDOW, t!("Open Virtual Machine Connection"))).clicked() {
                                app.cmds.push(Cmd::Run(Action::Connect { id, name }));
                            }
                        });
                    });
                }
                _ => {
                    self.console_notice(ui, area, icons::MONITOR, t!("Connecting to the console…"), "", |_, ui| {
                        ui.spinner();
                    });
                }
            }
            return;
        };

        let [guest_width, guest_height] = texture.resolution();
        if guest_width == 0 || guest_height == 0 {
            return;
        }
        let pixels_per_point = ui.ctx().pixels_per_point();
        let fit = (area.width() / guest_width as f32).min(area.height() / guest_height as f32);
        let scale = if self.settings.console.fit { fit } else { fit.min(1.0 / pixels_per_point) };
        let drawn = vec2(guest_width as f32 * scale, guest_height as f32 * scale);
        // On whole display pixels, so that an unscaled picture stays sharp.
        let snap = |value: f32| (value * pixels_per_point).round() / pixels_per_point;
        let origin = pos2(snap(area.center().x - drawn.x / 2.0), snap(area.center().y - drawn.y / 2.0));
        let picture = Rect::from_min_size(origin, drawn);
        let painter = ui.painter_at(area);
        painter.image(texture.id(), picture, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);

        // -- mouse ---------------------------------------------------------------
        let id = ui.make_persistent_id("console-screen");
        let response = ui.interact(area, id, Sense::click_and_drag());
        let hovered = response.hovered() || response.contains_pointer();
        let to_guest = |pos: egui::Pos2| console::to_guest([pos.x, pos.y], [picture.min.x, picture.min.y], [drawn.x, drawn.y], [guest_width, guest_height]);
        let (events, modifiers) = ui.input(|i| (i.events.clone(), i.modifiers));
        let mut moved = None;
        let mut pressed_outside = false;
        for event in &events {
            match event {
                egui::Event::PointerMoved(pos) => moved = Some(*pos),
                egui::Event::PointerButton { pos, button, pressed, .. } => {
                    let button = map_button(*button);
                    let (x, y) = to_guest(*pos);
                    if *pressed {
                        if hovered && area.contains(*pos) {
                            self.console.captured = true;
                            self.console.buttons.retain(|held| *held != button);
                            self.console.buttons.push(button);
                            self.console.last_pointer = Some((x, y));
                            self.console.send(Input::MouseButton { button, down: true, x, y });
                        } else if !self.console.toolbar_rect.contains(*pos) {
                            pressed_outside = true;
                        }
                    } else if self.console.buttons.contains(&button) {
                        self.console.buttons.retain(|held| *held != button);
                        self.console.send(Input::MouseButton { button, down: false, x, y });
                    }
                }
                egui::Event::MouseWheel { unit, delta, .. } if hovered => {
                    // 120 units are one notch of the wheel.
                    let per_unit = match unit {
                        egui::MouseWheelUnit::Line => 120.0,
                        egui::MouseWheelUnit::Page => 360.0,
                        egui::MouseWheelUnit::Point => 120.0 / 40.0,
                    };
                    self.console.wheel[0] += delta.x * per_unit;
                    self.console.wheel[1] += delta.y * per_unit;
                }
                _ => {}
            }
        }
        if pressed_outside && self.console.captured {
            self.console.release_keyboard();
        }
        if let Some(pos) = moved
            && (hovered || !self.console.buttons.is_empty())
        {
            let position = to_guest(pos);
            if self.console.last_pointer != Some(position) {
                self.console.last_pointer = Some(position);
                self.console.send(Input::MouseMove { x: position.0, y: position.1 });
            }
        }
        let (x, y) = self.console.last_pointer.unwrap_or_default();
        let horizontal = console::wheel_units(&mut self.console.wheel[0]);
        if horizontal != 0 {
            self.console.send(Input::Wheel { units: horizontal, horizontal: true, x, y });
        }
        let vertical = console::wheel_units(&mut self.console.wheel[1]);
        if vertical != 0 {
            self.console.send(Input::Wheel { units: vertical, horizontal: false, x, y });
        }

        // -- pointer shape -------------------------------------------------------
        // One pointer, never two: this computer's takes the guest's look, or
        // disappears when the guest draws its own into its screen.
        if hovered && let Some(pos) = ui.input(|i| i.pointer.latest_pos()).filter(|pos| picture.contains(*pos)) {
            let look = match &self.console.pointer {
                Pointer::Image(shape) => Some(Some(shape.clone())),
                Pointer::Hidden => Some(None),
                Pointer::Default if self.settings.console.hide_host_pointer => Some(None),
                // The guest asks for the ordinary arrow.
                Pointer::Default => None,
            };
            if let Some(shape) = look
                && !self.console.show_native_pointer(shape.as_deref(), scale * pixels_per_point)
            {
                // This computer's pointer cannot be restyled here: it is
                // hidden and the guest's is painted in its place.
                ui.ctx().set_cursor_icon(egui::CursorIcon::None);
                if let Some(shape) = shape {
                    let texture = self.console.pointer_texture.get_or_insert_with(|| {
                        let image = egui::ColorImage::from_rgba_unmultiplied(shape.size, &shape.rgba);
                        ui.ctx().load_texture("console-pointer", image, egui::TextureOptions::LINEAR)
                    });
                    let size = texture.resolution_vec2() * scale;
                    let corner = pos - vec2(f32::from(shape.hotspot[0]), f32::from(shape.hotspot[1])) * scale;
                    painter.image(texture.id(), Rect::from_min_size(corner, size), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
            }
        }

        // -- keyboard ------------------------------------------------------------
        if self.console.captured {
            // Nothing else in the window should react to what is typed.
            ui.memory_mut(|memory| {
                memory.request_focus(id);
                memory.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true });
            });
            painter.rect_stroke(picture, CornerRadius::ZERO, egui::Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
            // Where keys cannot be read at the window, the ones the UI
            // toolkit reports are forwarded; never what is typed in a dialog.
            let from_ui = cfg!(not(windows)) || self.console.direct_keys_unavailable;
            if from_ui && !self.console.direct_keys && self.dialog.is_none() {
                self.console_keys_from_ui(&events, modifiers);
            }
        } else {
            ui.memory_mut(|memory| memory.surrender_focus(id));
        }
    }

    /// Forwards keys as the UI toolkit reports them. This is the path for
    /// systems where keys cannot be read from the window itself (the demo
    /// outside Windows) and the fallback when that fails.
    fn console_keys_from_ui(&mut self, events: &[egui::Event], modifiers: egui::Modifiers) {
        for event in events {
            let egui::Event::Key { key, physical_key, pressed, .. } = event else { continue };
            let key = physical_key.unwrap_or(*key);
            if *pressed && modifiers.ctrl && modifiers.alt {
                match key {
                    egui::Key::ArrowLeft => {
                        self.console.release_keyboard();
                        return;
                    }
                    egui::Key::Enter => {
                        let on = !self.console.full_window;
                        self.set_console_full_window(on);
                        continue;
                    }
                    _ => {}
                }
            }
            let ctrl_alt_end = key == egui::Key::End && modifiers.ctrl && modifiers.alt;
            let guest_key = if ctrl_alt_end { Some(Key::DELETE) } else { ui_key(key) };
            if let Some(guest_key) = guest_key {
                self.console.send(Input::Key { key: guest_key, down: *pressed });
            }
        }
        // Toolkits that do not report modifier keys as keys still report
        // their state.
        let reported_as_keys = events.iter().any(|event| {
            matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::ShiftLeft | egui::Key::ShiftRight | egui::Key::ControlLeft | egui::Key::ControlRight | egui::Key::AltLeft | egui::Key::AltRight,
                    ..
                }
            )
        });
        if !reported_as_keys {
            let before = self.console.modifiers;
            for (now, was, key) in [
                (modifiers.shift, before.shift, Key::LEFT_SHIFT),
                (modifiers.ctrl, before.ctrl, Key::LEFT_CTRL),
                (modifiers.alt, before.alt, Key::LEFT_ALT),
            ] {
                if now != was {
                    self.console.send(Input::Key { key, down: now });
                }
            }
        }
        self.console.modifiers = modifiers;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_keys_map_to_scancodes() {
        assert_eq!(ui_key(egui::Key::A), Some(Key::new(0x1E)));
        assert_eq!(ui_key(egui::Key::Enter), Some(Key::ENTER));
        assert_eq!(ui_key(egui::Key::ArrowLeft), Some(Key::ext(0x4B)));
        assert_eq!(ui_key(egui::Key::Delete), Some(Key::DELETE));
        assert_eq!(ui_key(egui::Key::NumLock), Some(Key::NUM_LOCK));
        assert_eq!(ui_key(egui::Key::ControlRight), Some(Key::RIGHT_CTRL));
        assert_eq!(ui_key(egui::Key::Copy), None);
        // Every letter and digit has a key, and no two share one.
        let mut seen = std::collections::HashSet::new();
        for key in egui::Key::ALL {
            let name = key.name();
            if name.len() == 1 && name.chars().all(|ch| ch.is_ascii_alphanumeric()) {
                let mapped = ui_key(*key).unwrap_or_else(|| panic!("{name} has no scancode"));
                assert!(seen.insert(mapped), "{name} shares its scancode");
            }
        }
        assert_eq!(seen.len(), 36);
    }

    #[test]
    fn mouse_buttons_map_one_to_one() {
        assert_eq!(map_button(egui::PointerButton::Primary), MouseButton::Left);
        assert_eq!(map_button(egui::PointerButton::Secondary), MouseButton::Right);
        assert_eq!(map_button(egui::PointerButton::Middle), MouseButton::Middle);
        assert_eq!(map_button(egui::PointerButton::Extra1), MouseButton::Back);
        assert_eq!(map_button(egui::PointerButton::Extra2), MouseButton::Forward);
    }

    #[test]
    fn a_closed_view_keeps_only_its_reason() {
        let mut view = ConsoleView::default();
        view.vm_id = "vm".into();
        view.captured = true;
        view.console = Some(Console::failed("gone"));
        view.guest_leds = Some(Locks::default());
        view.close(Status::Closed { message: "gone".into(), failed: true });
        assert!(view.console.is_none() && !view.captured && view.guest_leds.is_none());
        assert!(!view.connected() && !view.has_picture());
        assert_eq!(view.vm_id, "vm");
        assert_eq!(ConsoleSettings::default(), serde_json::from_str("{}").unwrap());
        assert!(!ConsoleSettings::default().enhanced, "the basic session unless asked otherwise");
    }

    #[test]
    fn a_refusal_lasts_until_there_is_a_reason_to_ask_again() {
        let mut view = ConsoleView::default();
        view.console = Some(Console::failed("gone"));
        view.transport = Some(Transport::Stream);
        view.refused = Some("no answer".into());
        view.asked_screen = Some(([1280, 720], 100));
        // The session ending does not make the guest any more willing.
        view.close(Status::Closed { message: "gone".into(), failed: true });
        assert!(view.refused.is_some() && view.asked_screen.is_none());
        // Being asked to connect does.
        view.ask_to_connect();
        assert!(view.refused.is_none());
        // And so does starting over on purpose.
        view.refused = Some("no answer".into());
        view.console = Some(Console::failed("gone"));
        view.restart();
        assert!(view.console.is_none() && view.refused.is_none() && view.status == Status::Idle);
        assert!(!view.enhanced());
        view.transport = Some(Transport::Enhanced);
        assert!(view.enhanced());
    }
}
