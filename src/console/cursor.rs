//! The guest's mouse pointer as this computer's own.
//!
//! Over the guest's screen the console does not paint a pointer into its
//! picture: it gives this computer's pointer the guest's shape, the way
//! Virtual Machine Connection does. The pointer then moves with the hand,
//! not with the next frame, and there is exactly one of it. That also holds
//! for whoever watches this computer from elsewhere: remote control software
//! passes a real pointer on as a shape and draws it at the far end, while a
//! painted one travels in the video and trails behind the viewer's own.
//!
//! A guest that draws its pointer into its own screen, or wants none, gets
//! an invisible pointer here for the same reason.

use super::PointerShape;

/// Longest side of a pointer, in display pixels.
const MAX_SIDE: usize = 256;
/// Pointer sizes follow the scale of the picture in steps of one eighth.
const STEPS: f32 = 8.0;

/// A pointer picture in display pixels: red, green, blue and alpha, not
/// premultiplied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
    pub hotspot: [u16; 2],
}

impl Picture {
    /// A pointer nobody can see.
    pub fn blank() -> Self {
        Self { size: [32, 32], rgba: vec![0; 32 * 32 * 4], hotspot: [0, 0] }
    }
}

/// The size step for a picture drawn at `scale` display pixels per guest
/// pixel. Pointers neither shrink to nothing nor grow without limit.
pub fn step(scale: f32) -> u32 {
    let scale = if scale.is_finite() { scale } else { 1.0 };
    (scale.clamp(0.5, 4.0) * STEPS).round() as u32
}

/// The guest's pointer at the size of the given step.
pub fn picture(shape: &PointerShape, step: u32) -> Picture {
    let scale = step as f32 / STEPS;
    let [width, height] = shape.size;
    let side = |length: usize| ((length as f32 * scale).round() as usize).clamp(1, MAX_SIDE);
    let size = [side(width), side(height)];
    if size == shape.size {
        return Picture { size, rgba: shape.rgba.clone(), hotspot: shape.hotspot };
    }
    // Blend with premultiplied colours, so that the invisible pixels around
    // the pointer do not darken its edge.
    let mut premultiplied = shape.rgba.clone();
    for pixel in premultiplied.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    let Some(source) = image::RgbaImage::from_raw(width as u32, height as u32, premultiplied) else {
        return Picture { size: shape.size, rgba: shape.rgba.clone(), hotspot: shape.hotspot };
    };
    let mut rgba = image::imageops::resize(&source, size[0] as u32, size[1] as u32, image::imageops::FilterType::Triangle).into_raw();
    for pixel in rgba.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha > 0 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    let spot = |position: u16, from: usize, to: usize| ((f32::from(position) * to as f32 / from.max(1) as f32).round() as usize).min(to - 1) as u16;
    Picture {
        size,
        rgba,
        hotspot: [spot(shape.hotspot[0], width, size[0]), spot(shape.hotspot[1], height, size[1])],
    }
}

pub use native::{NativeCursor, available, show};
#[cfg(windows)]
pub(super) use native::apply;
#[cfg(all(windows, test))]
pub(super) use native::shown;

#[cfg(windows)]
mod native {
    use super::Picture;
    use crate::console::window;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, CreateCompatibleBitmap, DeleteObject, GetDC, ReleaseDC, SetBitmapBits};
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyCursor, GetCursor, HCURSOR, ICONINFO, IDC_ARROW, LoadCursorW, SetCursor};

    /// The pointer the console wants over the window's contents, 0 for none.
    static SHOWN: AtomicIsize = AtomicIsize::new(0);

    /// A mouse pointer of this computer, made from a picture.
    pub struct NativeCursor {
        handle: isize,
    }

    impl NativeCursor {
        pub fn new(picture: &Picture) -> Option<Self> {
            let [width, height] = picture.size;
            if width == 0 || height == 0 || picture.rgba.len() != width * height * 4 {
                return None;
            }
            let mut bgra = picture.rgba.clone();
            bgra.chunks_exact_mut(4).for_each(|pixel| pixel.swap(0, 2));
            // One bit per pixel, rows padded to 16 bits; all set, which
            // leaves the look to the colours and their alpha.
            let mask = vec![0xFFu8; width.div_ceil(16) * 2 * height];
            let (width, height) = (width as i32, height as i32);
            // SAFETY: plain GDI calls; every object created here is released
            // again, and the buffers outlive the calls that read them.
            let handle = unsafe {
                let screen = GetDC(std::ptr::null_mut());
                if screen.is_null() {
                    return None;
                }
                let colour = CreateCompatibleBitmap(screen, width, height);
                ReleaseDC(std::ptr::null_mut(), screen);
                if colour.is_null() {
                    return None;
                }
                if SetBitmapBits(colour, bgra.len() as u32, bgra.as_ptr().cast()) == 0 {
                    DeleteObject(colour);
                    return None;
                }
                let mask = CreateBitmap(width, height, 1, 1, mask.as_ptr().cast());
                if mask.is_null() {
                    DeleteObject(colour);
                    return None;
                }
                let description = ICONINFO {
                    fIcon: 0,
                    xHotspot: u32::from(picture.hotspot[0]),
                    yHotspot: u32::from(picture.hotspot[1]),
                    hbmMask: mask,
                    hbmColor: colour,
                };
                let handle = CreateIconIndirect(&description);
                DeleteObject(colour);
                DeleteObject(mask);
                handle
            };
            (!handle.is_null()).then_some(Self { handle: handle as isize })
        }

        #[cfg(test)]
        pub(in crate::console) fn handle(&self) -> isize {
            self.handle
        }
    }

    impl Drop for NativeCursor {
        fn drop(&mut self) {
            let _ = SHOWN.compare_exchange(self.handle, 0, Ordering::SeqCst, Ordering::SeqCst);
            // SAFETY: the handle was created by this object and is destroyed
            // once; a pointer still on screen is replaced first.
            unsafe {
                if GetCursor() as isize == self.handle {
                    SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_ARROW));
                }
                DestroyCursor(self.handle as HCURSOR);
            }
        }
    }

    /// Whether this computer's pointer can be given another look.
    pub fn available() -> bool {
        window::attached()
    }

    /// Makes `cursor` the pointer over the window's contents, until told
    /// otherwise; `None` gives the pointer back to the UI toolkit. Returns
    /// whether the request can be honoured. To be called on the UI thread,
    /// every frame the pointer is wanted.
    pub fn show(cursor: Option<&NativeCursor>) -> bool {
        if !window::attached() {
            return false;
        }
        let handle = cursor.map_or(0, |cursor| cursor.handle);
        let previous = SHOWN.swap(handle, Ordering::SeqCst);
        if handle != 0 {
            // SAFETY: the handle is alive: its owner clears `SHOWN` before
            // destroying it.
            unsafe { SetCursor(handle as HCURSOR) };
        }
        if handle != 0 || previous != 0 {
            // The UI toolkit sets its own pointer when it finishes a frame;
            // the window puts things right once that is done.
            window::post(window::REFRESH_POINTER, 0, 0);
        }
        true
    }

    /// Sets the console's pointer, if it wants one. For the window, when the
    /// system asks which pointer to show.
    pub(in crate::console) fn apply() -> bool {
        let handle = SHOWN.load(Ordering::SeqCst);
        if handle == 0 {
            return false;
        }
        // SAFETY: see `show`.
        unsafe { SetCursor(handle as HCURSOR) };
        true
    }

    /// The pointer the console wants right now, 0 for none.
    #[cfg(test)]
    pub(in crate::console) fn shown() -> isize {
        SHOWN.load(Ordering::SeqCst)
    }
}

#[cfg(not(windows))]
mod native {
    use super::Picture;

    /// There is no pointer to restyle here: the console draws the guest's.
    pub struct NativeCursor(());

    impl NativeCursor {
        pub fn new(_picture: &Picture) -> Option<Self> {
            None
        }
    }

    pub fn available() -> bool {
        false
    }

    pub fn show(_cursor: Option<&NativeCursor>) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A white square with an opaque black dot in its top left corner, on a
    /// transparent ground.
    fn sample(side: usize) -> PointerShape {
        let mut rgba = vec![0u8; side * side * 4];
        for y in 0..side / 2 {
            for x in 0..side / 2 {
                let at = (y * side + x) * 4;
                rgba[at..at + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        rgba[..4].copy_from_slice(&[0, 0, 0, 255]);
        PointerShape { size: [side, side], rgba, hotspot: [side as u16 / 2, side as u16 / 4] }
    }

    #[test]
    fn sizes_come_in_steps_within_limits() {
        assert_eq!(step(1.0), 8);
        assert_eq!(step(1.04), 8);
        assert_eq!(step(1.5), 12);
        assert_eq!(step(0.01), 4);
        assert_eq!(step(40.0), 32);
        assert_eq!(step(f32::NAN), 8);
    }

    #[test]
    fn an_unscaled_pointer_is_passed_through() {
        let shape = sample(32);
        let same = picture(&shape, 8);
        assert_eq!(same.size, [32, 32]);
        assert_eq!(same.rgba, shape.rgba);
        assert_eq!(same.hotspot, [16, 8]);
    }

    #[test]
    fn a_scaled_pointer_keeps_its_look_and_its_hotspot() {
        let shape = sample(32);
        let half = picture(&shape, 4);
        assert_eq!(half.size, [16, 16]);
        assert_eq!(half.rgba.len(), 16 * 16 * 4);
        assert_eq!(half.hotspot, [8, 4]);
        let pixel = |picture: &Picture, x: usize, y: usize| -> [u8; 4] {
            let at = (y * picture.size[0] + x) * 4;
            picture.rgba[at..at + 4].try_into().unwrap()
        };
        // Inside the square: opaque white. Far outside: nothing.
        assert_eq!(pixel(&half, 4, 4), [255, 255, 255, 255]);
        assert_eq!(pixel(&half, 12, 12)[3], 0);
        // Where the square fades into the transparent ground it stays
        // white instead of turning grey.
        for scaled in [picture(&shape, 12), picture(&shape, 5)] {
            let side = scaled.size[0];
            for y in side / 8..side / 2 - side / 8 {
                for x in 0..side {
                    let [red, green, blue, alpha] = pixel(&scaled, x, y);
                    if alpha > 24 && x > side / 8 {
                        assert!(red > 235 && green > 235 && blue > 235, "({x}, {y}) of {side}: {red} {green} {blue} {alpha}");
                    }
                }
            }
        }
        let double = picture(&shape, 16);
        assert_eq!(double.size, [64, 64]);
        assert_eq!(double.hotspot, [32, 16]);
        // Never larger than the system can show, and never empty.
        let huge = picture(&sample(200), 32);
        assert_eq!(huge.size, [MAX_SIDE, MAX_SIDE]);
        assert!(usize::from(huge.hotspot[0]) < MAX_SIDE);
        let tiny = picture(&PointerShape { size: [1, 1], rgba: vec![9, 9, 9, 255], hotspot: [0, 0] }, 4);
        assert_eq!(tiny.size, [1, 1]);
    }

    #[cfg(not(windows))]
    #[test]
    fn without_a_system_pointer_the_console_draws_its_own() {
        assert!(NativeCursor::new(&Picture::blank()).is_none());
        assert!(!available() && !show(None));
    }

    #[cfg(windows)]
    #[test]
    fn pictures_become_pointers_of_this_computer() {
        use windows_sys::Win32::Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetIconInfo, HCURSOR, ICONINFO};

        let describe = |cursor: &NativeCursor| -> (u32, u32, i32, i32) {
            // SAFETY: reads back a cursor created by this test; the bitmaps
            // the system hands out are deleted again.
            unsafe {
                let mut info: ICONINFO = std::mem::zeroed();
                assert_ne!(GetIconInfo(cursor.handle() as HCURSOR, &mut info), 0);
                assert_eq!(info.fIcon, 0, "a pointer, not an icon");
                let mut bitmap: BITMAP = std::mem::zeroed();
                assert_ne!(GetObjectW(info.hbmColor, size_of::<BITMAP>() as i32, (&raw mut bitmap).cast()), 0);
                DeleteObject(info.hbmColor);
                DeleteObject(info.hbmMask);
                (info.xHotspot, info.yHotspot, bitmap.bmWidth, bitmap.bmHeight)
            }
        };
        let arrow = NativeCursor::new(&picture(&sample(32), 12)).expect("a pointer from a picture");
        assert_eq!(describe(&arrow), (24, 12, 48, 48));
        // An odd width exercises the padding of the mask's rows.
        let odd = NativeCursor::new(&Picture { size: [17, 5], rgba: vec![200; 17 * 5 * 4], hotspot: [16, 4] }).expect("an odd-sized pointer");
        assert_eq!(describe(&odd), (16, 4, 17, 5));
        let blank = NativeCursor::new(&Picture::blank()).expect("an invisible pointer");
        assert_eq!(describe(&blank), (0, 0, 32, 32));
        assert!(NativeCursor::new(&Picture { size: [0, 4], rgba: Vec::new(), hotspot: [0, 0] }).is_none());
        assert!(NativeCursor::new(&Picture { size: [2, 2], rgba: vec![0; 3], hotspot: [0, 0] }).is_none());
    }
}
