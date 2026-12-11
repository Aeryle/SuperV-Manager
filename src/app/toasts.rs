//! Brief notifications stacked in the bottom right corner.
//!
//! Every notification is a card in a layer of its own that takes exactly the
//! space it draws on, so everything around the cards stays clickable. A click
//! anywhere on a card dismisses it, and a card under the pointer does not
//! expire while it is being read.

use super::theme::Palette;
use super::widgets;
use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Label, Layout, Margin, RichText, Sense, Stroke, Ui, UiBuilder, Vec2,
};
use egui_phosphor::regular as icons;
use std::time::{Duration, Instant};

/// Cards shown at once; a new one pushes the oldest out.
const MAX_CARDS: usize = 4;
/// Width of a card's contents.
const TEXT_WIDTH: f32 = 320.0;
/// Longer messages end in an ellipsis. Failed actions keep their full text
/// in the activity list.
const MAX_ROWS: usize = 8;
/// Distance from the window's right edge.
const MARGIN_RIGHT: f32 = 16.0;
/// Distance from the window's bottom edge, which clears the status bar.
const MARGIN_BOTTOM: f32 = 44.0;
const GAP: f32 = 6.0;
/// How long a card stays after the pointer has left it.
const HOLD: Duration = Duration::from_millis(1500);
/// Above dialogs, which dim and block every layer beneath them: a card that
/// turns up while a dialog is open can still be read and dismissed.
const ORDER: egui::Order = egui::Order::Tooltip;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    Error,
}

impl ToastKind {
    fn lifetime(self) -> Duration {
        match self {
            Self::Success => Duration::from_secs(4),
            Self::Info => Duration::from_secs(6),
            Self::Error => Duration::from_secs(12),
        }
    }
}

struct Toast {
    kind: ToastKind,
    text: String,
    expires: Instant,
    /// The card's size as it was last drawn; `None` until it has been
    /// measured, which takes one frame during which it stays invisible.
    size: Option<Vec2>,
}

#[derive(Default)]
pub struct Toasts {
    /// Oldest first.
    items: Vec<Toast>,
}

impl Toasts {
    pub fn push(&mut self, kind: ToastKind, text: impl Into<String>) {
        let text = text.into();
        // Saying the same thing again renews the card instead of adding one.
        let size = match self.items.iter().position(|t| t.kind == kind && t.text == text) {
            Some(index) => self.items.remove(index).size,
            None => None,
        };
        self.items.push(Toast {
            kind,
            text,
            expires: Instant::now() + kind.lifetime(),
            size,
        });
        if self.items.len() > MAX_CARDS {
            self.items.remove(0);
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Drops the cards whose time is up.
    pub fn expire(&mut self, now: Instant) {
        self.items.retain(|t| t.expires > now);
    }

    pub fn show(&mut self, ctx: &egui::Context, p: &Palette) {
        if self.items.is_empty() {
            return;
        }
        let now = Instant::now();
        let screen = ctx.content_rect();
        let right = screen.right() - MARGIN_RIGHT;
        let mut bottom = screen.bottom() - MARGIN_BOTTOM;
        let mut dismissed = None;
        // The newest card sits at the bottom and older ones above it.
        for (index, toast) in self.items.iter_mut().enumerate().rev() {
            // Cards are placed from their own measured sizes rather than by
            // an anchor, which would lag a frame behind whenever the stack
            // changes.
            let size = toast.size.unwrap_or(Vec2::ZERO);
            let shown = egui::Area::new(layer(index))
                .order(ORDER)
                .fixed_pos(egui::pos2(right - size.x, bottom - size.y))
                .sizing_pass(toast.size.is_none())
                .show(ctx, |ui| card(ui, p, toast));
            if toast.size.is_some() {
                bottom -= size.y + GAP;
            } else {
                // Measured now, shown in place on the next frame.
                ctx.request_repaint();
            }
            toast.size = Some(shown.response.rect.size());
            if shown.inner.clicked {
                dismissed = Some(index);
            }
            if shown.inner.pointed_at {
                toast.expires = toast.expires.max(now + HOLD);
            }
        }
        if let Some(index) = dismissed {
            self.items.remove(index);
        }
        // Wake up when the next card is due to go, without user input.
        if let Some(next) = self.items.iter().map(|t| t.expires).min() {
            let wait = next.saturating_duration_since(now) + Duration::from_millis(20);
            ctx.request_repaint_after(wait);
        }
    }
}

/// The layer of the card at `index`. Layers are reused as cards come and go,
/// so that the interface does not keep a record of every card ever shown.
fn layer(index: usize) -> egui::Id {
    egui::Id::unique(("toast", index))
}

struct Shown {
    clicked: bool,
    pointed_at: bool,
}

fn card(ui: &mut Ui, p: &Palette, toast: &Toast) -> Shown {
    let (icon, color) = match toast.kind {
        ToastKind::Success => (icons::CHECK_CIRCLE, p.running),
        ToastKind::Info => (icons::INFO, p.accent),
        ToastKind::Error => (icons::WARNING_CIRCLE, p.danger),
    };
    // The card as a whole takes clicks, and the close button on top of it
    // does too: either way the card goes away.
    let scope = ui.scope_builder(UiBuilder::new().sense(Sense::click()), |ui| {
        let pointed_at = ui.response().contains_pointer();
        Frame::new()
            .fill(if pointed_at { p.card_hover } else { p.card })
            .stroke(Stroke::new(1.0, color.gamma_multiply(0.6)))
            .corner_radius(CornerRadius::same(8))
            .shadow(egui::Shadow {
                offset: [0, 4],
                blur: 14,
                spread: 0,
                color: Color32::from_black_alpha(70),
            })
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_width(TEXT_WIDTH);
                ui.horizontal_top(|ui| {
                    ui.add(Label::new(RichText::new(icon).size(17.0).color(color)).selectable(false));
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        let close = widgets::icon_button(ui, icons::X, t!("Dismiss")).clicked();
                        // The message takes what is left between the icon
                        // and the close button.
                        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                            ui.add(Label::new(message(ui, p, &toast.text)).wrap().selectable(false));
                        });
                        close
                    })
                    .inner
                })
                .inner
            })
            .inner
    });
    let response = scope.response.on_hover_cursor(egui::CursorIcon::PointingHand);
    Shown {
        clicked: scope.inner || response.clicked(),
        pointed_at: response.contains_pointer(),
    }
}

fn message(ui: &Ui, p: &Palette, text: &str) -> egui::text::LayoutJob {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, p.text, f32::INFINITY);
    job.wrap.max_rows = MAX_ROWS;
    job
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

    const SCREEN: Vec2 = Vec2::new(1280.0, 800.0);

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        crate::app::theme::install_fonts(&ctx);
        crate::app::theme::apply(&ctx, true);
        ctx
    }

    /// Draws one frame, with the pointer doing what `events` say.
    fn frame(ctx: &egui::Context, toasts: &mut Toasts, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)),
            events,
            ..Default::default()
        };
        let p = Palette::new(true);
        let mut output = ctx.run_pass(input, |ctx| toasts.show(ctx, &p));
        output.textures_delta.clear();
    }

    fn settle(ctx: &egui::Context, toasts: &mut Toasts) {
        for _ in 0..4 {
            frame(ctx, toasts, Vec::new());
        }
    }

    fn rects(ctx: &egui::Context, toasts: &Toasts) -> Vec<Rect> {
        (0..toasts.items.len())
            .map(|index| ctx.memory(|m| m.area_rect(layer(index))).expect("the card has been drawn"))
            .collect()
    }

    /// Whether a card would take a click at `pos`.
    fn on_a_card(ctx: &egui::Context, pos: Pos2) -> bool {
        ctx.layer_id_at(pos).is_some_and(|layer| layer.order == ORDER)
    }

    fn click(ctx: &egui::Context, toasts: &mut Toasts, pos: Pos2) {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(ctx, toasts, vec![Event::PointerMoved(pos)]);
        frame(ctx, toasts, vec![button(true)]);
        frame(ctx, toasts, vec![button(false)]);
    }

    fn three() -> Toasts {
        let mut toasts = Toasts::default();
        toasts.push(ToastKind::Info, "Secure Boot uses the Microsoft UEFI Certificate Authority template so that Linux installers can start on this virtual machine.");
        toasts.push(ToastKind::Error, "Start Cache failed\nNot enough memory in the system to start the virtual machine.");
        toasts.push(ToastKind::Success, "Create virtual machine Cache: done");
        toasts
    }

    #[test]
    fn cards_take_only_the_space_they_draw_on() {
        let ctx = context();
        let mut toasts = three();
        settle(&ctx, &mut toasts);
        let first = rects(&ctx, &toasts);
        // Nothing grows or moves once the cards are up.
        settle(&ctx, &mut toasts);
        assert_eq!(first, rects(&ctx, &toasts));

        let right = SCREEN.x - MARGIN_RIGHT;
        let mut bottom = SCREEN.y - MARGIN_BOTTOM;
        // The newest is at the bottom, the others are stacked above it.
        for rect in first.iter().rev() {
            assert!((rect.right() - right).abs() < 0.5, "{rect:?}");
            assert!((rect.bottom() - bottom).abs() < 0.5, "{rect:?}");
            assert!(rect.width() < TEXT_WIDTH + 40.0, "{rect:?}");
            assert!(rect.height() < 110.0, "{rect:?}");
            bottom = rect.top() - GAP;
        }
        // The longest message wraps, the shortest stays on one line.
        assert!(first[0].height() > first[2].height());

        // Around the cards the window underneath gets the pointer.
        let stack = first.iter().fold(Rect::NOTHING, |all, rect| all.union(*rect));
        for outside in [
            stack.left_top() + Vec2::new(-8.0, 20.0),
            stack.center_top() + Vec2::new(0.0, -8.0),
            stack.center_bottom() + Vec2::new(0.0, 8.0),
            Pos2::new(SCREEN.x - 6.0, stack.center().y),
            Pos2::new(640.0, 400.0),
        ] {
            assert!(!on_a_card(&ctx, outside), "{outside:?}");
        }
        for rect in &first {
            assert!(on_a_card(&ctx, rect.center()), "{rect:?}");
        }
    }

    #[test]
    fn a_click_anywhere_on_a_card_dismisses_it() {
        let ctx = context();
        let mut toasts = three();
        settle(&ctx, &mut toasts);
        let before = rects(&ctx, &toasts);

        // On the message of the middle card.
        click(&ctx, &mut toasts, before[1].center());
        let left: Vec<&str> = toasts.items.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(left.len(), 2);
        assert!(left[0].starts_with("Secure Boot"));
        assert!(left[1].starts_with("Create virtual machine"));

        // The card above drops into the gap at once.
        settle(&ctx, &mut toasts);
        let after = rects(&ctx, &toasts);
        assert_eq!(after[1], before[2]);
        assert!((after[0].bottom() - (after[1].top() - GAP)).abs() < 0.5);
        assert_eq!(after[0].size(), before[0].size());

        // On the close button in a card's top right corner.
        click(&ctx, &mut toasts, after[0].right_top() + Vec2::new(-24.0, 22.0));
        assert_eq!(toasts.items.len(), 1);
        assert!(toasts.items[0].text.starts_with("Create virtual machine"));

        // Next to a card nothing happens.
        settle(&ctx, &mut toasts);
        let last = rects(&ctx, &toasts)[0];
        click(&ctx, &mut toasts, last.left_center() + Vec2::new(-10.0, 0.0));
        assert_eq!(toasts.items.len(), 1);
    }

    #[test]
    fn cards_can_be_dismissed_over_a_dialog() {
        let ctx = context();
        let mut toasts = three();
        settle(&ctx, &mut toasts);
        let cards = rects(&ctx, &toasts);
        // A dialog that opens after the cards' layers exist and covers them.
        let with_dialog = |toasts: &mut Toasts, events: Vec<Event>| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)),
                events,
                ..Default::default()
            };
            let p = Palette::new(true);
            let mut output = ctx.run_pass(input, |ctx| {
                egui::Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
                    ui.set_min_size(SCREEN - Vec2::splat(80.0));
                    ui.label("A dialog");
                });
                toasts.show(ctx, &p);
            });
            output.textures_delta.clear();
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        // Using the dialog brings it to the front of its own layers.
        let in_dialog = Pos2::new(200.0, 200.0);
        for events in [vec![Event::PointerMoved(in_dialog)], vec![button(in_dialog, true)], vec![button(in_dialog, false)]] {
            with_dialog(&mut toasts, events);
        }
        assert_eq!(toasts.items.len(), 3);
        let target = cards[2].center();
        assert!(on_a_card(&ctx, target));
        for events in [vec![Event::PointerMoved(target)], vec![button(target, true)], vec![button(target, false)]] {
            with_dialog(&mut toasts, events);
        }
        assert_eq!(toasts.items.len(), 2);
        assert!(toasts.items.iter().all(|t| !t.text.starts_with("Create virtual machine")));
    }

    #[test]
    fn a_card_under_the_pointer_does_not_expire() {
        let ctx = context();
        let mut toasts = three();
        settle(&ctx, &mut toasts);
        let rects = rects(&ctx, &toasts);
        let soon = Instant::now() + Duration::from_millis(50);
        for toast in &mut toasts.items {
            toast.expires = soon;
        }
        frame(&ctx, &mut toasts, vec![Event::PointerMoved(rects[0].center())]);
        frame(&ctx, &mut toasts, Vec::new());
        toasts.expire(soon + Duration::from_millis(1));
        assert_eq!(toasts.items.len(), 1);
        assert!(toasts.items[0].text.starts_with("Secure Boot"));
        toasts.expire(Instant::now() + HOLD + Duration::from_secs(1));
        assert!(toasts.items.is_empty());
    }

    #[test]
    fn repeats_renew_a_card_and_old_cards_make_room() {
        let mut toasts = Toasts::default();
        toasts.push(ToastKind::Info, "There is no text on the clipboard.");
        toasts.push(ToastKind::Success, "Start Test: done");
        toasts.push(ToastKind::Info, "There is no text on the clipboard.");
        let texts = |toasts: &Toasts| toasts.items.iter().map(|t| t.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(&toasts), ["Start Test: done", "There is no text on the clipboard."]);
        // The same words as an error are another matter.
        toasts.push(ToastKind::Error, "Start Test: done");
        assert_eq!(toasts.items.len(), 3);

        for n in 0..MAX_CARDS {
            toasts.push(ToastKind::Success, format!("Checkpoint {n}: done"));
        }
        assert_eq!(toasts.items.len(), MAX_CARDS);
        assert_eq!(toasts.items[0].text, "Checkpoint 0: done");
    }

    #[test]
    fn a_long_message_is_cut_short() {
        let ctx = context();
        let mut toasts = Toasts::default();
        toasts.push(ToastKind::Error, "The operation failed. ".repeat(80));
        settle(&ctx, &mut toasts);
        let rect = rects(&ctx, &toasts)[0];
        assert!(rect.height() < 220.0, "{rect:?}");
        assert!(rect.top() > 0.0);
    }
}
