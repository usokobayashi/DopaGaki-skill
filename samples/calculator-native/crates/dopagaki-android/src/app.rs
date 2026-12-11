//! App state: layout, touch routing, per-frame update and drawing.
//!
//! Layout mirrors the mockup at a 400-unit design width: expression line
//! and big value line at the top (shifted slightly up, with extra air
//! between the keypad and the bar), the 4 × 6 keypad, the resident bar
//! under the keypad (the breakout paddle itself — not a separate toggle
//! button), and the SOUND row at the bottom. The display's bottom edge is
//! the breakout ceiling: the ball never goes above the result.
//!
//! Key hit rectangles are the fixed layout grid. Effects (press scaling,
//! the game's 0.78 key shrink) only change what is drawn and, in the
//! game, the ball's collision rectangles — never the touch grid.

use dopagaki_fx::{
    item_kind, GameEvent, GameGeom, Item, KeyRect, BALL_R, KEY_COUNT, MAX_PARTICLES, PADDLE_H, PADDLE_W,
};

use crate::calc::{CalcEvent, CalcState};
use crate::font::{draw_text, Align};
use crate::gl::{Batch, Color};

// ------------------------------------------------------------------ keys

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Digit(char),
    Dot,
    Op(char),
    Equals,
    Clear,
    Backspace,
    Percent,
    Sqrt,
    Hist,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyKind {
    Digit,
    Op,
    Util,
    Eq,
}

struct KeyDef {
    key: Key,
    label: &'static str,
    kind: KeyKind,
    col: u8,
    row: u8,
    cols: u8,
    rows: u8,
    /// Whether the breakout ball may input this key (C / ⌫ / HIST only
    /// bounce the ball, as in the mockup).
    ball_input: bool,
}

const fn kd(
    key: Key,
    label: &'static str,
    kind: KeyKind,
    col: u8,
    row: u8,
    cols: u8,
    rows: u8,
) -> KeyDef {
    let ball_input = !matches!(key, Key::Clear | Key::Backspace | Key::Hist);
    KeyDef { key, label, kind, col, row, cols, rows, ball_input }
}

/// The keypad grid, in reading order. `=` spans rows 4–5, `0` spans
/// columns 0–1 of row 5 (mockup layout).
const KEY_DEFS: [KeyDef; KEY_COUNT] = [
    kd(Key::Clear, "C", KeyKind::Util, 0, 0, 1, 1),
    kd(Key::Backspace, "⌫", KeyKind::Util, 1, 0, 1, 1),
    kd(Key::Op('^'), "^", KeyKind::Op, 2, 0, 1, 1),
    kd(Key::Hist, "HIST", KeyKind::Util, 3, 0, 1, 1),
    kd(Key::Percent, "%", KeyKind::Op, 0, 1, 1, 1),
    kd(Key::Sqrt, "√", KeyKind::Op, 1, 1, 1, 1),
    kd(Key::Op('/'), "÷", KeyKind::Op, 2, 1, 1, 1),
    kd(Key::Op('*'), "×", KeyKind::Op, 3, 1, 1, 1),
    kd(Key::Digit('7'), "7", KeyKind::Digit, 0, 2, 1, 1),
    kd(Key::Digit('8'), "8", KeyKind::Digit, 1, 2, 1, 1),
    kd(Key::Digit('9'), "9", KeyKind::Digit, 2, 2, 1, 1),
    kd(Key::Op('-'), "−", KeyKind::Op, 3, 2, 1, 1),
    kd(Key::Digit('4'), "4", KeyKind::Digit, 0, 3, 1, 1),
    kd(Key::Digit('5'), "5", KeyKind::Digit, 1, 3, 1, 1),
    kd(Key::Digit('6'), "6", KeyKind::Digit, 2, 3, 1, 1),
    kd(Key::Op('+'), "+", KeyKind::Op, 3, 3, 1, 1),
    kd(Key::Digit('1'), "1", KeyKind::Digit, 0, 4, 1, 1),
    kd(Key::Digit('2'), "2", KeyKind::Digit, 1, 4, 1, 1),
    kd(Key::Digit('3'), "3", KeyKind::Digit, 2, 4, 1, 1),
    kd(Key::Equals, "=", KeyKind::Eq, 3, 4, 1, 2),
    kd(Key::Digit('0'), "0", KeyKind::Digit, 0, 5, 2, 1),
    kd(Key::Dot, ".", KeyKind::Digit, 2, 5, 1, 1),
];

// ---------------------------------------------------------------- layout

#[derive(Clone, Copy, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
    /// The rect scaled about its own centre (visual / game shrink).
    pub fn scaled(&self, s: f32) -> Rect {
        let w = self.w * s;
        let h = self.h * s;
        Rect { x: self.cx() - w / 2.0, y: self.cy() - h / 2.0, w, h }
    }
}

const PAD_X: f32 = 14.0;
const KEY_GAP: f32 = 10.0;

pub struct Layout {
    pub units_w: f32,
    pub units_h: f32,
    pub expr_baseline: f32,
    pub value_baseline: f32,
    /// Bottom edge of the display area = the breakout ceiling.
    pub ceiling: f32,
    pub keys: [Rect; KEY_COUNT],
    /// Touch zone of the resident bar row.
    pub bar_zone: Rect,
    /// Top edge of the paddle itself.
    pub paddle_y: f32,
    pub sound_zone: Rect,
    pub sound_baseline: f32,
    pub hist_panel: Rect,
}

impl Layout {
    pub fn compute(units_w: f32, units_h: f32) -> Layout {
        let top = 16.0;
        let expr_baseline = top + 19.0;
        let value_baseline = top + 28.0 + 46.0;
        let ceiling = top + 28.0 + 60.0;

        let sound_h = 34.0;
        let sound_y = units_h - 12.0 - sound_h;
        let bar_h = 30.0;
        let bar_y = sound_y - 8.0 - bar_h;
        let keys_top = ceiling + 12.0;
        let keys_bottom = bar_y - 20.0; // extra air between keypad and bar
        let keypad_h = (keys_bottom - keys_top).max(6.0 * 44.0);
        let col_w = (units_w - 2.0 * PAD_X - 3.0 * KEY_GAP) / 4.0;
        let row_h = (keypad_h - 5.0 * KEY_GAP) / 6.0;

        let mut keys = [Rect::default(); KEY_COUNT];
        for (i, def) in KEY_DEFS.iter().enumerate() {
            keys[i] = Rect {
                x: PAD_X + def.col as f32 * (col_w + KEY_GAP),
                y: keys_top + def.row as f32 * (row_h + KEY_GAP),
                w: def.cols as f32 * col_w + (def.cols - 1) as f32 * KEY_GAP,
                h: def.rows as f32 * row_h + (def.rows - 1) as f32 * KEY_GAP,
            };
        }

        Layout {
            units_w,
            units_h,
            expr_baseline,
            value_baseline,
            ceiling,
            keys,
            bar_zone: Rect { x: 0.0, y: bar_y, w: units_w, h: bar_h },
            paddle_y: bar_y + (bar_h - PADDLE_H) / 2.0,
            sound_zone: Rect { x: 0.0, y: sound_y, w: units_w, h: sound_h },
            sound_baseline: sound_y + 23.0,
            hist_panel: Rect {
                x: PAD_X,
                y: keys_top - 4.0,
                w: units_w - 2.0 * PAD_X,
                h: keypad_h + 8.0,
            },
        }
    }

    pub fn hist_row(&self, i: usize) -> Rect {
        Rect {
            x: self.hist_panel.x + 6.0,
            y: self.hist_panel.y + 10.0 + i as f32 * 30.0,
            w: self.hist_panel.w - 12.0,
            h: 30.0,
        }
    }

    fn game_geom(&self) -> GameGeom {
        GameGeom {
            left: 6.0,
            right: self.units_w - 6.0,
            top: self.ceiling,
            bottom: self.units_h,
            paddle_y: self.paddle_y,
            paddle_h: PADDLE_H,
            ball_r: BALL_R,
        }
    }

    fn game_keys(&self) -> [KeyRect; KEY_COUNT] {
        let mut out = [KeyRect { cx: 0.0, cy: 0.0, hw: 0.0, hh: 0.0, index: 0, input: false }; KEY_COUNT];
        for (i, def) in KEY_DEFS.iter().enumerate() {
            // In game mode the keys shrink to 0.78 about their centres;
            // the ball collides with the shrunk shape.
            let r = self.keys[i].scaled(0.78);
            out[i] = KeyRect {
                cx: r.cx(),
                cy: r.cy(),
                hw: r.w / 2.0,
                hh: r.h / 2.0,
                index: i as u8,
                input: def.ball_input,
            };
        }
        out
    }
}

// ---------------------------------------------------------------- colors

const COL_BG: Color = Color::rgb(0.043, 0.055, 0.082);
const COL_VALUE: Color = Color::rgb(0.94, 0.96, 1.0);
const COL_EXPR: Color = Color::rgb(0.52, 0.58, 0.70);
const COL_ERROR: Color = Color::rgb(1.0, 0.42, 0.36);
const COL_KEY_DIGIT: Color = Color::rgb(0.115, 0.135, 0.185);
const COL_KEY_OP: Color = Color::rgb(0.145, 0.185, 0.265);
const COL_KEY_UTIL: Color = Color::rgb(0.165, 0.175, 0.215);
const COL_KEY_EQ: Color = Color::rgb(0.13, 0.42, 0.92);
const COL_LABEL: Color = Color::rgb(0.92, 0.94, 0.98);
const COL_LABEL_OP: Color = Color::rgb(0.66, 0.79, 1.0);
const COL_LABEL_C: Color = Color::rgb(1.0, 0.47, 0.42);
const COL_PADDLE_ON: Color = Color::rgb(0.38, 0.83, 1.0);
const COL_PADDLE_IDLE: Color = Color::rgb(0.30, 0.35, 0.45);
const COL_BALL: Color = Color::rgb(0.97, 0.98, 1.0);
const COL_PANEL: Color = Color::rgba(0.075, 0.09, 0.13, 0.97);
const COL_SWITCH_ON: Color = Color::rgb(0.25, 0.75, 0.45);
const COL_SWITCH_OFF: Color = Color::rgb(0.30, 0.33, 0.40);

fn grade_color(grade: u8) -> Color {
    match grade {
        0 => Color::rgb(0.35, 0.62, 1.0),
        1 => Color::rgb(0.40, 1.0, 0.62),
        2 => Color::rgb(1.0, 0.45, 0.40),
        3 => Color::rgb(1.0, 0.85, 0.35),
        _ => Color::rgb(1.0, 0.62, 0.92),
    }
}

fn item_color(kind: u8) -> Color {
    match kind {
        item_kind::WIDE => Color::rgb(0.49, 1.0, 0.69),
        item_kind::SPLIT => Color::rgb(1.0, 0.55, 0.80),
        _ => Color::rgb(0.48, 0.78, 1.0),
    }
}

/// Item capsules show only the resulting number (user feedback 2026-12-09):
/// a bare "2x" lets the player guess "balls double?" and enjoy being right.
/// A wide item shows the paddle scale it will produce, so every catch
/// visibly grows the number.
fn item_label(it: &Item) -> &'static str {
    match it.kind {
        item_kind::WIDE => match (it.bar_scale * 2.0).round() as u32 {
            0..=3 => "1.5x",
            4 => "2x",
            5 => "2.5x",
            _ => "3x",
        },
        item_kind::SPLIT => "2x",
        _ => "+2",
    }
}

// ------------------------------------------------------------------- app

pub struct App {
    pub calc: CalcState,
    pub fx: dopagaki_fx::FxState,
    pub sound_on: bool,
    pub hist_open: bool,
    /// Press-flash timers per key (1.0 = just pressed). Visual only; the
    /// touch grid never moves.
    pressed: [f32; KEY_COUNT],
    pointer_down: bool,
    particle_seed: u32,
    /// Something changed since the last presented frame.
    dirty: bool,
    /// Display strings are rebuilt only when the calculator changes, so
    /// drawing a frame formats nothing.
    text_dirty: bool,
    txt_value: String,
    txt_expr: String,
    txt_hist: Vec<String>,
    txt_combo: String,
    combo_shown: u32,
}

impl App {
    pub fn new() -> App {
        let mut app = App {
            calc: CalcState::new(),
            fx: dopagaki_fx::FxState::new(),
            sound_on: true,
            hist_open: false,
            pressed: [0.0; KEY_COUNT],
            pointer_down: false,
            particle_seed: 0x1234_5678,
            dirty: true,
            text_dirty: true,
            txt_value: String::new(),
            txt_expr: String::new(),
            txt_hist: Vec::with_capacity(8),
            txt_combo: String::new(),
            combo_shown: 0,
        };
        app.refresh_text();
        app
    }

    pub fn background() -> Color {
        COL_BG
    }

    /// Request a redraw (input, window events, surface changes).
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Whether the next loop iteration has to render. A static screen with
    /// no input is not redrawn at all.
    pub fn needs_frame(&self) -> bool {
        self.dirty || self.pressed.iter().any(|&p| p > 0.0) || self.fx.is_animating()
    }

    /// Called after a frame has been presented.
    pub fn frame_presented(&mut self) {
        self.dirty = false;
    }

    /// Rebuild the cached display strings if the calculator or the combo
    /// changed. Allocates only on change, never per frame.
    fn refresh_text(&mut self) {
        if self.text_dirty {
            self.text_dirty = false;
            self.txt_value = self.calc.value_line();
            self.txt_expr = self.calc.expr_line();
            self.txt_hist.clear();
            for h in self.calc.history.iter().take(8) {
                let mut line = format!("{} = {}", crate::calc::fmt_expr(&h.expr), crate::calc::fmt_num_str(&h.result));
                if h.repeating {
                    line.push('…');
                }
                self.txt_hist.push(line);
            }
        }
        let combo = self.fx.breakout.combo;
        if combo != self.combo_shown {
            self.combo_shown = combo;
            self.txt_combo = format!("COMBO {combo}");
        }
    }

    // ------------------------------------------------------------ input

    pub fn on_touch_down(&mut self, x: f32, y: f32, layout: &Layout) {
        self.pointer_down = true;
        self.dirty = true;
        if self.hist_open {
            let n = self.calc.history.len().min(8);
            for i in 0..n {
                if layout.hist_row(i).contains(x, y) {
                    let v = self.calc.history[i].result.clone();
                    self.calc.reuse_result(&v);
                    self.text_dirty = true;
                    self.hist_open = false;
                    return;
                }
            }
            // Any other tap closes the panel, and the tap still acts
            // (the mockup's non-modal popup rule).
            self.hist_open = false;
        }

        let game = self.fx.breakout.running;

        // The bar itself is the mode switch: pressing it starts the game
        // or launches the ball, and the same press starts the drag.
        if layout.bar_zone.contains(x, y) {
            let center = layout.units_w / 2.0;
            self.fx.breakout.press_bar(x, center);
            return;
        }

        if layout.sound_zone.contains(x, y) {
            if !game {
                self.sound_on = !self.sound_on;
            }
            return;
        }

        for i in 0..KEY_COUNT {
            if layout.keys[i].contains(x, y) {
                if game {
                    // During the game the keys do not act — except C,
                    // which ends the game instead of clearing.
                    if KEY_DEFS[i].key == Key::Clear {
                        self.fx.breakout.stop();
                        self.pressed[i] = 1.0;
                    }
                } else {
                    self.route_key(i, layout);
                }
                return;
            }
        }

        // Waiting ball: a tap anywhere else launches it too (mockup rule).
        if game && self.fx.breakout.has_waiting_ball() {
            self.fx.breakout.set_paddle_target(x);
            self.fx.breakout.launch_waiting();
        }
    }

    pub fn on_touch_move(&mut self, x: f32, _y: f32) {
        if self.pointer_down && self.fx.breakout.running {
            self.fx.breakout.set_paddle_target(x);
        }
    }

    pub fn on_touch_up(&mut self) {
        self.pointer_down = false;
    }

    /// Feed one key into the calculator (touch and ball hits share this
    /// path, exactly like the mockup's `routeKey`).
    pub fn route_key(&mut self, idx: usize, layout: &Layout) {
        self.pressed[idx] = 1.0;
        self.dirty = true;
        self.text_dirty = true;
        let ev = match KEY_DEFS[idx].key {
            Key::Digit(d) => self.calc.press_digit(d),
            Key::Dot => self.calc.press_digit('.'),
            Key::Op(op) => self.calc.press_operator(op),
            Key::Equals => self.calc.press_equals(),
            Key::Clear => {
                let ev = self.calc.press_clear();
                self.fx.progress = 0;
                ev
            }
            Key::Backspace => self.calc.press_backspace(),
            Key::Percent => self.calc.press_percent(),
            Key::Sqrt => self.calc.press_sqrt(),
            Key::Hist => {
                self.hist_open = !self.hist_open;
                CalcEvent::Changed
            }
        };
        self.fx.pitch_stage = self.calc.pitch_stage;
        if let CalcEvent::Result { .. } = ev {
            // A modest spark burst on a confirmed result (the full
            // celebration grammar is phase 3; this exercises the pool).
            self.burst(layout.units_w - PAD_X - 60.0, layout.value_baseline - 18.0, 12);
        }
    }

    fn burst(&mut self, cx: f32, cy: f32, n: usize) {
        for _ in 0..n {
            // Cheap deterministic spread (no rand dependency).
            self.particle_seed = self.particle_seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let a = (self.particle_seed >> 9) as f32 / (1u32 << 23) as f32 * std::f32::consts::TAU;
            self.particle_seed = self.particle_seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let sp = 60.0 + ((self.particle_seed >> 9) as f32 / (1u32 << 23) as f32) * 160.0;
            if let Some(idx) = self.fx.particles.spawn() {
                let p = self.fx.particles.get_mut(idx);
                p.x = cx;
                p.y = cy;
                p.vx = a.cos() * sp;
                p.vy = a.sin() * sp - 40.0;
                p.life = 0.55;
                p.max_life = 0.55;
                p.size = 2.6;
                p.grade = self.calc.pitch_stage.min(4) as u8;
            }
        }
    }

    // ----------------------------------------------------------- update

    pub fn update(&mut self, dt: f32, layout: &Layout) {
        for p in self.pressed.iter_mut() {
            *p = (*p - dt / 0.15).max(0.0);
        }
        self.fx.tick(dt);
        if self.fx.breakout.running {
            self.update_game(dt, layout);
        }
        self.refresh_text();
    }

    fn update_game(&mut self, dt: f32, layout: &Layout) {
        let geom = layout.game_geom();
        let keys = layout.game_keys();
        self.fx.breakout.update(dt, &geom, &keys);

        // Collect events first (the handlers below borrow all of self).
        let mut evs = [GameEvent::None; 16];
        let mut n = 0;
        self.fx.breakout.take_events(|ev| {
            if n < evs.len() {
                evs[n] = ev;
                n += 1;
            }
        });
        for &ev in evs.iter().take(n) {
            match ev {
                GameEvent::KeyHit(idx) => {
                    let before = self.calc.value_sig();
                    self.route_key(idx as usize, layout);
                    if self.calc.value_sig() != before {
                        self.fx.breakout.on_value_changed();
                    }
                }
                GameEvent::ItemCaught(_) => {
                    let px = self.fx.breakout.paddle_x;
                    self.burst(px, layout.paddle_y - 10.0, 8);
                }
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------- draw

    pub fn draw(&self, batch: &mut Batch, layout: &Layout) {
        let game = self.fx.breakout.running;

        // Display: expression sub-line and the big value line (cached text).
        let expr = &self.txt_expr;
        if !expr.is_empty() {
            draw_text(batch, expr, layout.units_w - PAD_X, layout.expr_baseline, 15.0, COL_EXPR, Align::Right);
        }
        let value = &self.txt_value;
        let vlen = value.chars().count();
        let vsize = if self.calc.error {
            36.0
        } else if vlen <= 9 {
            46.0
        } else if vlen <= 13 {
            36.0
        } else if vlen <= 18 {
            28.0
        } else {
            22.0
        };
        let vcol = if self.calc.error { COL_ERROR } else { COL_VALUE };
        draw_text(batch, value, layout.units_w - PAD_X, layout.value_baseline, vsize, vcol, Align::Right);

        // Keys. In game mode they are drawn shrunk to 0.78 about their
        // centres; the touch grid above stays the layout grid.
        for i in 0..KEY_COUNT {
            let def = &KEY_DEFS[i];
            let mut r = layout.keys[i];
            if game {
                r = r.scaled(0.78);
            }
            let press = self.pressed[i];
            if press > 0.0 {
                r = r.scaled(1.0 - 0.05 * press);
            }
            let (fill, label_col) = match def.kind {
                KeyKind::Digit => (COL_KEY_DIGIT, COL_LABEL),
                KeyKind::Op => (COL_KEY_OP, COL_LABEL_OP),
                KeyKind::Util => {
                    (COL_KEY_UTIL, if def.key == Key::Clear { COL_LABEL_C } else { COL_LABEL })
                }
                KeyKind::Eq => (COL_KEY_EQ, COL_LABEL),
            };
            let fill = if press > 0.0 {
                Color::rgba(
                    (fill.r + 0.25 * press).min(1.0),
                    (fill.g + 0.25 * press).min(1.0),
                    (fill.b + 0.25 * press).min(1.0),
                    1.0,
                )
            } else {
                fill
            };
            batch.rounded_rect(r.x, r.y, r.w, r.h, 12.0, fill);
            let lsize = if def.key == Key::Hist {
                15.0
            } else if def.key == Key::Backspace {
                23.0
            } else {
                (r.h * 0.40).min(30.0)
            };
            draw_text(batch, def.label, r.cx(), r.cy() + lsize * 0.5, lsize, label_col, Align::Center);
        }

        // History overlay (non-modal panel over the keypad).
        if self.hist_open {
            let p = layout.hist_panel;
            batch.rounded_rect(p.x, p.y, p.w, p.h, 14.0, COL_PANEL);
            if self.txt_hist.is_empty() {
                draw_text(batch, "NO HISTORY", p.cx(), p.y + 44.0, 16.0, COL_EXPR, Align::Center);
            } else {
                for (i, line) in self.txt_hist.iter().enumerate() {
                    let row = layout.hist_row(i);
                    draw_text(batch, line, row.x + 8.0, row.y + 21.0, 14.0, COL_LABEL, Align::Left);
                }
            }
        }

        // Resident bar / paddle.
        let bo = &self.fx.breakout;
        let paddle_cx = if game { bo.paddle_x } else { layout.units_w / 2.0 };
        let pw = if game { bo.paddle_width() } else { PADDLE_W };
        batch.rounded_rect(
            paddle_cx - pw / 2.0,
            layout.paddle_y,
            pw,
            PADDLE_H,
            PADDLE_H / 2.0,
            if game { COL_PADDLE_ON } else { COL_PADDLE_IDLE },
        );

        if game {
            // Balls.
            for i in 0..dopagaki_fx::MAX_BALLS {
                if bo.balls.is_active(i) {
                    let b = bo.balls.get(i);
                    batch.circle(b.x, b.y, BALL_R, COL_BALL);
                }
            }
            // Falling items: coloured capsules with a tiny label.
            for i in 0..dopagaki_fx::MAX_ITEMS {
                if bo.items.is_active(i) {
                    let it = bo.items.get(i);
                    let col = item_color(it.kind);
                    batch.rounded_rect(it.x - 20.0, it.y - 10.0, 40.0, 20.0, 10.0, col.with_alpha(0.92));
                    draw_text(batch, item_label(it), it.x, it.y + 3.6, 10.0, Color::rgb(0.05, 0.06, 0.09), Align::Center);
                }
            }
            // HUD: launch hint and combo (display only, per spec).
            if bo.has_waiting_ball() {
                draw_text(batch, "TAP TO LAUNCH", layout.units_w / 2.0, layout.bar_zone.y - 12.0, 13.0, COL_EXPR, Align::Center);
            }
            if bo.combo > 0 {
                draw_text(batch, &self.txt_combo, PAD_X, layout.bar_zone.y - 12.0, 13.0, Color::rgb(1.0, 0.85, 0.35), Align::Left);
            }
        }

        // SOUND row: label + switch (placement and state; audio is a
        // later phase).
        draw_text(batch, "SOUND", PAD_X, layout.sound_baseline, 14.0, COL_EXPR, Align::Left);
        let track_x = layout.units_w - PAD_X - 48.0;
        let track_y = layout.sound_zone.y + 5.0;
        batch.rounded_rect(track_x, track_y, 48.0, 24.0, 12.0, if self.sound_on { COL_SWITCH_ON } else { COL_SWITCH_OFF });
        let knob_x = track_x + if self.sound_on { 36.0 } else { 12.0 };
        batch.circle(knob_x, track_y + 12.0, 9.0, Color::rgb(0.95, 0.96, 1.0));

        // Particles (pooled sparks).
        for i in 0..MAX_PARTICLES {
            if self.fx.particles.is_active(i) {
                let p = self.fx.particles.get(i);
                if p.max_life > 0.0 {
                    let a = (p.life / p.max_life).clamp(0.0, 1.0);
                    batch.circle(p.x, p.y, p.size * (0.4 + 0.6 * a), grade_color(p.grade).with_alpha(a));
                }
            }
        }
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_screen_needs_no_frames() {
        let layout = Layout::compute(400.0, 820.0);
        let mut app = App::new();
        assert!(app.needs_frame(), "first frame is always drawn");
        app.frame_presented();
        assert!(!app.needs_frame(), "idle screen is not redrawn");

        // Pressing = on 5+3 changes the text and starts the press flash
        // and the spark burst.
        let idx = |k: Key| KEY_DEFS.iter().position(|d| d.key == k).unwrap();
        for k in [Key::Digit('5'), Key::Op('+'), Key::Digit('3'), Key::Equals] {
            app.route_key(idx(k), &layout);
        }
        app.update(0.016, &layout);
        assert_eq!(app.txt_value, "8");
        assert_eq!(app.txt_expr, "5+3 =");
        app.frame_presented();
        assert!(app.needs_frame(), "flash and sparks still animating");

        // Once the flash and the sparks are over, rendering stops again.
        for _ in 0..120 {
            app.update(0.016, &layout);
            app.frame_presented();
        }
        assert!(!app.needs_frame());
    }
}
