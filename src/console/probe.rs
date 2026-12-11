//! A recorded test drive of a console (`--console-test`): connects like the
//! Console tab does, watches the screen, optionally types, and writes down
//! what happened and how long it took, with pictures of the screen.
//!
//! It works against any backend, which makes it both the way to check the
//! Hyper-V client on a real host and a test of the whole console path with
//! the simulated guest.

use super::platform::{self, Layout};
use super::{Console, Event, Input, Key, Locks, Patch, Transport};
use crate::backend::Backend;
use eframe::egui::{Color32, ColorImage};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
/// The screen counts as settled after this long without an update.
const QUIET: Duration = Duration::from_millis(400);
const SETTLE_TIMEOUT: Duration = Duration::from_secs(4);
const KEY_TIMEOUT: Duration = Duration::from_secs(2);
const LATENCY_SAMPLES: usize = 8;

/// A copy of the guest's screen, kept up to date from the display's updates.
#[derive(Default)]
struct Screen {
    size: [usize; 2],
    pixels: Vec<Color32>,
    full_frames: usize,
    partial_updates: usize,
}

impl Screen {
    fn apply(&mut self, patch: Patch) {
        match patch {
            Patch::Full(image) => {
                self.size = image.resolution();
                self.pixels = image.pixels().to_vec();
                self.full_frames += 1;
            }
            Patch::Part { pos, image } => {
                let [width, height] = image.resolution();
                if pos[0] + width > self.size[0] || pos[1] + height > self.size[1] {
                    return;
                }
                for row in 0..height {
                    let target = (pos[1] + row) * self.size[0] + pos[0];
                    self.pixels[target..target + width].copy_from_slice(&image.pixels()[row * width..(row + 1) * width]);
                }
                self.partial_updates += 1;
            }
        }
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        let image = ColorImage::new(self.size, self.pixels.clone());
        let buffer = image::RgbaImage::from_raw(self.size[0] as u32, self.size[1] as u32, image.as_raw().to_vec()).ok_or("the screen has an unexpected size")?;
        buffer.save(path).map_err(|error| error.to_string())
    }

    /// How many pixels are not black: a rough sign that something is shown.
    fn lit_pixels(&self) -> usize {
        self.pixels.iter().filter(|px| px.r() > 24 || px.g() > 24 || px.b() > 24).count()
    }
}

struct Probe {
    console: Console,
    woken: Receiver<()>,
    screen: Screen,
    transports: Vec<Transport>,
    leds: Vec<Locks>,
    pointer_updates: usize,
    closed: Option<Result<String, String>>,
    report: String,
    failed: usize,
}

impl Probe {
    fn line(&mut self, passed: Option<bool>, text: &str) {
        let mark = match passed {
            Some(true) => "PASS",
            Some(false) => {
                self.failed += 1;
                "FAIL"
            }
            None => "    ",
        };
        let _ = writeln!(self.report, "{mark}  {text}");
    }

    /// Takes in everything the console has produced. Returns whether the
    /// screen changed.
    fn pump(&mut self) -> bool {
        while let Some(event) = self.console.poll() {
            match event {
                Event::Connected(transport) => self.transports.push(transport),
                Event::Pointer(_) => self.pointer_updates += 1,
                Event::Leds(locks) => self.leds.push(locks),
                Event::Refused(_) | Event::Notice(_) => {}
                Event::Closed(outcome) => self.closed = Some(outcome),
            }
        }
        let (patches, stale) = self.console.display.take();
        if stale {
            self.console.send(Input::Refresh);
        }
        let changed = !patches.is_empty();
        for patch in patches {
            self.screen.apply(patch);
        }
        changed
    }

    /// Waits until `done` says so, the session ends or `timeout` passes.
    fn wait(&mut self, timeout: Duration, mut done: impl FnMut(&mut Self, bool) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let changed = self.pump();
            if done(self, changed) {
                return true;
            }
            let now = Instant::now();
            if self.closed.is_some() || now >= deadline {
                return false;
            }
            let _ = self.woken.recv_timeout((deadline - now).min(Duration::from_millis(20)));
        }
    }

    /// Waits for the screen to stop changing.
    fn settle(&mut self) {
        let mut last_change = Instant::now();
        self.wait(SETTLE_TIMEOUT, |_, changed| {
            if changed {
                last_change = Instant::now();
            }
            last_change.elapsed() >= QUIET
        });
    }

    /// Presses and releases a key; returns how long the screen took to react.
    fn key_latency(&mut self, key: Key) -> Option<Duration> {
        self.pump();
        let sent = Instant::now();
        self.console.send(Input::Key { key, down: true });
        self.console.send(Input::Key { key, down: false });
        let reacted = self.wait(KEY_TIMEOUT, |_, changed| changed);
        reacted.then(|| sent.elapsed())
    }
}

fn looks_like_id(text: &str) -> bool {
    text.len() == 36 && text.bytes().enumerate().all(|(index, byte)| if matches!(index, 8 | 13 | 18 | 23) { byte == b'-' } else { byte.is_ascii_hexdigit() })
}

fn picture_path(report: &Path, number: usize) -> PathBuf {
    let stem = report.file_stem().and_then(|stem| stem.to_str()).unwrap_or("console-test");
    report.with_file_name(format!("{stem}-{number}.png"))
}

fn milliseconds(duration: Duration) -> String {
    format!("{:.1} ms", duration.as_secs_f64() * 1000.0)
}

/// Connects to the console of `vm` (a name or an id) and records what it
/// sees in `report_path`, next to pictures of the screen. With `keys`, also
/// types into the guest: only do that with a virtual machine made for it.
/// Returns whether everything that was tried worked.
pub fn run(backend: &dyn Backend, vm: &str, report_path: &Path, keys: bool) -> bool {
    let (wake_tx, woken) = channel();
    let wake: super::Waker = Arc::new(move || {
        let _ = wake_tx.send(());
    });

    let mut header = format!("Console test of {vm} on {} ({})\n\n", backend.label(), crate::util::fmt_time(crate::util::now_unix()));
    let id = if looks_like_id(vm) {
        Ok(vm.to_owned())
    } else {
        backend.list_vms().map_err(|error| error.to_string()).and_then(|vms| {
            vms.iter()
                .find(|candidate| candidate.name.eq_ignore_ascii_case(vm))
                .map(|found| found.id.clone())
                .ok_or_else(|| format!("there is no virtual machine named {vm}"))
        })
    };
    let id = match id {
        Ok(id) => id,
        Err(error) => {
            let _ = writeln!(header, "FAIL  find the virtual machine: {error}\n\nRESULT: FAIL");
            let _ = std::fs::write(report_path, header);
            return false;
        }
    };

    let started = Instant::now();
    let mut probe = Probe {
        console: backend.open_console(&id, wake, super::Request::Basic),
        woken,
        screen: Screen::default(),
        transports: Vec::new(),
        leds: Vec::new(),
        pointer_updates: 0,
        closed: None,
        report: header,
        failed: 0,
    };

    // -- connecting and the first picture ---------------------------------------
    let connected = probe.wait(CONNECT_TIMEOUT, |probe, _| !probe.transports.is_empty());
    if connected {
        probe.line(Some(true), &format!("connect: {}", milliseconds(started.elapsed())));
    } else {
        let why = match &probe.closed {
            Some(Err(error)) => error.clone(),
            Some(Ok(reason)) => format!("closed at once: {reason}"),
            None => "no answer in time".to_owned(),
        };
        probe.line(Some(false), &format!("connect: {why}"));
    }
    if connected {
        let framed = probe.wait(FIRST_FRAME_TIMEOUT, |probe, _| probe.screen.full_frames > 0);
        let size = probe.screen.size;
        probe.line(Some(framed), &format!("first picture: {} after {}", if framed { format!("{}x{}", size[0], size[1]) } else { "none".to_owned() }, milliseconds(started.elapsed())));
        probe.settle();
        let how = match probe.transports.last() {
            Some(Transport::SharedMemory) => "shared memory",
            Some(Transport::Stream) => "stream over the console connection",
            Some(Transport::Enhanced) => "enhanced session",
            Some(Transport::Simulated) => "simulated",
            None => "unknown",
        };
        probe.line(None, &format!("picture arrives by: {how}"));
        let lit = probe.screen.lit_pixels();
        probe.line(None, &format!("screen: {} full frames, {} partial updates, {lit} lit pixels", probe.screen.full_frames, probe.screen.partial_updates));
        if framed {
            let path = picture_path(report_path, 1);
            match probe.screen.save(&path) {
                Ok(()) => probe.line(Some(true), &format!("save the screen: {}", path.display())),
                Err(error) => probe.line(Some(false), &format!("save the screen: {error}")),
            }
        }
        match probe.leds.last().copied() {
            Some(locks) => probe.line(None, &format!("guest reports its lock keys: num {} caps {} scroll {}", locks.num, locks.caps, locks.scroll)),
            None => probe.line(None, "guest has not reported its lock keys"),
        }

        // -- typing --------------------------------------------------------------
        if keys && framed && probe.closed.is_none() {
            let host = platform::host_locks();
            probe.line(None, &format!("this computer's lock keys: num {} caps {} scroll {}", host.num, host.caps, host.scroll));
            let reports_before = probe.leds.len();
            probe.console.send(Input::SyncLocks(host));
            probe.settle();
            match probe.leds.last().copied() {
                Some(locks) if probe.leds.len() > reports_before || locks == host => {
                    probe.line(Some(locks.num == host.num), &format!("lock keys after synchronising: num {} caps {} scroll {}", locks.num, locks.caps, locks.scroll));
                }
                _ => probe.line(None, "lock keys after synchronising: the guest reports nothing to compare with"),
            }

            // Space then Backspace: visible on any prompt, and leaves it clean.
            let mut samples = Vec::new();
            for index in 0..LATENCY_SAMPLES {
                let key = if index % 2 == 0 { Key::new(0x39) } else { Key::BACKSPACE };
                if let Some(latency) = probe.key_latency(key) {
                    samples.push(latency);
                }
                probe.settle();
            }
            if samples.is_empty() {
                probe.line(Some(false), "key press to screen update: the screen never reacted to a key");
            } else {
                samples.sort();
                let median = samples[samples.len() / 2];
                probe.line(
                    Some(true),
                    &format!(
                        "key press to screen update: best {}, median {}, worst {} ({} of {LATENCY_SAMPLES} keys seen)",
                        milliseconds(samples[0]),
                        milliseconds(median),
                        milliseconds(samples[samples.len() - 1]),
                        samples.len()
                    ),
                );
            }

            let simulated = probe.transports.contains(&Transport::Simulated);
            let (mut typed, _) = platform::text_to_keys("console test 123 ", if simulated { Layout::Us } else { Layout::Host });
            // The keypad: 4 5 6, which only types digits with NumLock on.
            for code in [0x4B, 0x4C, 0x4D] {
                typed.push((Key::new(code), true));
                typed.push((Key::new(code), false));
            }
            let before = probe.screen.pixels.clone();
            probe.console.send(Input::Type(typed));
            probe.wait(Duration::from_secs(3), |_, _| false);
            probe.settle();
            let changed = probe.screen.pixels != before;
            probe.line(Some(changed), "typed text and keypad digits show on the screen");
            let path = picture_path(report_path, 2);
            match probe.screen.save(&path) {
                Ok(()) => probe.line(Some(true), &format!("save the screen after typing: {}", path.display())),
                Err(error) => probe.line(Some(false), &format!("save the screen after typing: {error}")),
            }
            probe.console.send(Input::ReleaseAll);
        }
        probe.line(None, &format!("pointer shape updates: {}", probe.pointer_updates));
    }

    // -- leaving -----------------------------------------------------------------
    if probe.closed.is_none() {
        probe.console.send(Input::Close);
        let closed = probe.wait(Duration::from_secs(5), |probe, _| probe.closed.is_some()) || probe.closed.is_some();
        probe.line(Some(closed), "disconnect");
    } else if connected {
        let why = match &probe.closed {
            Some(Ok(reason)) => format!("closed by the other side: {reason}"),
            Some(Err(error)) => error.clone(),
            None => String::new(),
        };
        probe.line(Some(false), &format!("stay connected: {why}"));
    }

    let passed = probe.failed == 0;
    let _ = writeln!(probe.report, "\nRESULT: {}", if passed { "PASS" } else { "FAIL" });
    if let Err(error) = std::fs::write(report_path, &probe.report) {
        eprintln!("cannot write {}: {error}", report_path.display());
        return false;
    }
    passed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::mock::DemoBackend;

    #[test]
    fn ids_are_told_from_names() {
        assert!(looks_like_id("0f8fad5b-d9cb-469f-a165-70867728950e"));
        assert!(!looks_like_id("TestOne/Test"));
        assert!(!looks_like_id("0f8fad5b-d9cb-469f-a165-70867728950"));
        assert!(!looks_like_id("0f8fad5bxd9cb-469f-a165-70867728950e"));
    }

    #[test]
    fn partial_updates_land_where_they_belong() {
        let mut screen = Screen::default();
        screen.apply(Patch::Full(Arc::new(ColorImage::filled([4, 3], Color32::BLACK))));
        screen.apply(Patch::Part { pos: [1, 1], image: ColorImage::filled([2, 1], Color32::WHITE) });
        // Out of bounds: ignored.
        screen.apply(Patch::Part { pos: [3, 2], image: ColorImage::filled([2, 2], Color32::WHITE) });
        assert_eq!(screen.lit_pixels(), 2);
        assert_eq!(screen.pixels[5], Color32::WHITE);
        assert_eq!(screen.pixels[6], Color32::WHITE);
        assert_eq!((screen.full_frames, screen.partial_updates), (1, 1));
    }

    #[test]
    fn the_simulated_guest_passes_a_test_drive() {
        let dir = std::env::temp_dir().join(format!("super-v-console-probe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let report = dir.join("report.txt");
        let backend = DemoBackend::instant();
        let passed = run(&backend, "testone/test", &report, true);
        let text = std::fs::read_to_string(&report).unwrap();
        assert!(passed, "{text}");
        assert!(text.contains("RESULT: PASS"), "{text}");
        assert!(text.contains("picture arrives by: simulated"), "{text}");
        assert!(text.contains("PASS  typed text and keypad digits show on the screen"), "{text}");
        assert!(dir.join("report-1.png").exists() && dir.join("report-2.png").exists());

        assert!(!run(&backend, "No Such Machine", &report, false));
        assert!(std::fs::read_to_string(&report).unwrap().contains("there is no virtual machine named"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
