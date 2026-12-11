//! A simulated guest for the demo: a small text console that shows what the
//! integrated console sends it. It boots with NumLock off, reports its lock
//! keys like a real keyboard and echoes what is typed, which makes it a
//! faithful stand-in for trying the viewer and for testing it.

use super::keys::{self, Keypad};
use super::{Console, Display, Event, Input, InputSink, Key, Locks, MouseButton, Pointer, Transport, Waker};
use eframe::egui::{Color32, ColorImage};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};

pub const WIDTH: usize = 960;
pub const HEIGHT: usize = 600;
const SCALE: usize = 2;
const CELL_W: usize = 6 * SCALE;
const CELL_H: usize = 9 * SCALE;
const MARGIN: usize = 18;
const COLUMNS: usize = (WIDTH - 2 * MARGIN) / CELL_W;
/// Text rows above the status bar.
const ROWS: usize = (HEIGHT - 2 * MARGIN - 2 * CELL_H) / CELL_H;

const BACKGROUND: Color32 = Color32::from_rgb(0x0c, 0x0e, 0x12);
const TEXT: Color32 = Color32::from_rgb(0xd6, 0xda, 0xe2);
const DIM: Color32 = Color32::from_rgb(0x7c, 0x86, 0x98);
const ACCENT: Color32 = Color32::from_rgb(0x5c, 0xb8, 0x7a);
const BAR: Color32 = Color32::from_rgb(0x1c, 0x21, 0x2b);
const LIT: Color32 = Color32::from_rgb(0x4f, 0x9c, 0xf5);

const PROMPT: &str = "demo@guest:~$ ";

/// Classic 5×7 dot matrix glyphs for the printable ASCII characters, five
/// columns each, least significant bit at the top.
#[rustfmt::skip]
const FONT: [[u8; 5]; 95] = [
    [0x00,0x00,0x00,0x00,0x00], [0x00,0x00,0x5F,0x00,0x00], [0x00,0x07,0x00,0x07,0x00], [0x14,0x7F,0x14,0x7F,0x14],
    [0x24,0x2A,0x7F,0x2A,0x12], [0x23,0x13,0x08,0x64,0x62], [0x36,0x49,0x55,0x22,0x50], [0x00,0x05,0x03,0x00,0x00],
    [0x00,0x1C,0x22,0x41,0x00], [0x00,0x41,0x22,0x1C,0x00], [0x14,0x08,0x3E,0x08,0x14], [0x08,0x08,0x3E,0x08,0x08],
    [0x00,0x50,0x30,0x00,0x00], [0x08,0x08,0x08,0x08,0x08], [0x00,0x60,0x60,0x00,0x00], [0x20,0x10,0x08,0x04,0x02],
    [0x3E,0x51,0x49,0x45,0x3E], [0x00,0x42,0x7F,0x40,0x00], [0x42,0x61,0x51,0x49,0x46], [0x21,0x41,0x45,0x4B,0x31],
    [0x18,0x14,0x12,0x7F,0x10], [0x27,0x45,0x45,0x45,0x39], [0x3C,0x4A,0x49,0x49,0x30], [0x01,0x71,0x09,0x05,0x03],
    [0x36,0x49,0x49,0x49,0x36], [0x06,0x49,0x49,0x29,0x1E], [0x00,0x36,0x36,0x00,0x00], [0x00,0x56,0x36,0x00,0x00],
    [0x08,0x14,0x22,0x41,0x00], [0x14,0x14,0x14,0x14,0x14], [0x00,0x41,0x22,0x14,0x08], [0x02,0x01,0x51,0x09,0x06],
    [0x32,0x49,0x79,0x41,0x3E], [0x7E,0x11,0x11,0x11,0x7E], [0x7F,0x49,0x49,0x49,0x36], [0x3E,0x41,0x41,0x41,0x22],
    [0x7F,0x41,0x41,0x22,0x1C], [0x7F,0x49,0x49,0x49,0x41], [0x7F,0x09,0x09,0x09,0x01], [0x3E,0x41,0x49,0x49,0x7A],
    [0x7F,0x08,0x08,0x08,0x7F], [0x00,0x41,0x7F,0x41,0x00], [0x20,0x40,0x41,0x3F,0x01], [0x7F,0x08,0x14,0x22,0x41],
    [0x7F,0x40,0x40,0x40,0x40], [0x7F,0x02,0x0C,0x02,0x7F], [0x7F,0x04,0x08,0x10,0x7F], [0x3E,0x41,0x41,0x41,0x3E],
    [0x7F,0x09,0x09,0x09,0x06], [0x3E,0x41,0x51,0x21,0x5E], [0x7F,0x09,0x19,0x29,0x46], [0x46,0x49,0x49,0x49,0x31],
    [0x01,0x01,0x7F,0x01,0x01], [0x3F,0x40,0x40,0x40,0x3F], [0x1F,0x20,0x40,0x20,0x1F], [0x3F,0x40,0x38,0x40,0x3F],
    [0x63,0x14,0x08,0x14,0x63], [0x07,0x08,0x70,0x08,0x07], [0x61,0x51,0x49,0x45,0x43], [0x00,0x7F,0x41,0x41,0x00],
    [0x02,0x04,0x08,0x10,0x20], [0x00,0x41,0x41,0x7F,0x00], [0x04,0x02,0x01,0x02,0x04], [0x40,0x40,0x40,0x40,0x40],
    [0x00,0x01,0x02,0x04,0x00], [0x20,0x54,0x54,0x54,0x78], [0x7F,0x48,0x44,0x44,0x38], [0x38,0x44,0x44,0x44,0x20],
    [0x38,0x44,0x44,0x48,0x7F], [0x38,0x54,0x54,0x54,0x18], [0x08,0x7E,0x09,0x01,0x02], [0x0C,0x52,0x52,0x52,0x3E],
    [0x7F,0x08,0x04,0x04,0x78], [0x00,0x44,0x7D,0x40,0x00], [0x20,0x40,0x44,0x3D,0x00], [0x7F,0x10,0x28,0x44,0x00],
    [0x00,0x41,0x7F,0x40,0x00], [0x7C,0x04,0x18,0x04,0x78], [0x7C,0x08,0x04,0x04,0x78], [0x38,0x44,0x44,0x44,0x38],
    [0x7C,0x14,0x14,0x14,0x08], [0x08,0x14,0x14,0x18,0x7C], [0x7C,0x08,0x04,0x04,0x08], [0x48,0x54,0x54,0x54,0x20],
    [0x04,0x3F,0x44,0x40,0x20], [0x3C,0x40,0x40,0x20,0x7C], [0x1C,0x20,0x40,0x20,0x1C], [0x3C,0x40,0x30,0x40,0x3C],
    [0x44,0x28,0x10,0x28,0x44], [0x0C,0x50,0x50,0x50,0x3C], [0x44,0x64,0x54,0x4C,0x44], [0x00,0x08,0x36,0x41,0x00],
    [0x00,0x00,0x7F,0x00,0x00], [0x00,0x41,0x36,0x08,0x00], [0x08,0x04,0x08,0x10,0x08],
];

/// The simulated machine: keyboard state, what was typed, where the mouse is.
pub struct DemoGuest {
    pub locks: Locks,
    shift: bool,
    /// Finished lines, oldest first.
    lines: Vec<String>,
    /// The line being typed, without the prompt.
    pub line: String,
    pub pointer: (u16, u16),
    pub buttons: Vec<MouseButton>,
    last_click: Option<(MouseButton, u16, u16)>,
    last_key: String,
    wheel: i32,
}

impl Default for DemoGuest {
    fn default() -> Self {
        Self::new()
    }
}

impl DemoGuest {
    pub fn new() -> Self {
        let lines = [
            "Super-V demo guest (simulated machine)",
            "",
            "This screen is drawn by a pretend virtual machine so that the console",
            "can be tried without Hyper-V. Click in it and type: every key arrives",
            "here with its real scancode, the keypad follows this computer's NumLock",
            "and the mouse is where you point.",
            "",
        ];
        Self {
            // A freshly started machine has its keypad switched off.
            locks: Locks::default(),
            shift: false,
            lines: lines.iter().map(|line| (*line).to_owned()).collect(),
            line: String::new(),
            pointer: (0, 0),
            buttons: Vec::new(),
            last_click: None,
            last_key: String::new(),
            wheel: 0,
        }
    }

    fn print(&mut self, ch: char) {
        if PROMPT.len() + self.line.chars().count() < COLUMNS - 1 {
            self.line.push(ch);
        }
    }

    fn enter(&mut self) {
        let line = std::mem::take(&mut self.line);
        self.lines.push(format!("{PROMPT}{line}"));
        if !line.trim().is_empty() {
            self.lines.push(format!("You typed {} characters.", line.chars().count()));
        }
    }

    fn key(&mut self, key: Key, down: bool) -> bool {
        if key.is_shift() {
            self.shift = down;
            return false;
        }
        if !down {
            return false;
        }
        let toggle = |lock: &mut bool| {
            *lock = !*lock;
            true
        };
        let name = match key {
            Key::NUM_LOCK => return toggle(&mut self.locks.num),
            Key::CAPS_LOCK => return toggle(&mut self.locks.caps),
            Key::SCROLL_LOCK => return toggle(&mut self.locks.scroll),
            Key::ENTER => {
                self.enter();
                "Enter".to_owned()
            }
            Key::BACKSPACE => {
                self.line.pop();
                "Backspace".to_owned()
            }
            Key::TAB => "Tab".to_owned(),
            Key::ESC => "Esc".to_owned(),
            Key::DELETE => "Delete".to_owned(),
            _ => match keys::keypad(key, self.locks.num) {
                Some(Keypad::Char('\n')) => {
                    self.enter();
                    "keypad Enter".to_owned()
                }
                Some(Keypad::Char(ch)) => {
                    self.print(ch);
                    format!("keypad {ch}")
                }
                Some(Keypad::Navigation(name)) => format!("keypad {name} (NumLock is off)"),
                None => match keys::us_char(key, self.shift, self.locks.caps) {
                    Some(ch) => {
                        self.print(ch);
                        ch.to_string()
                    }
                    None => format!("scancode {}{:02X}", if key.extended { "E0 " } else { "" }, key.code),
                },
            },
        };
        self.last_key = name;
        false
    }

    /// Applies one input. Returns whether the lock keys changed.
    pub fn handle(&mut self, input: Input) -> bool {
        match input {
            Input::Key { key, down } => return self.key(key, down),
            Input::Pause => self.last_key = "Pause".to_owned(),
            Input::MouseMove { x, y } => self.pointer = (x, y),
            Input::MouseButton { button, down, x, y } => {
                self.pointer = (x, y);
                self.buttons.retain(|held| *held != button);
                if down {
                    self.buttons.push(button);
                    self.last_click = Some((button, x, y));
                }
            }
            Input::Wheel { units, x, y, .. } => {
                self.pointer = (x, y);
                self.wheel += i32::from(units);
            }
            Input::SyncLocks(locks) => {
                let changed = self.locks != locks;
                self.locks = locks;
                return changed;
            }
            Input::Type(typed) => {
                let mut changed = false;
                for (key, down) in typed {
                    changed |= self.key(key, down);
                }
                return changed;
            }
            Input::ReleaseAll => {
                self.shift = false;
                self.buttons.clear();
            }
            Input::Refresh | Input::Resize { .. } | Input::Close => {}
        }
        false
    }

    pub fn render(&self) -> ColorImage {
        let mut canvas = Canvas::new();
        let visible = ROWS - 1;
        let skip = self.lines.len().saturating_sub(visible);
        let mut row = 0;
        for (index, line) in self.lines.iter().enumerate().skip(skip) {
            let color = if index == 0 { ACCENT } else { TEXT };
            canvas.text(MARGIN, MARGIN + row * CELL_H, line, color);
            row += 1;
        }
        let y = MARGIN + row * CELL_H;
        canvas.text(MARGIN, y, PROMPT, ACCENT);
        let typed_x = MARGIN + PROMPT.len() * CELL_W;
        canvas.text(typed_x, y, &self.line, TEXT);
        // Block cursor.
        canvas.fill(typed_x + self.line.chars().count() * CELL_W, y, CELL_W - SCALE, CELL_H - SCALE * 2, TEXT);

        if let Some((_, x, y)) = self.last_click {
            canvas.ring(usize::from(x), usize::from(y), LIT);
        }

        // Status bar: the guest's view of its keyboard and mouse.
        let bar_y = HEIGHT - 2 * CELL_H - 4;
        canvas.fill(0, bar_y, WIDTH, HEIGHT - bar_y, BAR);
        let mut x = MARGIN;
        let text_y = bar_y + 6;
        for (label, on) in [("NUM", self.locks.num), ("CAPS", self.locks.caps), ("SCROLL", self.locks.scroll)] {
            let width = label.len() * CELL_W + 12;
            canvas.fill(x, text_y - 3, width, CELL_H + 2, if on { LIT } else { BACKGROUND });
            canvas.text(x + 6, text_y, label, if on { Color32::WHITE } else { DIM });
            x += width + 8;
        }
        let buttons: Vec<&str> = self
            .buttons
            .iter()
            .map(|button| match button {
                MouseButton::Left => "left",
                MouseButton::Right => "right",
                MouseButton::Middle => "middle",
                MouseButton::Back => "back",
                MouseButton::Forward => "forward",
            })
            .collect();
        let mut status = format!("mouse {},{}", self.pointer.0, self.pointer.1);
        if !buttons.is_empty() {
            status.push_str(&format!("  held: {}", buttons.join("+")));
        }
        if self.wheel != 0 {
            status.push_str(&format!("  wheel {}", self.wheel / 120));
        }
        if !self.last_key.is_empty() {
            status.push_str(&format!("  key: {}", self.last_key));
        }
        canvas.text(x + 10, text_y, &status, DIM);
        canvas.into_image()
    }
}

struct Canvas {
    pixels: Vec<Color32>,
}

impl Canvas {
    fn new() -> Self {
        Self {
            pixels: vec![BACKGROUND; WIDTH * HEIGHT],
        }
    }

    fn fill(&mut self, x: usize, y: usize, width: usize, height: usize, color: Color32) {
        for row in y..(y + height).min(HEIGHT) {
            let start = row * WIDTH + x.min(WIDTH);
            let end = row * WIDTH + (x + width).min(WIDTH);
            self.pixels[start..end].fill(color);
        }
    }

    fn text(&mut self, x: usize, y: usize, text: &str, color: Color32) {
        for (index, ch) in text.chars().enumerate() {
            let code = u32::from(ch);
            // Anything outside ASCII is shown as a question mark.
            let glyph = if (0x20..0x7F).contains(&code) { FONT[(code - 0x20) as usize] } else { FONT[('?' as usize) - 0x20] };
            let left = x + index * CELL_W;
            if left + CELL_W > WIDTH {
                break;
            }
            for (column, bits) in glyph.iter().enumerate() {
                for bit in 0..7 {
                    if bits & (1 << bit) != 0 {
                        self.fill(left + column * SCALE, y + bit * SCALE, SCALE, SCALE, color);
                    }
                }
            }
        }
    }

    /// A small marker where the guest saw a click.
    fn ring(&mut self, x: usize, y: usize, color: Color32) {
        const RADIUS: i32 = 7;
        for dy in -RADIUS..=RADIUS {
            for dx in -RADIUS..=RADIUS {
                let distance = dx * dx + dy * dy;
                if (RADIUS - 2) * (RADIUS - 2) < distance && distance <= RADIUS * RADIUS {
                    let (px, py) = (x as i32 + dx, y as i32 + dy);
                    if (0..WIDTH as i32).contains(&px) && (0..HEIGHT as i32).contains(&py) {
                        self.pixels[py as usize * WIDTH + px as usize] = color;
                    }
                }
            }
        }
    }

    fn into_image(self) -> ColorImage {
        ColorImage::new([WIDTH, HEIGHT], self.pixels)
    }
}

/// Starts a simulated guest and returns the console connected to it.
pub fn open(wake: Waker) -> Console {
    let display = Arc::new(Display::default());
    let (input_tx, input_rx) = std::sync::mpsc::channel();
    let (event_tx, event_rx) = std::sync::mpsc::channel();
    let sink: InputSink = Arc::new(move |input| {
        let _ = input_tx.send(input);
    });
    let screen = display.clone();
    let spawned = std::thread::Builder::new()
        .name("demo-guest".into())
        .spawn(move || run(&input_rx, &event_tx, &screen, &wake));
    match spawned {
        Ok(_) => Console::new(display, sink, event_rx),
        Err(error) => Console::failed(format!("Could not start the simulated guest: {error}")),
    }
}

fn run(inputs: &Receiver<Input>, events: &Sender<Event>, display: &Display, wake: &Waker) {
    let mut guest = DemoGuest::new();
    display.push_full(guest.render());
    let _ = events.send(Event::Connected(Transport::Simulated));
    let _ = events.send(Event::Pointer(Pointer::Default));
    let _ = events.send(Event::Leds(guest.locks));
    wake();
    while let Ok(first) = inputs.recv() {
        let mut leds_changed = false;
        let mut pending = Some(first);
        // Everything that is already waiting is drawn as one frame.
        while let Some(input) = pending.take().or_else(|| inputs.try_recv().ok()) {
            if input == Input::Close {
                let _ = events.send(Event::Closed(Ok("Disconnected".to_owned())));
                wake();
                return;
            }
            leds_changed |= guest.handle(input);
        }
        if leds_changed {
            let _ = events.send(Event::Leds(guest.locks));
        }
        display.push_full(guest.render());
        wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::platform::{Layout, text_to_keys};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    fn press(guest: &mut DemoGuest, key: Key) -> bool {
        let changed = guest.handle(Input::Key { key, down: true });
        guest.handle(Input::Key { key, down: false });
        changed
    }

    #[test]
    fn the_keypad_types_digits_only_with_num_lock() {
        let mut guest = DemoGuest::new();
        assert!(!guest.locks.num);
        press(&mut guest, Key::new(0x47));
        assert_eq!(guest.line, "");
        assert!(guest.last_key.contains("Home"));
        // The console brings the guest in line with this computer.
        assert!(guest.handle(Input::SyncLocks(Locks { num: true, caps: false, scroll: false })));
        assert!(!guest.handle(Input::SyncLocks(Locks { num: true, caps: false, scroll: false })));
        for code in [0x47, 0x48, 0x49, 0x4E, 0x52] {
            press(&mut guest, Key::new(code));
        }
        assert_eq!(guest.line, "789+0");
        // The arrow block never types, whatever NumLock says.
        press(&mut guest, Key::ext(0x47));
        assert_eq!(guest.line, "789+0");
        // Pressing NumLock in the guest switches the keypad off again.
        assert!(press(&mut guest, Key::NUM_LOCK));
        press(&mut guest, Key::new(0x4F));
        assert_eq!(guest.line, "789+0");
    }

    #[test]
    fn typed_text_arrives_with_case_and_symbols() {
        let mut guest = DemoGuest::new();
        let (typed, skipped) = text_to_keys("Hello, World! #42\n", Layout::Us);
        assert_eq!(skipped, 0);
        guest.handle(Input::Type(typed));
        assert_eq!(guest.line, "");
        assert!(guest.lines.iter().any(|line| line == "demo@guest:~$ Hello, World! #42"));
        assert!(guest.lines.last().unwrap().contains("17 characters"));

        assert!(press(&mut guest, Key::CAPS_LOCK));
        press(&mut guest, Key::new(0x1E));
        guest.handle(Input::Key { key: Key::RIGHT_SHIFT, down: true });
        press(&mut guest, Key::new(0x1E));
        guest.handle(Input::Key { key: Key::RIGHT_SHIFT, down: false });
        assert_eq!(guest.line, "Aa");
        press(&mut guest, Key::BACKSPACE);
        assert_eq!(guest.line, "A");
    }

    #[test]
    fn mouse_state_follows_the_inputs() {
        let mut guest = DemoGuest::new();
        guest.handle(Input::MouseMove { x: 10, y: 20 });
        guest.handle(Input::MouseButton { button: MouseButton::Left, down: true, x: 11, y: 21 });
        assert_eq!(guest.pointer, (11, 21));
        assert_eq!(guest.buttons, vec![MouseButton::Left]);
        guest.handle(Input::ReleaseAll);
        assert!(guest.buttons.is_empty());
        guest.handle(Input::Wheel { units: -240, horizontal: false, x: 0, y: 0 });
        assert_eq!(guest.wheel, -240);
    }

    #[test]
    fn the_screen_shows_what_was_typed() {
        let mut guest = DemoGuest::new();
        let empty = guest.render();
        assert_eq!(empty.resolution(), [WIDTH, HEIGHT]);
        press(&mut guest, Key::new(0x1E));
        let typed = guest.render();
        assert_ne!(empty.pixels(), typed.pixels());
        // Long lines stay inside the screen.
        for _ in 0..500 {
            press(&mut guest, Key::new(0x1E));
        }
        assert!(PROMPT.len() + guest.line.len() < COLUMNS);
        for _ in 0..200 {
            press(&mut guest, Key::ENTER);
        }
        assert_eq!(guest.render().resolution(), [WIDTH, HEIGHT]);
    }

    #[test]
    fn a_console_session_runs_end_to_end() {
        let woken = Arc::new(AtomicUsize::new(0));
        let counter = woken.clone();
        let console = open(Arc::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        }));
        let deadline = Instant::now() + Duration::from_secs(10);
        let next = |console: &Console| loop {
            if let Some(event) = console.poll() {
                return event;
            }
            assert!(Instant::now() < deadline, "the simulated guest did not answer");
            std::thread::sleep(Duration::from_millis(2));
        };
        assert!(matches!(next(&console), Event::Connected(Transport::Simulated)));
        assert!(matches!(next(&console), Event::Pointer(Pointer::Default)));
        assert!(matches!(next(&console), Event::Leds(locks) if !locks.num));
        assert_eq!(console.display.size(), [WIDTH, HEIGHT]);

        console.send(Input::SyncLocks(Locks { num: true, caps: false, scroll: false }));
        assert!(matches!(next(&console), Event::Leds(locks) if locks.num));
        // The UI is woken once the new frame is ready, after the events.
        while woken.load(Ordering::Relaxed) < 2 {
            assert!(Instant::now() < deadline, "the UI was not woken for the new frame");
            std::thread::sleep(Duration::from_millis(2));
        }

        console.send(Input::Close);
        assert!(matches!(next(&console), Event::Closed(Ok(_))));
    }
}
