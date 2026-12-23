//! Where everything goes on the screen, and what a touch presses. Plain
//! geometry, so it is tested on the desktop.

use eznes::frame::{HEIGHT as NES_H, WIDTH as NES_W};
use eznes::machine::button;

/// The canvas is the screen divided by a whole number, so text and
/// controls keep a sensible size and the system scales it up evenly.
const CANVAS_SHORT_SIDE: usize = 540;

/// The canvas size for a `screen_w` x `screen_h` window.
pub fn canvas_size(screen_w: usize, screen_h: usize) -> (usize, usize) {
    let short = screen_w.min(screen_h).max(1);
    let k = (short / CANVAS_SHORT_SIDE).max(1);
    ((screen_w / k).max(NES_W), (screen_h / k).max(NES_H))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Circle {
    pub x: f32,
    pub y: f32,
    pub r: f32,
}

impl Circle {
    /// Whether (x, y) is within `reach` radii of the centre.
    fn reaches(&self, x: f32, y: f32, reach: f32) -> bool {
        let (dx, dy) = (x - self.x, y - self.y);
        dx * dx + dy * dy <= (self.r * reach) * (self.r * reach)
    }
}

/// A rounded button: Select, Start, the menu button.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pill {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
}

impl Pill {
    /// Hit test with `slack` extra pixels all round (fingers are blunt).
    fn hit(&self, x: f32, y: f32, slack: f32) -> bool {
        x >= self.x as f32 - slack
            && x < (self.x + self.w as i32) as f32 + slack
            && y >= self.y as f32 - slack
            && y < (self.y + self.h as i32) as f32 + slack
    }
}

/// The screen's arrangement for one canvas size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub canvas: (usize, usize),
    /// The game picture: top-left corner and whole-number scale.
    pub game: (i32, i32),
    pub scale: usize,
    pub dpad: Circle,
    pub a: Circle,
    pub b: Circle,
    pub select: Pill,
    pub start: Pill,
    pub menu: Pill,
    /// The speed button: normal, x2, x4, x8.
    pub fast: Pill,
}

impl Layout {
    pub fn new(cw: usize, ch: usize) -> Self {
        let landscape = cw > ch;
        // The picture: as large as fits (whole steps), above the controls
        // in portrait, centred between them in landscape.
        let scale = if landscape {
            (ch / NES_H).min(cw / NES_W)
        } else {
            (cw / NES_W).min(ch / 2 / NES_H)
        }
        .clamp(1, 8);
        let (gw, gh) = (NES_W * scale, NES_H * scale);
        let gx = (cw.saturating_sub(gw) / 2) as i32;
        let gy = if landscape { (ch.saturating_sub(gh) / 2) as i32 } else { 0 };

        // The area the controls sit in.
        let (zx, zy, zw, zh) = if landscape {
            (0.0, 0.0, cw as f32, ch as f32)
        } else {
            (0.0, gh as f32, cw as f32, (ch - gh) as f32)
        };
        let unit = if landscape { zh.min(zw * 0.5) } else { zw.min(zh * 1.6) };
        let mut dpad_r = (unit * 0.2).clamp(40.0, 120.0);
        let mut button_r = (unit * 0.085).clamp(22.0, 56.0);
        if landscape {
            // Keep the controls beside the picture where the sides allow.
            let side = gx as f32;
            dpad_r = dpad_r.min(side / 2.4).max(40.0);
            button_r = button_r.min((side - dpad_r * 0.35) / 4.5).max(22.0);
        }
        let margin = dpad_r * 0.35;

        let (dpad, a, b);
        if landscape {
            let cy = zy + zh * 0.62;
            dpad = Circle { x: zx + margin + dpad_r, y: cy, r: dpad_r };
            let ax = zx + zw - margin - button_r;
            a = Circle { x: ax, y: cy - button_r * 0.6, r: button_r };
            b = Circle { x: ax - button_r * 2.4, y: cy + button_r * 0.6, r: button_r };
        } else {
            let cy = zy + zh * 0.45;
            dpad = Circle { x: zx + margin + dpad_r, y: cy, r: dpad_r };
            let ax = zx + zw - margin - button_r;
            a = Circle { x: ax, y: cy - button_r * 0.6, r: button_r };
            b = Circle { x: ax - button_r * 2.4, y: cy + button_r * 0.6, r: button_r };
        }

        let pill_h = (button_r * 0.9) as usize;
        let pill_w = (button_r * 2.6) as usize;
        let (select, start) = if landscape {
            // Under the D-pad and under the A/B pair.
            let y = (zy + zh - margin) as i32 - pill_h as i32;
            let under = |cx: f32| Pill { x: cx as i32 - pill_w as i32 / 2, y, w: pill_w, h: pill_h };
            (under(dpad.x), under((a.x + b.x) / 2.0))
        } else {
            let y = (zy + zh * 0.85) as i32 - pill_h as i32 / 2;
            let mid = (zx + zw * 0.5) as i32;
            let gap = (button_r * 0.5) as i32;
            (
                Pill { x: mid - gap / 2 - pill_w as i32, y, w: pill_w, h: pill_h },
                Pill { x: mid + gap / 2, y, w: pill_w, h: pill_h },
            )
        };
        // Menu top right, speed top left: of the screen in landscape, of the
        // control area in portrait.
        let (left, right, top) = if landscape {
            (margin as i32 / 2, cw as i32 - margin as i32 / 2, margin as i32 / 2)
        } else {
            (zx as i32 + margin as i32 / 2, (zx + zw) as i32 - margin as i32 / 2, zy as i32 + margin as i32 / 2)
        };
        let menu = Pill { x: right - pill_w as i32, y: top, w: pill_w, h: pill_h };
        let fast = Pill { x: left, y: top, w: pill_w, h: pill_h };
        Layout { canvas: (cw, ch), game: (gx, gy), scale, dpad, a, b, select, start, menu, fast }
    }

    /// The NES buttons a finger at (x, y) presses.
    pub fn buttons_at(&self, x: f32, y: f32) -> u8 {
        let mut pressed = 0;
        if self.dpad.reaches(x, y, 1.35) {
            let (dx, dy) = (x - self.dpad.x, y - self.dpad.y);
            // A small dead centre; otherwise eight directions, a diagonal
            // when the finger is well off both axes.
            if dx.hypot(dy) > self.dpad.r * 0.18 {
                let (ax, ay) = (dx.abs(), dy.abs());
                if ax > ay * 0.45 {
                    pressed |= if dx > 0.0 { button::RIGHT } else { button::LEFT };
                }
                if ay > ax * 0.45 {
                    pressed |= if dy > 0.0 { button::DOWN } else { button::UP };
                }
            }
        }
        // A and B reach far enough that a finger between them presses both.
        if self.a.reaches(x, y, 1.4) {
            pressed |= button::A;
        }
        if self.b.reaches(x, y, 1.4) {
            pressed |= button::B;
        }
        let slack = self.a.r * 0.3;
        if self.select.hit(x, y, slack) {
            pressed |= button::SELECT;
        }
        if self.start.hit(x, y, slack) {
            pressed |= button::START;
        }
        pressed
    }

    /// Whether (x, y) is on the menu button.
    pub fn on_menu(&self, x: f32, y: f32) -> bool {
        self.menu.hit(x, y, self.a.r * 0.3)
    }

    pub fn on_fast(&self, x: f32, y: f32) -> bool {
        self.fast.hit(x, y, self.a.r * 0.3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: [(usize, usize); 2] = [(2400, 1080), (1080, 2400)];

    #[test]
    fn the_canvas_is_the_screen_divided_evenly() {
        assert_eq!(canvas_size(2400, 1080), (1200, 540));
        assert_eq!(canvas_size(1080, 2400), (540, 1200));
        assert_eq!(canvas_size(1280, 800), (1280, 800));
        // Tiny or odd windows still hold one NES picture.
        assert_eq!(canvas_size(100, 100), (NES_W, NES_H));
    }

    #[test]
    fn the_picture_and_controls_fit_and_do_not_overlap() {
        for (w, h) in PHONE.into_iter().chain([(1280, 800), (800, 1280), (2560, 1600)]) {
            let (cw, ch) = canvas_size(w, h);
            let l = Layout::new(cw, ch);
            let (gx, gy) = l.game;
            assert!(gx >= 0 && gy >= 0, "{w}x{h}");
            assert!(gx as usize + NES_W * l.scale <= cw && gy as usize + NES_H * l.scale <= ch, "{w}x{h}");
            for c in [l.dpad, l.a, l.b] {
                assert!(c.x - c.r >= 0.0 && c.x + c.r <= cw as f32, "{w}x{h} {c:?}");
                assert!(c.y - c.r >= 0.0 && c.y + c.r <= ch as f32, "{w}x{h} {c:?}");
            }
            for p in [l.select, l.start, l.menu] {
                assert!(p.x >= 0 && p.x as usize + p.w <= cw, "{w}x{h} {p:?}");
                assert!(p.y >= 0 && p.y as usize + p.h <= ch, "{w}x{h} {p:?}");
            }
            // The two pills are side by side, not on top of each other.
            assert!(l.select.x + l.select.w as i32 <= l.start.x, "{w}x{h}");
        }
    }

    #[test]
    fn on_wide_phones_no_control_covers_the_picture() {
        for (w, h) in [(2400, 1080), (1920, 1080), (2340, 1080), (2960, 1440), (1600, 720)] {
            let (cw, ch) = canvas_size(w, h);
            let l = Layout::new(cw, ch);
            let (left, right) = (l.game.0 as f32, (l.game.0 as usize + NES_W * l.scale) as f32);
            let clear = |x0: f32, x1: f32| x1 <= left || x0 >= right;
            for c in [l.dpad, l.a, l.b] {
                assert!(clear(c.x - c.r, c.x + c.r), "{w}x{h} {c:?}");
            }
            for p in [l.select, l.start, l.menu, l.fast] {
                assert!(clear(p.x as f32, (p.x + p.w as i32) as f32), "{w}x{h} {p:?}");
            }
        }
    }

    #[test]
    fn touches_press_the_right_buttons() {
        for (w, h) in PHONE {
            let (cw, ch) = canvas_size(w, h);
            let l = Layout::new(cw, ch);
            let d = l.dpad;
            assert_eq!(l.buttons_at(d.x, d.y), 0, "dead centre");
            assert_eq!(l.buttons_at(d.x + d.r * 0.8, d.y), button::RIGHT);
            assert_eq!(l.buttons_at(d.x, d.y - d.r * 0.8), button::UP);
            assert_eq!(l.buttons_at(d.x - d.r * 0.6, d.y + d.r * 0.6), button::LEFT | button::DOWN);
            assert_eq!(l.buttons_at(l.a.x, l.a.y), button::A);
            assert_eq!(l.buttons_at(l.b.x, l.b.y), button::B);
            let (mx, my) = ((l.a.x + l.b.x) / 2.0, (l.a.y + l.b.y) / 2.0);
            assert_eq!(l.buttons_at(mx, my), button::A | button::B, "between A and B");
            let s = l.start;
            assert_eq!(l.buttons_at((s.x + 4) as f32, (s.y + 4) as f32), button::START);
            assert!(l.on_menu((l.menu.x + 2) as f32, (l.menu.y + 2) as f32));
            // The middle of the picture presses nothing.
            let (gx, gy) = l.game;
            let mid = (gx as f32 + (NES_W * l.scale) as f32 / 2.0, gy as f32 + (NES_H * l.scale) as f32 / 2.0);
            assert_eq!(l.buttons_at(mid.0, mid.1), 0);
        }
    }
}
