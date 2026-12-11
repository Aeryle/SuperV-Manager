//! The integrated console: a viewer for a virtual machine's screen that is
//! part of the application instead of a separate program.
//!
//! A [`Console`] is one connection to a guest. Whatever produces the picture
//! (the Hyper-V client in [`rdp`], or the simulated guest in [`demo`]) runs
//! on its own thread, publishes frames through a [`Display`] and receives
//! keyboard and mouse [`Input`] without going through the UI thread.

// Outside Windows only the simulated guest exists, which leaves the parts
// made for the real one without a caller.
#![cfg_attr(not(windows), allow(dead_code))]

pub mod cursor;
pub mod demo;
pub mod keys;
pub mod platform;
pub mod probe;

#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
pub mod keyboard;
#[cfg(windows)]
pub mod rdp;
#[cfg(windows)]
pub mod window;

use eframe::egui::ColorImage;
pub use keys::{Key, Locks};
use std::any::Any;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

/// Asks the UI to draw a new frame.
pub type Waker = Arc<dyn Fn() + Send + Sync>;
/// Delivers input to the guest from any thread, without waiting.
pub type InputSink = Arc<dyn Fn(Input) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

/// Which of Hyper-V's two kinds of session to open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Request {
    /// The screen, keyboard and mouse Hyper-V gives every virtual machine,
    /// from the first instant of its boot.
    #[default]
    Basic,
    /// A sign-in to the guest's own remote desktop service, carried by
    /// Hyper-V: what brings the shared clipboard and a screen of the size
    /// asked for, in pixels, drawn at `scale` percent. Falls back to the
    /// basic session when the guest does not take it.
    Enhanced { size: [u16; 2], scale: u16 },
}

/// The limits of a screen an enhanced session can ask for.
pub const MIN_SCREEN: [u16; 2] = [640, 480];
pub const MAX_SCREEN: [u16; 2] = [7680, 4320];

/// The screen to ask a guest for so that it fills `pixels` of this display.
/// Remote desktop wants an even width.
pub fn screen_for(pixels: [f32; 2]) -> [u16; 2] {
    let side = |value: f32, low: u16, high: u16| if value.is_finite() { (value.round() as i64).clamp(i64::from(low), i64::from(high)) as u16 } else { low };
    [side(pixels[0], MIN_SCREEN[0], MAX_SCREEN[0]) & !1, side(pixels[1], MIN_SCREEN[1], MAX_SCREEN[1])]
}

/// The scale, in percent, at which a guest should draw so that its text is
/// as large as this display's, which shows `pixels_per_point` pixels for
/// every unit of size.
pub fn scale_for(pixels_per_point: f32) -> u16 {
    if pixels_per_point.is_finite() { (pixels_per_point * 100.0).round().clamp(100.0, 500.0) as u16 } else { 100 }
}

/// Something for the guest. Positions are in guest pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Key { key: Key, down: bool },
    /// The Pause key.
    Pause,
    MouseMove { x: u16, y: u16 },
    MouseButton { button: MouseButton, down: bool, x: u16, y: u16 },
    /// Wheel movement in units of 1/120 of a notch, positive away from the user.
    Wheel { units: i16, horizontal: bool, x: u16, y: u16 },
    /// Tell the guest which lock keys are on on this computer.
    SyncLocks(Locks),
    /// Key transitions to play back at typing speed.
    Type(Vec<(Key, bool)>),
    /// Release every key and button the guest still holds.
    ReleaseAll,
    /// Publish the whole screen again.
    Refresh,
    /// Ask the guest for a screen of this size, drawn at `scale` percent.
    /// Only an enhanced session can; the others ignore it.
    Resize { width: u16, height: u16, scale: u16 },
    Close,
}

/// A mouse pointer as the guest draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PointerShape {
    /// Width and height in guest pixels.
    pub size: [usize; 2],
    /// Red, green, blue and alpha of every pixel, not premultiplied.
    pub rgba: Vec<u8>,
    /// The pixel that marks the position.
    pub hotspot: [u16; 2],
}

/// How the mouse pointer looks over the guest's screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pointer {
    /// The ordinary arrow.
    Default,
    /// Nothing: the guest draws its own into its screen, or wants none.
    Hidden,
    Image(Arc<PointerShape>),
}

impl Pointer {
    /// The pointer for a picture the guest sent. A picture without a single
    /// visible pixel is how a guest that draws its own pointer keeps the
    /// viewer from showing a second one.
    pub fn from_rgba(size: [usize; 2], rgba: &[u8], hotspot: [u16; 2]) -> Self {
        let pixels = size[0] * size[1];
        if rgba.len() != pixels * 4 {
            return Self::Default;
        }
        if rgba.chunks_exact(4).all(|pixel| pixel[3] == 0) {
            return Self::Hidden;
        }
        Self::Image(Arc::new(PointerShape { size, rgba: rgba.to_vec(), hotspot }))
    }
}

/// How the picture travels from the guest to the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// Screen updates over the console connection.
    Stream,
    /// The guest's frame buffer, shared in memory by Hyper-V.
    SharedMemory,
    /// Screen updates of an enhanced session, from the guest's own remote
    /// desktop service.
    Enhanced,
    Simulated,
}

#[derive(Clone, Debug)]
pub enum Event {
    Connected(Transport),
    /// The enhanced session that was asked for did not come about, and why.
    /// The basic one is being opened in its place.
    Refused(String),
    /// Something the session wants the user to know.
    Notice(String),
    Pointer(Pointer),
    /// The lock keys the guest reports as lit.
    Leds(Locks),
    /// The connection ended: `Ok` with the reason when the guest or the host
    /// closed it, `Err` when something went wrong.
    Closed(Result<String, String>),
}

/// A piece of the guest's screen waiting to be drawn.
pub enum Patch {
    Full(Arc<ColorImage>),
    Part { pos: [usize; 2], image: ColorImage },
}

/// More pending parts than this are not worth replaying one by one.
const MAX_PENDING_PARTS: usize = 128;

#[derive(Default)]
struct Pending {
    size: [usize; 2],
    patches: Vec<Patch>,
    /// Parts were dropped; the next thing drawn has to be a full frame.
    stale: bool,
}

/// The guest's screen as seen by the UI: a queue of updates that the
/// producer fills and the UI drains into a texture.
#[derive(Default)]
pub struct Display {
    pending: Mutex<Pending>,
}

impl Display {
    fn pending(&self) -> std::sync::MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Replaces everything with a new frame, which may have a new size.
    pub fn push_full(&self, image: ColorImage) {
        let mut pending = self.pending();
        pending.size = image.resolution();
        pending.patches.clear();
        pending.patches.push(Patch::Full(Arc::new(image)));
        pending.stale = false;
    }

    /// Queues an update of one area. Ignored while a full frame is due.
    pub fn push_part(&self, pos: [usize; 2], image: ColorImage) {
        let mut pending = self.pending();
        if pending.stale {
            return;
        }
        if pending.patches.len() >= MAX_PENDING_PARTS {
            // Nobody is watching: stop collecting and ask for a fresh frame
            // once somebody does.
            pending.patches.clear();
            pending.stale = true;
            return;
        }
        pending.patches.push(Patch::Part { pos, image });
    }

    /// Size of the guest's screen in pixels, `[0, 0]` before the first frame.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn size(&self) -> [usize; 2] {
        self.pending().size
    }

    /// Takes the updates to draw. The flag tells that some were dropped and
    /// the producer has to be asked for the whole screen ([`Input::Refresh`]).
    pub fn take(&self) -> (Vec<Patch>, bool) {
        let mut pending = self.pending();
        (std::mem::take(&mut pending.patches), pending.stale)
    }
}

/// One connection to a guest's screen, keyboard and mouse.
pub struct Console {
    pub display: Arc<Display>,
    sink: InputSink,
    events: Receiver<Event>,
    /// What has to live on the interface's thread for as long as the
    /// connection does, such as this computer's side of a shared clipboard.
    companion: Option<Box<dyn Any>>,
}

impl Console {
    pub fn new(display: Arc<Display>, sink: InputSink, events: Receiver<Event>) -> Self {
        Self { display, sink, events, companion: None }
    }

    /// Ties `companion` to the life of this connection.
    pub fn with_companion(mut self, companion: Box<dyn Any>) -> Self {
        self.companion = Some(companion);
        self
    }

    /// A console that reports `error` and nothing else.
    pub fn failed(error: impl Into<String>) -> Self {
        let (tx, events) = std::sync::mpsc::channel();
        let _ = tx.send(Event::Closed(Err(error.into())));
        Self {
            display: Arc::default(),
            sink: Arc::new(|_| {}),
            events,
            companion: None,
        }
    }

    pub fn send(&self, input: Input) {
        (self.sink)(input);
    }

    /// For senders outside the UI's frames, such as the keyboard capture.
    pub fn sink(&self) -> InputSink {
        self.sink.clone()
    }

    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.send(Input::Close);
        // After the session was told to end: what the companion holds is of
        // no use to it any more.
        self.companion = None;
    }
}

/// Maps a position inside the drawn picture to guest pixels.
pub fn to_guest(pos: [f32; 2], origin: [f32; 2], drawn: [f32; 2], guest: [usize; 2]) -> (u16, u16) {
    let axis = |pos: f32, origin: f32, drawn: f32, guest: usize| -> u16 {
        if drawn <= 0.0 || guest == 0 {
            return 0;
        }
        let scaled = (pos - origin) / drawn * guest as f32;
        scaled.floor().clamp(0.0, (guest - 1) as f32) as u16
    };
    (axis(pos[0], origin[0], drawn[0], guest[0]), axis(pos[1], origin[1], drawn[1], guest[1]))
}

/// Turns accumulated wheel movement into whole protocol units, keeping the
/// remainder for the next event.
pub fn wheel_units(accumulated: &mut f32) -> i16 {
    let units = accumulated.trunc().clamp(-255.0, 255.0);
    *accumulated -= units;
    units as i16
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Color32;

    fn image(width: usize, height: usize) -> ColorImage {
        ColorImage::filled([width, height], Color32::BLACK)
    }

    #[test]
    fn a_full_frame_replaces_what_was_queued() {
        let display = Display::default();
        assert_eq!(display.size(), [0, 0]);
        display.push_full(image(8, 4));
        display.push_part([1, 1], image(2, 2));
        display.push_full(image(16, 8));
        assert_eq!(display.size(), [16, 8]);
        let (patches, stale) = display.take();
        assert!(!stale);
        assert_eq!(patches.len(), 1);
        assert!(matches!(&patches[0], Patch::Full(frame) if frame.resolution() == [16, 8]));
        assert!(display.take().0.is_empty());
    }

    #[test]
    fn an_unwatched_display_asks_for_a_fresh_frame() {
        let display = Display::default();
        display.push_full(image(8, 8));
        let _ = display.take();
        for _ in 0..MAX_PENDING_PARTS {
            display.push_part([0, 0], image(1, 1));
        }
        assert!(!display.take().1);
        for _ in 0..=MAX_PENDING_PARTS + 5 {
            display.push_part([0, 0], image(1, 1));
        }
        let (patches, stale) = display.take();
        assert!(stale && patches.is_empty());
        // Parts are pointless until the full frame arrives.
        display.push_part([0, 0], image(1, 1));
        assert!(display.take().0.is_empty());
        display.push_full(image(8, 8));
        let (patches, stale) = display.take();
        assert!(!stale && patches.len() == 1);
    }

    #[test]
    fn pointer_positions_map_to_guest_pixels() {
        let guest = [1920, 1080];
        // Drawn at half size with an offset.
        let map = |x, y| to_guest([x, y], [100.0, 50.0], [960.0, 540.0], guest);
        assert_eq!(map(100.0, 50.0), (0, 0));
        assert_eq!(map(580.0, 320.0), (960, 540));
        // Outside the picture: clamped to its edge.
        assert_eq!(map(0.0, 0.0), (0, 0));
        assert_eq!(map(5000.0, 5000.0), (1919, 1079));
        assert_eq!(to_guest([1.0, 1.0], [0.0, 0.0], [0.0, 0.0], guest), (0, 0));
        assert_eq!(to_guest([1.0, 1.0], [0.0, 0.0], [10.0, 10.0], [0, 0]), (0, 0));
    }

    #[test]
    fn pointer_pictures_without_anything_to_see_hide_the_pointer() {
        let visible = [0, 0, 0, 0, 10, 20, 30, 255];
        let Pointer::Image(shape) = Pointer::from_rgba([2, 1], &visible, [1, 0]) else { panic!("expected a picture") };
        assert_eq!((shape.size, shape.hotspot), ([2, 1], [1, 0]));
        assert_eq!(shape.rgba, visible);
        // What Linux guests send: one transparent pixel.
        assert_eq!(Pointer::from_rgba([1, 1], &[255, 255, 255, 0], [0, 0]), Pointer::Hidden);
        assert_eq!(Pointer::from_rgba([32, 32], &[0; 32 * 32 * 4], [0, 0]), Pointer::Hidden);
        // The library's "invisible pointer" has no pixels at all.
        assert_eq!(Pointer::from_rgba([0, 0], &[], [0, 0]), Pointer::Hidden);
        // A picture that does not match its size says nothing.
        assert_eq!(Pointer::from_rgba([2, 2], &[1, 2, 3, 4], [0, 0]), Pointer::Default);
    }

    #[test]
    fn screens_asked_of_a_guest_stay_within_what_it_can_do() {
        assert_eq!(screen_for([1280.0, 720.0]), [1280, 720]);
        // An even width, and whole pixels.
        assert_eq!(screen_for([1365.4, 767.6]), [1364, 768]);
        assert_eq!(screen_for([10.0, 10.0]), MIN_SCREEN);
        assert_eq!(screen_for([1e9, 1e9]), MAX_SCREEN);
        assert_eq!(screen_for([f32::NAN, f32::INFINITY]), MIN_SCREEN);
        assert_eq!((scale_for(1.0), scale_for(1.5), scale_for(0.5), scale_for(9.0), scale_for(f32::NAN)), (100, 150, 100, 500, 100));
        assert_eq!(Request::default(), Request::Basic);
    }

    #[test]
    fn a_companion_lives_as_long_as_its_console() {
        struct Flag(Arc<Mutex<bool>>);
        impl Drop for Flag {
            fn drop(&mut self) {
                *self.0.lock().unwrap() = true;
            }
        }
        let gone = Arc::new(Mutex::new(false));
        let (_tx, events) = std::sync::mpsc::channel();
        let console = Console::new(Arc::default(), Arc::new(|_| {}), events).with_companion(Box::new(Flag(gone.clone())));
        assert!(!*gone.lock().unwrap());
        drop(console);
        assert!(*gone.lock().unwrap());
    }

    #[test]
    fn wheel_movement_keeps_its_remainder() {
        let mut accumulated = 0.0;
        accumulated += 0.4 * 120.0;
        assert_eq!(wheel_units(&mut accumulated), 48);
        accumulated += 1000.0;
        assert_eq!(wheel_units(&mut accumulated), 255);
        assert!(accumulated > 700.0);
        let mut small = 0.6;
        assert_eq!(wheel_units(&mut small), 0);
        assert!((small - 0.6).abs() < f32::EPSILON);
        let mut back = -130.5;
        assert_eq!(wheel_units(&mut back), -130);
    }

    #[test]
    fn a_failed_console_reports_its_error() {
        let console = Console::failed("nope");
        assert!(matches!(console.poll(), Some(Event::Closed(Err(error))) if error == "nope"));
        assert!(console.poll().is_none());
        console.send(Input::Refresh);
    }
}
