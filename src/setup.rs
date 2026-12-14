//! "Finish setup": the popup that adds Schrink to Windows 11's right-click menu, and the same
//! setup in ⚙ Settings. Shown once on its own (on the first start, and once for people who
//! update from a version without it); closing it shows where it went: it flies into the
//! ⚙ Settings button, which pulses.
use crate::config::Stored;
use crate::context_menu::{self, State};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Id, Layout, Margin, Order, Rect, RichText, Sense,
    Stroke, StrokeKind, TextureHandle, UiBuilder, vec2,
};
use std::time::{Duration, Instant};

const WIDTH: f32 = 744.0;
/// The menu picture's size on screen (assets/setup_menu.png is 2× this, for sharpness when scaled).
const PICTURE: egui::Vec2 = vec2(350.0, 150.0);
const WHY_HEIGHT: f32 = 58.0;
const FLY: f32 = 0.4;
const PULSE: f32 = 0.8;
const HIGHLIGHT: Color32 = Color32::from_rgb(240, 170, 60);
const GREEN: Color32 = Color32::from_rgb(90, 200, 110);
const RED: Color32 = Color32::from_rgb(235, 95, 85);
/// Remembered once the popup was closed, so it opens on its own only once.
const SEEN: &str = "setup_seen";

pub struct Setup {
    /// Show the popup once the window is up.
    pending: bool,
    open: bool,
    why: bool,
    state: State,
    checked: Option<Instant>,
    error: Option<String>,
    picture: Option<TextureHandle>,
    /// Closing: since when, and where the card was.
    fly: Option<(Instant, Rect)>,
    pulse: Option<Instant>,
    /// Where the ⚙ Settings button was last drawn.
    settings_button: Option<Rect>,
}

impl Setup {
    /// `opened_file`: Schrink was started to open an image (from the menu or a drop on the
    /// exe); the popup waits for a start without one, so it doesn't get in the way.
    pub fn new(stored: &Stored, opened_file: bool, capture: bool) -> Self {
        context_menu::follow_moved_exe();
        Self {
            pending: !capture && !opened_file && stored.get::<bool>(SEEN) != Some(true),
            open: false,
            why: false,
            state: State::Missing,
            checked: None,
            error: None,
            picture: None,
            fly: None,
            pulse: None,
            settings_button: None,
        }
    }

    /// Looks again at most once a second: installing Custom Context Menu shows up by itself.
    fn refresh(&mut self, ctx: &egui::Context) {
        if self.checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            self.state = context_menu::state();
            self.checked = Some(Instant::now());
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn recheck(&mut self) {
        self.checked = None;
    }

    /// The popup and the closing animation. `ready`: the window is shown (past the splash).
    pub fn show(&mut self, ctx: &egui::Context, stored: &mut Stored, ready: bool) {
        if self.pending && ready {
            self.pending = false;
            self.recheck();
            self.refresh(ctx);
            match self.state {
                // Nothing to set up, or already done.
                State::Unsupported | State::Added(_) => stored.set(SEEN, true),
                _ => self.open = true,
            }
        }
        if self.open
            && let Some(card) = self.popup(ctx)
        {
            self.close(stored, card);
        }
        self.animate(ctx);
    }

    fn close(&mut self, stored: &mut Stored, card: Rect) {
        self.open = false;
        self.why = false;
        self.error = None;
        self.fly = Some((Instant::now(), card));
        stored.set(SEEN, true);
    }

    /// Where the card was, when it was closed this frame.
    fn popup(&mut self, ctx: &egui::Context) -> Option<Rect> {
        self.refresh(ctx);
        if self.picture.is_none() {
            self.picture = load_picture(ctx);
        }
        let id = Id::unique("finish setup");
        let modal = egui::Modal::new(id)
            .frame(Frame::NONE)
            .backdrop_color(Color32::from_black_alpha(130))
            .show(ctx, |ui| {
                ui.set_width(WIDTH);
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut close = false;
                let card = Frame::window(ui.style())
                    .inner_margin(Margin::symmetric(16, 14))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        close = self.card(ui);
                    })
                    .response
                    .rect;
                self.why_panel(ui, card);
                (close, card)
            });
        let (close, card) = modal.inner;
        (close || modal.should_close()).then_some(card)
    }

    /// The card's contents. True when its ✕ or Close was clicked.
    fn card(&mut self, ui: &mut egui::Ui) -> bool {
        let mut close = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Open images in Schrink from the right-click menu").size(16.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = close_button(ui).clicked();
            });
        });
        ui.add_space(4.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.vertical(|ui| {
                ui.set_width(PICTURE.x);
                self.menu_picture(ui);
                ui.weak("What you get");
            });
            ui.vertical(|ui| {
                ui.set_width(PICTURE.x);
                match &self.state {
                    State::Added(_) => {
                        done_picture(ui, "Schrink is in the menu");
                        ui.weak(
                            "Under \"Apps and extensions\". To show it right in the menu: \
                             Windows Settings → Personalization → Context menu.",
                        );
                    }
                    State::Ready(_) => {
                        done_picture(ui, "Custom Context Menu is installed");
                        ui.weak("One more click: add Schrink to the menu.");
                    }
                    _ => {
                        store_picture(ui);
                        ui.weak(
                            "Click \"Free trial\". It never runs out: you don't need to buy it.",
                        );
                    }
                }
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            match self.state.clone() {
                State::Added(_) => {
                    close = ui.button("Close").clicked();
                }
                State::Ready(_) => {
                    if ui.button("Add Schrink to the menu").clicked() {
                        self.error = context_menu::add().err();
                        self.recheck();
                    }
                }
                _ => {
                    if ui.button("Download").clicked() {
                        context_menu::open_store();
                    }
                    ui.weak("Takes seconds. Schrink continues by itself.");
                }
            }
            if !matches!(self.state, State::Added(_)) {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if chevron(ui, "Why a separate app?", self.why).clicked() {
                        self.why = !self.why;
                    }
                });
            }
        });
        if let Some(e) = &self.error {
            ui.colored_label(RED, format!("Couldn't add it: {e}"));
        }
        close
    }

    /// Slides out from under the card. Its space is always kept, so the card never moves.
    fn why_panel(&mut self, ui: &mut egui::Ui, card: Rect) {
        let t = ui.ctx().animate_bool_with_time(Id::unique("setup why"), self.why, 0.2);
        let (space, _) = ui.allocate_exact_size(vec2(WIDTH, WHY_HEIGHT), Sense::hover());
        if t <= 0.0 {
            return;
        }
        let top = card.bottom() - 1.0;
        let rect = Rect::from_min_max(
            egui::pos2(card.left() + 16.0, top),
            egui::pos2(card.right() - 16.0, top + 1.0 + (space.bottom() - top - 1.0) * t),
        );
        let visuals = ui.visuals();
        let corner = CornerRadius {
            nw: 0,
            ne: 0,
            sw: 10,
            se: 10,
        };
        ui.painter().rect(
            rect,
            corner,
            visuals.extreme_bg_color,
            visuals.window_stroke,
            StrokeKind::Inside,
        );
        let inner = rect.shrink2(vec2(12.0, 8.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
        child.set_clip_rect(rect);
        child.weak(
            "Windows 11 only lets signed apps into its new right-click menu, and signing costs \
             money every year. Custom Context Menu is signed, so Schrink adds its entry through it.",
        );
    }

    fn menu_picture(&self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(PICTURE, Sense::hover());
        picture_box(ui, rect);
        if let Some(t) = &self.picture {
            let size = t.size_vec2();
            let scale = (rect.width() / size.x).min(rect.height() / size.y);
            let shown = Rect::from_center_size(rect.center(), size * scale);
            let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter().image(t.id(), shown, uv, Color32::WHITE);
        }
    }

    /// The ⚙ Settings button, to fly into and pulse.
    pub fn settings_button(&mut self, button: &egui::Response) {
        self.settings_button = Some(button.rect);
    }

    fn animate(&mut self, ctx: &egui::Context) {
        let painter = ctx.layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("setup fly")));
        if let Some((start, from)) = self.fly {
            let t = start.elapsed().as_secs_f32() / FLY;
            if t >= 1.0 {
                self.fly = None;
                self.pulse = Some(Instant::now());
            } else {
                let to = self.settings_button.unwrap_or_else(|| {
                    let s = ctx.content_rect();
                    Rect::from_center_size(s.right_bottom() - vec2(60.0, 20.0), vec2(80.0, 24.0))
                });
                let e = 1.0 - (1.0 - t).powi(3);
                let rect = Rect::from_min_max(from.min.lerp(to.min, e), from.max.lerp(to.max, e));
                let fill = ctx.global_style().visuals.window_fill;
                let alpha = 1.0 - 0.7 * e;
                painter.rect(
                    rect,
                    CornerRadius::same(10),
                    fill.gamma_multiply(alpha),
                    Stroke::new(1.5, HIGHLIGHT.gamma_multiply(alpha)),
                    StrokeKind::Inside,
                );
                ctx.request_repaint();
            }
        }
        if let Some(start) = self.pulse {
            let t = start.elapsed().as_secs_f32() / PULSE;
            match self.settings_button {
                Some(button) if t < 1.0 => {
                    let strength = (t * std::f32::consts::PI).sin();
                    painter.rect_stroke(
                        button.expand(2.0 + 3.0 * t),
                        CornerRadius::same(6),
                        Stroke::new(2.0, HIGHLIGHT.gamma_multiply(strength)),
                        StrokeKind::Outside,
                    );
                    ctx.request_repaint();
                }
                _ => self.pulse = None,
            }
        }
    }

    /// The "Right-click menu" part of ⚙ Settings.
    pub fn settings_section(&mut self, ui: &mut egui::Ui) {
        self.refresh(ui.ctx());
        ui.label("Right-click menu").on_hover_text(
            "Open images in Schrink by right-clicking them in Explorer. Windows 11's menu \
             needs Custom Context Menu, a small Microsoft Store app with a free trial that \
             never runs out.",
        );
        ui.horizontal(|ui| match self.state.clone() {
            State::Unsupported => {
                ui.weak("Needs Windows 11.");
            }
            State::Missing => {
                ui.weak("Not set up.");
                if ui.button("Set up…").clicked() {
                    self.open = true;
                }
            }
            State::Ready(_) => {
                ui.weak("Custom Context Menu is installed.");
                if ui.button("Add Schrink").clicked() {
                    self.error = context_menu::add().err();
                    self.recheck();
                }
            }
            State::Added(_) => {
                ui.colored_label(GREEN, "Schrink is in the menu.");
                if ui.button("Remove").clicked() {
                    self.error = context_menu::remove().err();
                    self.recheck();
                }
            }
        });
        if !self.open
            && let Some(e) = &self.error
        {
            ui.colored_label(RED, e.as_str());
        }
    }
}

fn load_picture(ctx: &egui::Context) -> Option<TextureHandle> {
    let img = image::load_from_memory(include_bytes!("../assets/setup_menu.png")).ok()?;
    let img = img.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture("setup menu", color, egui::TextureOptions::LINEAR))
}

fn picture_box(ui: &egui::Ui, rect: Rect) {
    let v = ui.visuals();
    ui.painter().rect(
        rect,
        CornerRadius::same(8),
        v.extreme_bg_color,
        Stroke::new(1.0, v.widgets.noninteractive.bg_stroke.color),
        StrokeKind::Inside,
    );
}

/// Custom Context Menu's Store page, drawn: the app, its "Free trial" button highlighted.
fn store_picture(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(PICTURE, Sense::hover());
    picture_box(ui, rect);
    let p = ui.painter();
    let v = ui.visuals();
    let icon = Rect::from_min_size(rect.left_center() + vec2(16.0, -22.0), vec2(44.0, 44.0));
    p.rect_filled(icon, CornerRadius::same(8), v.widgets.inactive.bg_fill);
    for i in 0..3 {
        let y = icon.top() + 13.0 + i as f32 * 9.0;
        p.line_segment(
            [egui::pos2(icon.left() + 10.0, y), egui::pos2(icon.right() - 10.0, y)],
            Stroke::new(2.0, v.weak_text_color()),
        );
    }
    let x = icon.right() + 14.0;
    let font = egui::FontId::proportional(14.0);
    p.text(
        egui::pos2(x, icon.top() + 2.0),
        egui::Align2::LEFT_TOP,
        "Custom Context Menu",
        font,
        v.text_color(),
    );
    let small = egui::FontId::proportional(12.0);
    let chip = |x: f32, text: &str, highlight: bool| {
        let galley = p.layout_no_wrap(text.to_owned(), small.clone(), v.text_color());
        let r = Rect::from_min_size(
            egui::pos2(x, icon.bottom() - 20.0),
            galley.size() + vec2(16.0, 6.0),
        );
        let (fill, stroke) = if highlight {
            (HIGHLIGHT.gamma_multiply(0.25), Stroke::new(2.0, HIGHLIGHT))
        } else {
            (Color32::TRANSPARENT, Stroke::new(1.0, v.weak_text_color()))
        };
        p.rect(r, CornerRadius::same(4), fill, stroke, StrokeKind::Inside);
        p.galley(r.min + vec2(8.0, 3.0), galley, v.text_color());
        r.right()
    };
    let end = chip(x, "Free trial", true);
    chip(end + 8.0, "$0.99", false);
}

fn done_picture(ui: &mut egui::Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(PICTURE, Sense::hover());
    picture_box(ui, rect);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text.to_owned(),
        egui::FontId::proportional(15.0),
        GREEN,
    );
}

/// A big ✕, drawn rather than a font glyph.
fn close_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(Id::unique("test: close button"), rect));
    let v = ui.style().interact(&resp);
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(6), v.bg_fill);
    }
    let r = rect.shrink(10.0);
    let stroke = Stroke::new(2.0, v.fg_stroke.color);
    ui.painter().line_segment([r.left_top(), r.right_bottom()], stroke);
    ui.painter().line_segment([r.right_top(), r.left_bottom()], stroke);
    resp.on_hover_text("Close (set it up later in ⚙ Settings)")
}

/// Grey text with a small triangle that turns down when open.
fn chevron(ui: &mut egui::Ui, text: &str, open: bool) -> egui::Response {
    let font = egui::FontId::proportional(13.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
    let (rect, resp) =
        ui.allocate_exact_size(galley.size() + vec2(16.0, 0.0), Sense::click());
    let color = if resp.hovered() {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let c = egui::pos2(rect.left() + 5.0, rect.center().y);
    let points = if open {
        vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)]
    } else {
        vec![c + vec2(-2.0, -4.0), c + vec2(3.0, 0.0), c + vec2(-2.0, 4.0)]
    };
    ui.painter().add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    ui.painter().galley(rect.left_top() + vec2(16.0, 0.0), galley, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws the popup in a window with no screen, clicking at `at` (twice, a frame apart,
    /// like a person: egui needs to have seen the widgets before a click hits them).
    fn click(at: egui::Pos2) -> bool {
        let ctx = egui::Context::default();
        let mut setup = Setup::new(&Stored::default(), true, true);
        setup.state = State::Missing;
        setup.checked = Some(Instant::now());
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0));
        let mut closed = false;
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(time),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                // As in Schrink: the Settings window, where "Set up…" opens it again.
                egui::Window::new("Settings")
                    .default_pos(egui::pos2(900.0, 100.0))
                    .show(ui.ctx(), |ui| ui.label("settings"));
                if setup.popup(ui.ctx()).is_some() {
                    closed = true;
                }
                setup.animate(ui.ctx());
            });
        };
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(vec![]);
        frame(vec![egui::Event::PointerMoved(at)]);
        // Rest on it for a second, as a person does: its tooltip shows.
        for _ in 0..10 {
            frame(vec![]);
        }
        frame(vec![press(true)]);
        frame(vec![press(false)]);
        frame(vec![]);
        closed
    }

    /// Where the ✕ is drawn: one frame shows the popup and records it.
    fn close_button_pos() -> egui::Pos2 {
        let ctx = egui::Context::default();
        let mut setup = Setup::new(&Stored::default(), true, true);
        setup.checked = Some(Instant::now());
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0))),
            ..Default::default()
        };
        for _ in 0..2 {
            let _ = ctx.run_ui(input.clone(), |ui| {
                setup.popup(ui.ctx());
            });
        }
        ctx.data(|d| d.get_temp::<Rect>(Id::unique("test: close button")))
            .expect("the ✕ was drawn")
            .center()
    }

    #[test]
    fn close_button_closes() {
        assert!(click(close_button_pos()));
    }

    #[test]
    fn clicking_outside_closes() {
        assert!(click(egui::pos2(20.0, 20.0)));
    }

    #[test]
    fn clicking_the_card_does_not_close() {
        assert!(!click(egui::pos2(640.0, 400.0)));
    }
}
