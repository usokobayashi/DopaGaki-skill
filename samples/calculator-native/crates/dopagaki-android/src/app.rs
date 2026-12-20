//! App state: layout, touch routing, presentation timeline and drawing.
//!
//! Phase 3 ports the mockup grammar onto the fixed 420 × 933.33 (9:20)
//! stage: fly-in/landing (glyphs only translate and uniformly scale —
//! never non-uniform squash), chain-collapse mid results, ×÷ repeat hits
//! (the confirmed value is never revealed before the last hit), continuous
//! count-up payout, repdigit impact frame → scatter clones → top
//! celebration → fade-in restore, error presentation, AAudio synth sound
//! and JNI vibration. Touch rectangles are the fixed layout grid; no
//! effect ever moves them.

use dopagaki_fx::{
    item_kind, GameEvent, GameGeom, ImpactGeometry, Item, KeyRect, BALL_R, BAR_GAP, GAME_KEY_SCALE,
    KEY_COUNT, MAX_BALLS, MAX_ITEMS, MAX_PARTICLES, PACK_ROW_GAP_EXTRA, PADDLE_H, PADDLE_W,
};

use crate::audio::{progress_freq, AudioEngine, ToneSpec, Wave};
use crate::calc::{
    count_up_eased, digit_count, fmt_expr, fmt_num_str, is_repdigit, tier_hue, CalcEvent,
    CalcState, MidInfo, RepeatPlan,
};
use crate::font::{advance, draw_text, draw_text_styled, text_width, Align, CharStyle};
use crate::gl::{Batch, Color, DESIGN_H, DESIGN_W};
use crate::vibration::{VibeKind, Vibrator};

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
    pub fn scaled(&self, s: f32) -> Rect {
        let w = self.w * s;
        let h = self.h * s;
        Rect { x: self.cx() - w / 2.0, y: self.cy() - h / 2.0, w, h }
    }
}

const PAD_X: f32 = 18.0;
const KEY_GAP: f32 = 10.0;

pub struct Layout {
    pub units_w: f32,
    pub units_h: f32,
    pub display: Rect,
    pub expr_baseline: f32,
    pub value_baseline: f32,
    pub ceiling: f32,
    pub keys_top: f32,
    pub keys_bottom: f32,
    pub row_h: f32,
    pub keys: [Rect; KEY_COUNT],
    pub bar_zone: Rect,
    pub paddle_y: f32,
    pub sound_zone: Rect,
    pub sound_baseline: f32,
    pub hist_panel: Rect,
}

impl Layout {
    pub fn compute(_units_w: f32, _units_h: f32) -> Layout {
        let units_w = DESIGN_W;
        let units_h = DESIGN_H;
        let display = Rect { x: PAD_X, y: 26.0, w: units_w - 2.0 * PAD_X, h: 130.0 };
        let expr_baseline = 64.0;
        let value_baseline = 134.0;
        let ceiling = display.y + display.h;
        let keys_top = 176.0;

        let sound_h = 36.0;
        let sound_y = units_h - 14.0 - sound_h;
        let paddle_y = sound_y - 58.0;
        let keys_bottom = paddle_y - BAR_GAP;
        let keypad_h = keys_bottom - keys_top;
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
            display,
            expr_baseline,
            value_baseline,
            ceiling,
            keys_top,
            keys_bottom,
            row_h,
            keys,
            bar_zone: Rect { x: 0.0, y: paddle_y - 14.0, w: units_w, h: PADDLE_H + 28.0 },
            paddle_y,
            sound_zone: Rect { x: 0.0, y: sound_y, w: units_w, h: sound_h },
            sound_baseline: sound_y + 24.0,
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
            y: self.hist_panel.y + 52.0 + i as f32 * 32.0,
            w: self.hist_panel.w - 12.0,
            h: 32.0,
        }
    }

    /// Game-mode key rectangles: 0.60 scale, packed upward row by row with
    /// +6px row gaps, keypad compressed 16px on each side. Drawn and
    /// ball-collision shapes only; touch uses `keys` unchanged.
    pub fn game_rects(&self) -> [Rect; KEY_COUNT] {
        let mut row_top = [0.0f32; 6];
        let mut y = self.keys_top;
        for r in 0..6 {
            row_top[r] = y;
            y += self.row_h * GAME_KEY_SCALE + KEY_GAP + PACK_ROW_GAP_EXTRA;
        }
        let compress = (self.units_w - 2.0 * (PAD_X + 16.0)) / (self.units_w - 2.0 * PAD_X);
        let mut out = [Rect::default(); KEY_COUNT];
        for (i, def) in KEY_DEFS.iter().enumerate() {
            let base = self.keys[i];
            let w = base.w * GAME_KEY_SCALE;
            let h = base.h * GAME_KEY_SCALE;
            let cx = self.units_w / 2.0 + (base.cx() - self.units_w / 2.0) * compress;
            out[i] = Rect { x: cx - w / 2.0, y: row_top[def.row as usize], w, h };
        }
        out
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
        let rects = self.game_rects();
        let mut out =
            [KeyRect { cx: 0.0, cy: 0.0, hw: 0.0, hh: 0.0, index: 0, input: false }; KEY_COUNT];
        for (i, def) in KEY_DEFS.iter().enumerate() {
            let r = rects[i];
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
const COL_PANEL_BG: Color = Color::rgba(0.075, 0.09, 0.13, 0.85);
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
const COL_PADDLE_IDLE: Color = Color::rgba(0.30, 0.35, 0.45, 0.55);
const COL_BALL: Color = Color::rgb(0.97, 0.98, 1.0);
const COL_PANEL: Color = Color::rgba(0.075, 0.09, 0.13, 0.97);
const COL_SWITCH_ON: Color = Color::rgb(0.25, 0.75, 0.45);
const COL_SWITCH_OFF: Color = Color::rgb(0.30, 0.33, 0.40);

fn hsl(h: f32, s: f32, l: f32, a: f32) -> Color {
    let h = ((h % 360.0) + 360.0) % 360.0 / 360.0;
    let s = (s / 100.0).clamp(0.0, 1.0);
    let l = (l / 100.0).clamp(0.0, 1.0);
    if s == 0.0 {
        return Color::rgba(l, l, l, a);
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    Color::rgba(f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0), a)
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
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

fn ease_out_cubic(p: f32) -> f32 {
    1.0 - (1.0 - p.clamp(0.0, 1.0)).powi(3)
}

fn keyframe(q: f32, pts: &[(f32, f32)]) -> f32 {
    let q = q.clamp(0.0, 1.0);
    for w in pts.windows(2) {
        if q <= w[1].0 {
            let t = (q - w[0].0) / (w[1].0 - w[0].0).max(0.001);
            return w[0].1 + (w[1].1 - w[0].1) * t;
        }
    }
    pts[pts.len() - 1].1
}

// ---------------------------------------------------------- presentation

#[derive(Clone)]
struct ResultData {
    value: String,
    expr: String,
    repeating: bool,
    repdigit: bool,
    heat: u32,
    repeat: Option<RepeatPlan>,
    simple_addition: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum FlyMode {
    Digit,
    Mid,
    Result,
}

#[derive(Clone, Copy)]
struct Fly {
    start: f32,
    dur: f32,
    land: f32,
    mode: FlyMode,
}

#[derive(Clone)]
enum Action {
    LandDigit { level: u32 },
    LandMid { mid: MidInfo, level: u32 },
    LandResult { data: ResultData },
    Celebrate { data: ResultData, repdigit_flow: bool },
    ImpactDone { data: ResultData },
    ScatterDone { data: ResultData },
    RestoreKeys,
    MidCelebrate { mid: MidInfo, level: u32 },
    MidClear,
    PayoutWave { data: ResultData, wave: u32, waves: u32 },
    DenseTick { progress: f32 },
    RepeatHit {
        plan: RepeatPlan,
        hit: u32,
        mid: bool,
        final_text: Option<String>,
        heat: u32,
    },
    RepeatHide,
    SpecialPop,
    SpecialOff,
}

struct Scheduled {
    at: f32,
    gen: u32,
    action: Action,
}

struct PayoutState {
    data: ResultData,
    start: f32,
    dur: f32,
    repdigit_flow: bool,
}

#[derive(Clone, Copy, Default)]
struct Ripple {
    x: f32,
    y: f32,
    start: f32,
    hue: f32,
    active: bool,
}

const MAX_SCHEDULED: usize = 128;
const MAX_RIPPLES: usize = 24;

// ------------------------------------------------------------------- app

pub struct App {
    pub calc: CalcState,
    pub fx: dopagaki_fx::FxState,
    pub audio: AudioEngine,
    pub vibrator: Vibrator,
    pub sound_on: bool,
    /// Set when the SOUND toggle changed; the platform layer persists it.
    pub sound_dirty: bool,
    pub hist_open: bool,
    pressed: [f32; KEY_COUNT],
    pointer_down: bool,
    now: f32,
    gen: u32,
    queue: [Option<Scheduled>; MAX_SCHEDULED],
    fly: Option<Fly>,
    override_value: Option<String>,
    override_expr: Option<String>,
    mid_active: bool,
    glow_hue: f32,
    glow_until: f32,
    rainbow_until: f32,
    frame_until: f32,
    flash: Option<(f32, f32, Color)>,
    sink: Option<(f32, f32, f32)>,
    error_until: f32,
    special_start: f32,
    special_until: f32,
    impact: Option<(f32, String, ImpactGeometry)>,
    keys_hidden: bool,
    keys_fade_start: Option<f32>,
    repeat_hud: Option<(char, u32, u32)>,
    delta_pop: Option<(String, f32)>,
    digit_flash: Option<(String, u64, f32)>,
    vibe_chip: Option<(&'static str, f32)>,
    payout: Option<PayoutState>,
    ripples: [Ripple; MAX_RIPPLES],
    ripple_cursor: usize,
    /// Something changed since the last presented frame.
    dirty: bool,
}

impl App {
    pub fn new() -> App {
        App {
            calc: CalcState::new(),
            fx: dopagaki_fx::FxState::new(),
            audio: AudioEngine::new(),
            vibrator: Vibrator::new(),
            sound_on: true,
            sound_dirty: false,
            hist_open: false,
            pressed: [0.0; KEY_COUNT],
            pointer_down: false,
            now: 0.0,
            gen: 0,
            queue: std::array::from_fn(|_| None),
            fly: None,
            override_value: None,
            override_expr: None,
            mid_active: false,
            glow_hue: 210.0,
            glow_until: 0.0,
            rainbow_until: 0.0,
            frame_until: 0.0,
            flash: None,
            sink: None,
            error_until: 0.0,
            special_start: 0.0,
            special_until: 0.0,
            impact: None,
            keys_hidden: false,
            keys_fade_start: None,
            repeat_hud: None,
            delta_pop: None,
            digit_flash: None,
            vibe_chip: None,
            payout: None,
            ripples: [Ripple::default(); MAX_RIPPLES],
            ripple_cursor: 0,
            dirty: true,
        }
    }

    pub fn background() -> Color {
        COL_BG
    }

    /// Request a redraw (input, window events, surface changes).
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Called after a frame has been presented.
    pub fn frame_presented(&mut self) {
        self.dirty = false;
    }

    /// Whether the next loop iteration has to render. A static screen with
    /// no input and no running presentation is not redrawn at all.
    pub fn needs_frame(&self) -> bool {
        let now = self.now;
        let timed_until = self
            .glow_until
            .max(self.rainbow_until)
            .max(self.frame_until)
            .max(self.error_until)
            .max(self.special_until);
        self.dirty
            || self.pressed.iter().any(|&p| p > 0.0)
            || self.fx.is_animating()
            || self.fx.trauma > 0.0
            || self.fx.hit_stop > 0.0
            || self.queue.iter().any(|s| s.is_some())
            || self.fly.as_ref().is_some_and(|f| now - f.start <= f.dur)
            || self.payout.is_some()
            || self.keys_fade_start.is_some()
            || now < timed_until
            || self.flash.is_some_and(|(start, dur, _)| now - start < dur)
            || self.sink.is_some_and(|(start, dur, _)| now - start < dur)
            || self.impact.as_ref().is_some_and(|(start, _, _)| now - start < 0.30)
            || self.delta_pop.as_ref().is_some_and(|(_, start)| now - start < 0.45)
            || self.digit_flash.as_ref().is_some_and(|(_, _, until)| now < *until)
            || self.vibe_chip.is_some_and(|(_, until)| now < until)
            || self.ripples.iter().any(|r| r.active && now - r.start < 0.45)
            || self.equals_pulse_active()
    }

    /// The = key pulses while an operation is pending.
    fn equals_pulse_active(&self) -> bool {
        !self.calc.just_eval
            && !self.calc.error
            && self.calc.expr.chars().any(|c| "+-*/^".contains(c))
    }

    /// Platform wiring: persisted SOUND state, AAudio start, JNI vibrator.
    pub fn initialize_android(
        &mut self,
        vm: *mut std::ffi::c_void,
        activity: *mut std::ffi::c_void,
        sound_on: bool,
    ) {
        self.sound_on = sound_on;
        self.audio.set_enabled(sound_on);
        self.audio.set_pitch_stage(self.calc.pitch_stage);
        self.audio.start_android();
        self.vibrator.initialize_android(vm, activity);
    }

    fn schedule(&mut self, delay: f32, action: Action) {
        let at = self.now + delay.max(0.0);
        for slot in self.queue.iter_mut() {
            if slot.is_none() {
                *slot = Some(Scheduled { at, gen: self.gen, action });
                return;
            }
        }
        // Queue full: drop the new action rather than allocate.
    }

    /// Any new input cuts the running presentation and settles on the
    /// confirmed display; input is never swallowed by an effect.
    fn cancel_presentation(&mut self) {
        self.gen = self.gen.wrapping_add(1);
        for slot in self.queue.iter_mut() {
            *slot = None;
        }
        self.fly = None;
        self.override_value = None;
        self.override_expr = None;
        self.mid_active = false;
        self.impact = None;
        self.keys_hidden = false;
        self.keys_fade_start = None;
        for clone in self.fx.scatter.iter_mut() {
            clone.active = false;
        }
        self.repeat_hud = None;
        self.delta_pop = None;
        self.digit_flash = None;
        self.payout = None;
        self.flash = None;
        self.special_until = 0.0;
        self.glow_until = 0.0;
        self.rainbow_until = 0.0;
        self.frame_until = 0.0;
    }

    fn vibrate(&mut self, kind: VibeKind, label: &'static str) {
        self.vibrator.vibrate(kind);
        self.vibe_chip = Some((label, self.now + 0.9));
    }

    fn hue_for_heat(&self, heat: u32) -> (f32, bool) {
        let hue = tier_hue(heat);
        if hue < 0.0 {
            (self.fx.rainbow_hue, true)
        } else {
            (hue, false)
        }
    }

    fn display_text(&self) -> String {
        match &self.override_value {
            Some(v) => v.clone(),
            None => self.calc.value_line(),
        }
    }

    fn value_size(&self, text: &str) -> f32 {
        if self.calc.error {
            return 38.0;
        }
        let n = text.chars().count();
        if n <= 9 {
            52.0
        } else if n <= 13 {
            40.0
        } else if n <= 18 {
            31.0
        } else {
            24.0
        }
    }

    /// (left, centre_y, width, height, size) of the rendered value string.
    fn value_rect(&self, layout: &Layout) -> (f32, f32, f32, f32, f32) {
        let text = self.display_text();
        let size = self.value_size(&text);
        let w = text_width(&text, size);
        let right = layout.units_w - PAD_X - 6.0;
        (right - w, layout.value_baseline - size / 2.0, w, size, size)
    }

    fn value_sparks(
        &mut self,
        layout: &Layout,
        n: usize,
        power: f32,
        heat: u32,
        big: bool,
    ) {
        let (left, cy, w, h, _) = self.value_rect(layout);
        let (hue, rainbow) = self.hue_for_heat(heat);
        self.fx.spawn_from_value_rect(left, cy, w, h, n, power, hue, big, rainbow, false);
    }

    fn start_fly(&mut self, mode: FlyMode) {
        let (dur, land) = match mode {
            FlyMode::Digit => (0.38, 0.16),
            FlyMode::Mid => (0.43, 0.138),
            FlyMode::Result => (0.52, 0.166),
        };
        self.fly = Some(Fly { start: self.now, dur, land, mode });
    }

    fn start_sink(&mut self, big: bool) {
        let (dur, depth) = if big { (0.43, 5.0) } else { (0.30, 3.2) };
        self.sink = Some((self.now, dur, depth));
    }

    fn spawn_ripple(&mut self, x: f32, y: f32, heat: u32) {
        let (hue, _) = self.hue_for_heat(heat);
        let idx = self.ripple_cursor;
        self.ripple_cursor = (idx + 1) % MAX_RIPPLES;
        self.ripples[idx] = Ripple { x, y, start: self.now, hue, active: true };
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
                    self.cancel_presentation();
                    self.calc.reuse_result(&v);
                    self.hist_open = false;
                    self.audio.operator_sound(self.calc.heat.max(1));
                    self.vibrate(VibeKind::Tick, "VIBE TICK");
                    self.start_fly(FlyMode::Result);
                    let level = self.calc.heat.max(1);
                    self.schedule(0.166, Action::LandDigit { level });
                    return;
                }
            }
            self.hist_open = false;
        }

        let game = self.fx.breakout.running;

        if layout.bar_zone.contains(x, y) {
            self.cancel_presentation();
            let was_running = game;
            self.fx.breakout.press_bar(x, layout.units_w / 2.0);
            if !was_running {
                self.audio.operator_sound(self.calc.heat.max(1));
                self.vibrate(VibeKind::Tick, "VIBE TICK");
            }
            return;
        }

        if layout.sound_zone.contains(x, y) {
            if !game {
                self.cancel_presentation();
                self.sound_on = !self.sound_on;
                self.sound_dirty = true;
                self.audio.set_enabled(self.sound_on);
                if self.sound_on {
                    self.audio.key_sound('5', self.calc.heat.max(1), 0.5);
                }
                self.vibrate(VibeKind::TickWeak, "VIBE TICK");
            }
            return;
        }

        for i in 0..KEY_COUNT {
            if layout.keys[i].contains(x, y) {
                if game {
                    if KEY_DEFS[i].key == Key::Clear {
                        self.cancel_presentation();
                        self.fx.breakout.stop();
                        self.pressed[i] = 1.0;
                        self.audio.operator_sound(self.calc.heat.max(1));
                        self.vibrate(VibeKind::Tick, "VIBE TICK");
                    }
                } else {
                    self.route_key(i, layout);
                }
                return;
            }
        }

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
        self.dirty = true;
    }

    /// Feed one key into the calculator (touch and ball hits share this
    /// path, exactly like the mockup's `routeKey`).
    pub fn route_key(&mut self, idx: usize, layout: &Layout) {
        self.cancel_presentation();
        self.pressed[idx] = 1.0;
        self.dirty = true;
        let key = KEY_DEFS[idx].key;
        let ev = match key {
            Key::Digit(d) => self.calc.press_digit(d),
            Key::Dot => self.calc.press_digit('.'),
            Key::Op(op) => self.calc.press_operator(op),
            Key::Equals => self.calc.press_equals(),
            Key::Clear => self.calc.press_clear(),
            Key::Backspace => self.calc.press_backspace(),
            Key::Percent => self.calc.press_percent(),
            Key::Sqrt => self.calc.press_sqrt(),
            Key::Hist => {
                self.hist_open = !self.hist_open;
                CalcEvent::Changed
            }
        };
        self.fx.pitch_stage = self.calc.pitch_stage;
        self.fx.progress = self.calc.heat;
        self.audio.set_pitch_stage(self.calc.pitch_stage);
        let kr = layout.keys[idx];
        self.spawn_ripple(kr.cx(), kr.cy(), self.calc.heat.max(1));

        match ev {
            CalcEvent::Digit { level, accepted } => {
                let d = match key {
                    Key::Digit(d) => d,
                    _ => '.',
                };
                self.audio.key_sound(d, level, if accepted { 0.9 } else { 0.35 });
                self.vibrate(VibeKind::TickWeak, "VIBE TICK");
                if accepted {
                    self.start_fly(FlyMode::Digit);
                    self.schedule(0.16, Action::LandDigit { level });
                }
            }
            CalcEvent::Operator { level, mid } => {
                self.audio.operator_sound(level);
                self.vibrate(VibeKind::Tick, "VIBE TICK");
                match mid {
                    Some(mid) => {
                        self.mid_active = true;
                        self.override_expr = Some(format!("{} =", fmt_expr(&mid.before)));
                        self.override_value = Some(match &mid.repeat {
                            Some(plan) => fmt_num_str(&plan.value_at(0)),
                            None => fmt_num_str(&mid.value),
                        });
                        self.start_fly(FlyMode::Mid);
                        self.schedule(0.138, Action::LandMid { mid, level });
                    }
                    None => {
                        self.start_fly(FlyMode::Digit);
                        self.schedule(0.16, Action::LandDigit { level });
                    }
                }
            }
            CalcEvent::Result {
                value,
                expr,
                repeating,
                repdigit,
                heat,
                repeat,
                simple_addition,
            } => {
                self.audio.operator_sound(heat.max(1));
                self.vibrate(VibeKind::Tick, "VIBE TICK");
                let data = ResultData {
                    value,
                    expr,
                    repeating,
                    repdigit,
                    heat,
                    repeat,
                    simple_addition,
                };
                self.start_result(data);
            }
            CalcEvent::SqrtResult { value, repdigit } => {
                self.audio.operator_sound(self.calc.heat.max(1));
                self.vibrate(VibeKind::Tick, "VIBE TICK");
                let data = ResultData {
                    value,
                    expr: self.calc.last_expr.clone(),
                    repeating: false,
                    repdigit,
                    heat: self.calc.heat.max(5),
                    repeat: None,
                    simple_addition: false,
                };
                self.start_result(data);
            }
            CalcEvent::SqrtSegment { level } | CalcEvent::Percent { level } => {
                self.audio.operator_sound(level);
                self.vibrate(VibeKind::Tick, "VIBE TICK");
                self.start_fly(FlyMode::Digit);
                self.schedule(0.16, Action::LandDigit { level });
            }
            CalcEvent::Clear => {
                self.audio.operator_sound(1);
                self.vibrate(VibeKind::Tick, "VIBE TICK");
                self.start_fly(FlyMode::Digit);
                self.schedule(0.16, Action::LandDigit { level: 1 });
            }
            CalcEvent::Backspace => {
                self.audio.tone(ToneSpec::new(300.0, Wave::Triangle, 0.07, 0.10));
                self.vibrate(VibeKind::TickWeak, "VIBE TICK");
            }
            CalcEvent::Error => self.start_error(layout),
            CalcEvent::Changed => {
                self.audio.operator_sound(self.calc.heat.max(1));
                self.vibrate(VibeKind::TickWeak, "VIBE TICK");
            }
            CalcEvent::NoChange => {
                self.vibrate(VibeKind::TickWeak, "VIBE TICK");
            }
        }
    }

    fn start_result(&mut self, data: ResultData) {
        // Hit-stop at the contact moment; input stays live throughout.
        self.fx.hit_stop = 0.08;
        self.override_expr = Some(format!("{} =", fmt_expr(&data.expr)));
        // Never reveal the confirmed value first: ×÷ starts from its
        // repeat origin, payout counts up from zero.
        self.override_value = Some(if let Some(plan) = &data.repeat {
            fmt_num_str(&plan.value_at(0))
        } else if self.payout_waves(&data) > 0 {
            "0".to_string()
        } else {
            let mut s = fmt_num_str(&data.value);
            if data.repeating {
                s.push('…');
            }
            s
        });
        self.start_fly(FlyMode::Result);
        self.schedule(0.166, Action::LandResult { data });
    }

    fn payout_waves(&self, data: &ResultData) -> u32 {
        if data.repeating {
            7
        } else if data.repdigit {
            3
        } else {
            let rd = digit_count(&data.value);
            if rd >= 8 {
                4 + (rd - 8).min(3)
            } else if data.simple_addition {
                4
            } else {
                0
            }
        }
    }

    fn start_error(&mut self, layout: &Layout) {
        self.override_value = None;
        self.override_expr = None;
        self.error_until = self.now + 0.38;
        self.flash = Some((self.now, 0.52, Color::rgba(0.45, 0.05, 0.05, 0.55)));
        self.start_sink(false);
        self.audio.error_sound();
        self.vibrate(VibeKind::QuickFall, "VIBE QUICK_FALL");
        self.fx.add_trauma(0.32);
        let (left, cy, w, h, _) = self.value_rect(layout);
        self.fx.spawn_from_value_rect(left, cy, w, h, 14, 0.8, 4.0, false, false, false);
    }

    fn start_impact(&mut self, text: String) {
        let size = self.value_size(&text);
        let w = text_width(&text, size);
        let geo = ImpactGeometry::generate((w / 2.0 + 26.0).min(190.0), size * 0.95);
        self.impact = Some((self.now, text, geo));
        self.audio.impact_snap();
        self.vibrate(VibeKind::ThudQuickRise, "VIBE THUD+RISE");
        self.fx.add_trauma(0.55);
    }

    fn start_scatter(&mut self, layout: &Layout) {
        self.keys_hidden = true;
        self.keys_fade_start = None;
        let (vx, vy) = (layout.units_w / 2.0, layout.value_baseline - 26.0);
        for i in 0..KEY_COUNT {
            let r = layout.keys[i];
            let dx = r.cx() - vx;
            let dy = r.cy() - vy;
            let len = (dx * dx + dy * dy).sqrt().max(1.0);
            let (ux, uy) = (dx / len, dy / len);
            let jitter = self.fx.rand01() - 0.5;
            let rz = jitter * 1.6;
            let rx = (self.fx.rand01() - 0.5) * 2.4;
            let ry = (self.fx.rand01() - 0.5) * 2.8;
            let clone = &mut self.fx.scatter[i];
            clone.key_index = i as u8;
            clone.elapsed = 0.0;
            clone.duration = 0.845;
            clone.active = true;
            clone.states = [
                [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
                [ux * 130.0, uy * 100.0 - 46.0, 190.0, rz * 0.4, rx * 0.4, ry * 0.4, 1.05],
                [ux * 320.0, uy * 240.0 - 90.0, 430.0, rz, rx, ry, 1.10],
                [ux * 760.0, uy * 560.0 - 170.0, 920.0, rz * 1.9, rx * 1.9, ry * 1.9, 1.16],
            ];
        }
        self.audio
            .tone(ToneSpec::new(240.0, Wave::Sawtooth, 0.34, 0.10).with_freq_end(880.0));
        self.vibrate(VibeKind::Launch, "VIBE LAUNCH");
    }

    fn start_repeat(
        &mut self,
        plan: RepeatPlan,
        mid: bool,
        final_text: Option<String>,
        heat: u32,
    ) {
        let visual = plan.visual.max(1);
        let dur = plan.duration_ms as f32 / 1000.0;
        self.repeat_hud = Some((plan.op, 0, visual));
        for hit in 1..=visual {
            let delay = dur * hit as f32 / visual as f32;
            self.schedule(
                delay,
                Action::RepeatHit {
                    plan: plan.clone(),
                    hit,
                    mid,
                    final_text: final_text.clone(),
                    heat,
                },
            );
        }
    }

    fn celebrate(&mut self, data: ResultData, repdigit_flow: bool, layout: &Layout) {
        let heat = data.heat;
        let (hue, rainbow) = self.hue_for_heat(heat);
        self.glow_hue = hue;
        self.glow_until = self.now + 1.4;
        if rainbow {
            self.rainbow_until = self.now + 1.4;
            self.frame_until = self.now + 0.9;
            self.flash = Some((self.now, 0.70, hsl(self.fx.rainbow_hue, 95.0, 60.0, 0.35)));
        } else {
            self.flash = Some((self.now, 0.43, hsl(hue, 95.0, 60.0, 0.28)));
        }
        let trauma = if data.repeating || data.repdigit { 0.9 } else { 0.55 };
        self.fx.add_trauma(if heat >= 5 { trauma * 1.2 } else { trauma });
        let big = heat >= 7;
        self.value_sparks(layout, if big { 72 } else { 44 }, 1.6, heat, big);
        self.fx.spawn_particles(
            layout.units_w / 2.0,
            layout.value_baseline - 70.0,
            if big { 30 } else { 16 },
            1.3,
            hue,
            big,
            rainbow,
            false,
        );
        // QUICK_RISE + celebration triangle.
        self.audio
            .tone(ToneSpec::new(320.0, Wave::Sawtooth, 0.14, 0.14).with_freq_end(940.0));
        self.audio.tone(
            ToneSpec::new(progress_freq(heat) * 1.5, Wave::Triangle, 0.30, 0.16)
                .with_delay(0.05),
        );
        self.vibrate(VibeKind::ThudQuickRise, "VIBE THUD+RISE");

        if data.repeating {
            self.schedule(0.36, Action::SpecialPop);
            self.schedule(2.6, Action::SpecialOff);
        }

        let mut payout_delay = 0.0;
        if let Some(plan) = &data.repeat {
            let mut final_text = fmt_num_str(&data.value);
            if data.repeating {
                final_text.push('…');
            }
            payout_delay = plan.duration_ms as f32 / 1000.0 + 0.35;
            self.start_repeat(plan.clone(), false, Some(final_text), heat);
        }

        let waves = self.payout_waves(&data);
        if waves > 0 {
            let interval = if repdigit_flow { 0.032 } else { 0.074 };
            let start = self.now + payout_delay;
            self.payout = Some(PayoutState {
                data: data.clone(),
                start,
                dur: interval * waves as f32,
                repdigit_flow,
            });
            for wave in 1..=waves {
                self.schedule(
                    payout_delay + interval * wave as f32,
                    Action::PayoutWave { data: data.clone(), wave, waves },
                );
            }
            if data.simple_addition && !repdigit_flow {
                // Dense ticking at ×2.5 the wave rate (mockup default).
                let tick = interval / 2.5;
                let total = interval * waves as f32;
                let mut t = tick;
                while t < total {
                    self.schedule(
                        payout_delay + t,
                        Action::DenseTick { progress: t / total },
                    );
                    t += tick;
                }
            }
        } else if data.repeat.is_none() {
            self.override_value = None;
            self.override_expr = None;
        }
    }

    fn handle_action(&mut self, action: Action, layout: &Layout) {
        match action {
            Action::LandDigit { level } => {
                self.audio.landing_thud(false, false);
                self.vibrate(VibeKind::ThudLight, "VIBE THUD");
                self.start_sink(false);
                let (left, cy, w, _, size) = self.value_rect(layout);
                let (hue, rainbow) = self.hue_for_heat(level);
                self.fx.spawn_particles(
                    left + w - advance(size) / 2.0,
                    cy,
                    5,
                    0.8,
                    hue,
                    false,
                    rainbow,
                    false,
                );
            }
            Action::LandMid { mid, level } => {
                self.audio.landing_thud(false, true);
                self.vibrate(VibeKind::Thud, "VIBE THUD");
                self.start_sink(true);
                self.glow_hue = self.hue_for_heat(level).0;
                self.glow_until = self.now + 0.9;
                self.value_sparks(layout, 26, 1.1, level, false);
                self.fx.add_trauma(0.18);
                if is_repdigit(&mid.value) {
                    let text = fmt_num_str(&mid.value);
                    self.start_impact(text);
                    self.schedule(0.33, Action::MidCelebrate { mid, level });
                } else if let Some(plan) = &mid.repeat {
                    let dur = plan.duration_ms as f32 / 1000.0;
                    self.start_repeat(
                        plan.clone(),
                        true,
                        Some(fmt_num_str(&mid.value)),
                        level,
                    );
                    self.schedule(dur + 0.48, Action::MidClear);
                } else {
                    self.schedule(0.82, Action::MidClear);
                }
            }
            Action::MidCelebrate { mid, level } => {
                self.impact = None;
                self.glow_hue = self.hue_for_heat(10).0;
                self.glow_until = self.now + 1.2;
                self.rainbow_until = self.now + 1.2;
                self.frame_until = self.now + 0.9;
                self.flash =
                    Some((self.now, 0.6, hsl(self.fx.rainbow_hue, 95.0, 60.0, 0.32)));
                self.value_sparks(layout, 56, 1.5, 10, true);
                self.fx.add_trauma(0.7);
                self.audio.tone(
                    ToneSpec::new(320.0, Wave::Sawtooth, 0.14, 0.14).with_freq_end(940.0),
                );
                self.vibrate(VibeKind::ThudQuickRise, "VIBE THUD+RISE");
                if let Some(plan) = &mid.repeat {
                    let dur = plan.duration_ms as f32 / 1000.0;
                    self.start_repeat(
                        plan.clone(),
                        true,
                        Some(fmt_num_str(&mid.value)),
                        level,
                    );
                    self.schedule(dur + 0.48, Action::MidClear);
                } else {
                    self.schedule(0.82, Action::MidClear);
                }
            }
            Action::MidClear => {
                if self.mid_active {
                    self.mid_active = false;
                    self.override_value = None;
                    self.override_expr = None;
                    self.repeat_hud = None;
                    self.delta_pop = None;
                }
            }
            Action::LandResult { data } => {
                self.audio.landing_thud(true, false);
                self.start_sink(true);
                if data.repdigit {
                    let text = fmt_num_str(&data.value);
                    self.override_value = Some(text.clone());
                    self.start_impact(text);
                    self.schedule(0.30, Action::ImpactDone { data });
                } else {
                    self.celebrate(data, false, layout);
                }
            }
            Action::ImpactDone { data } => {
                self.impact = None;
                self.start_scatter(layout);
                self.schedule(0.845, Action::ScatterDone { data });
            }
            Action::ScatterDone { data } => {
                for clone in self.fx.scatter.iter_mut() {
                    clone.active = false;
                }
                // Serial order: top celebration only after the clones have
                // actually flown off; keys fade back after it.
                self.celebrate(data, true, layout);
                self.schedule(0.75, Action::RestoreKeys);
            }
            Action::RestoreKeys => {
                self.keys_fade_start = Some(self.now);
            }
            Action::Celebrate { data, repdigit_flow } => {
                self.celebrate(data, repdigit_flow, layout);
            }
            Action::PayoutWave { data, wave, waves } => {
                let last = wave >= waves;
                self.audio.payout_tick(wave as f32 / waves as f32, last);
                if last {
                    self.vibrate(VibeKind::PayoutTick, "VIBE THUD+RISE");
                    self.glow_until = self.now + 0.8;
                } else {
                    self.vibrate(VibeKind::Tick, "VIBE TICK");
                }
                self.value_sparks(layout, 10 + wave as usize * 3, 1.0, data.heat, false);
                self.fx.add_trauma(0.08);
            }
            Action::DenseTick { progress } => {
                self.audio.payout_tick(progress, false);
            }
            Action::RepeatHit { plan, hit, mid, final_text, heat } => {
                let visual = plan.visual.max(1);
                let hits = (hit * plan.chunk).min(plan.n);
                let prev_text = self.display_text();
                let last = hit >= visual;
                let text = if last {
                    final_text.clone().unwrap_or_else(|| fmt_num_str(&plan.value_at(hits)))
                } else {
                    fmt_num_str(&plan.value_at(hits))
                };
                let milestone = digit_count(&text) != digit_count(&prev_text);
                // Changed-digit flash (all digits on the final hit).
                let mut mask: u64 = 0;
                let prev: Vec<char> = prev_text.chars().collect();
                for (i, c) in text.chars().enumerate() {
                    if i >= 64 {
                        break;
                    }
                    let changed = last
                        || prev.get(prev.len().saturating_sub(text.chars().count()) + i)
                            != Some(&c);
                    if changed && c.is_ascii_digit() {
                        mask |= 1u64 << i;
                    }
                }
                self.digit_flash = Some((text.clone(), mask, self.now + 0.22));
                self.override_value = Some(text);
                self.delta_pop = Some((plan.delta_text(plan.chunk), self.now));
                self.repeat_hud = Some((plan.op, hit, visual));
                self.audio
                    .tick_sound(hit as f32 / visual as f32, milestone, last, mid);
                let ms: u64 = if last {
                    16
                } else if milestone {
                    15
                } else {
                    6
                };
                let amp: i32 = if last || milestone { 200 } else { 110 };
                self.vibrator.vibrate_pattern(&[ms], &[amp]);
                self.vibe_chip = Some(("VIBE TICK", self.now + 0.9));
                if milestone || last {
                    self.value_sparks(layout, if last { 30 } else { 14 }, 1.1, heat, last);
                    self.fx.add_trauma(if last { 0.3 } else { 0.16 });
                    self.start_sink(last);
                }
                if last {
                    self.schedule(0.30, Action::RepeatHide);
                }
            }
            Action::RepeatHide => {
                self.repeat_hud = None;
                self.delta_pop = None;
                self.digit_flash = None;
                if !self.mid_active && self.payout.is_none() {
                    self.override_value = None;
                    self.override_expr = None;
                }
            }
            Action::SpecialPop => {
                self.special_start = self.now;
                self.special_until = self.now + 2.24;
                self.audio.tone(
                    ToneSpec::new(progress_freq(9) * 2.0, Wave::Triangle, 0.4, 0.16),
                );
            }
            Action::SpecialOff => {
                self.special_until = 0.0;
            }
        }
    }

    fn process_actions(&mut self, layout: &Layout) {
        loop {
            let mut best: Option<usize> = None;
            let mut best_at = f32::INFINITY;
            for (i, slot) in self.queue.iter().enumerate() {
                if let Some(s) = slot {
                    if s.at <= self.now && s.at < best_at {
                        best_at = s.at;
                        best = Some(i);
                    }
                }
            }
            let Some(i) = best else { break };
            let scheduled = self.queue[i].take().unwrap();
            if scheduled.gen == self.gen {
                self.handle_action(scheduled.action, layout);
            }
        }
    }

    // ----------------------------------------------------------- update

    pub fn update(&mut self, dt: f32, layout: &Layout) {
        self.now += dt;
        for p in self.pressed.iter_mut() {
            *p = (*p - dt / 0.15).max(0.0);
        }
        self.fx.tick(dt);
        self.process_actions(layout);

        // Continuous count-up: the value is interpolated every frame, not
        // stepped per wave (waves only carry tick/vibration/sparks).
        if let Some(payout) = &self.payout {
            if self.now >= payout.start {
                let p = ((self.now - payout.start) / payout.dur.max(0.001)).clamp(0.0, 1.0);
                if payout.repdigit_flow {
                    let mut s = fmt_num_str(&payout.data.value);
                    if payout.data.repeating {
                        s.push('…');
                    }
                    self.override_value = Some(s);
                } else {
                    let e = ease_out_cubic(p);
                    self.override_value =
                        Some(fmt_num_str(&count_up_eased(&payout.data.value, e)));
                }
                if p >= 1.0 {
                    self.payout = None;
                    self.override_value = None;
                    self.override_expr = None;
                }
            }
        }

        if let Some(start) = self.keys_fade_start {
            if self.now - start >= 0.2 {
                self.keys_hidden = false;
                self.keys_fade_start = None;
            }
        }

        if !self.fx.breakout.running {
            return;
        }
        let geom = layout.game_geom();
        let keys = layout.game_keys();
        self.fx.breakout.update(dt, &geom, &keys);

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
                    self.audio.tone(
                        ToneSpec::new(880.0, Wave::Triangle, 0.16, 0.16)
                            .with_freq_end(1320.0),
                    );
                    self.vibrate(VibeKind::Item, "VIBE ITEM");
                    let px = self.fx.breakout.paddle_x;
                    let (hue, rainbow) = self.hue_for_heat(self.calc.heat.max(3));
                    self.fx.spawn_particles(
                        px,
                        layout.paddle_y - 10.0,
                        16,
                        1.0,
                        hue,
                        false,
                        rainbow,
                        false,
                    );
                }
                GameEvent::Launched => {
                    self.audio.tone(
                        ToneSpec::new(440.0, Wave::Sawtooth, 0.12, 0.10)
                            .with_freq_end(880.0),
                    );
                    self.vibrate(VibeKind::Launch, "VIBE LAUNCH");
                }
                GameEvent::Served => {
                    self.vibrate(VibeKind::TickWeak, "VIBE TICK");
                }
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------- draw

    fn fly_style(&self, mode: FlyMode, index: usize, count: usize) -> (f32, f32) {
        // (dx, uniform scale) for one character. Glyph shape is preserved:
        // translation and uniform scale only.
        let Some(fly) = self.fly else { return (0.0, 1.0) };
        let t = self.now - fly.start;
        if t < 0.0 || t > fly.dur {
            return (0.0, 1.0);
        }
        let is_new = mode != FlyMode::Digit || index + 1 == count;
        let (dist, amp) = match mode {
            FlyMode::Digit => (265.0, 11.0),
            FlyMode::Mid => (300.0, 12.0),
            FlyMode::Result => (340.0, 14.0),
        };
        if t < fly.land {
            if !is_new {
                return (0.0, 1.0);
            }
            let p = t / fly.land;
            let e = 1.0 - (1.0 - p).powi(4);
            (-dist * (1.0 - e), 1.0 + 0.10 * (1.0 - e))
        } else {
            let q = (t - fly.land) / (fly.dur - fly.land).max(0.001);
            if is_new {
                let dx = keyframe(
                    q,
                    &[(0.0, 0.0), (0.25, amp), (0.55, -amp * 0.8), (0.8, amp * 0.36), (1.0, 0.0)],
                );
                let scale = 1.0 + 0.06 * (1.0 - q) * (q * std::f32::consts::PI).sin();
                (dx, scale)
            } else {
                let dx = keyframe(q, &[(0.0, 0.0), (0.3, 7.0), (0.65, -2.5), (1.0, 0.0)]);
                (dx, 1.0)
            }
        }
    }

    fn sink_offset(&self) -> f32 {
        match self.sink {
            Some((start, dur, depth)) => {
                let q = (self.now - start) / dur;
                if !(0.0..=1.0).contains(&q) {
                    0.0
                } else {
                    keyframe(q, &[(0.0, 0.0), (0.3, depth), (0.7, -1.2), (1.0, 0.0)])
                }
            }
            None => 0.0,
        }
    }

    fn draw_key(&self, batch: &mut Batch, i: usize, r: Rect, alpha: f32) {
        let def = &KEY_DEFS[i];
        let press = self.pressed[i];
        // Key face may squash; the label only uniformly scales.
        let face = Rect {
            x: r.cx() - r.w * (1.0 - 0.04 * press) / 2.0,
            y: r.cy() - r.h * (1.0 - 0.07 * press) / 2.0,
            w: r.w * (1.0 - 0.04 * press),
            h: r.h * (1.0 - 0.07 * press),
        };
        let (mut fill, label_col) = match def.kind {
            KeyKind::Digit => (COL_KEY_DIGIT, COL_LABEL),
            KeyKind::Op => (COL_KEY_OP, COL_LABEL_OP),
            KeyKind::Util => {
                (COL_KEY_UTIL, if def.key == Key::Clear { COL_LABEL_C } else { COL_LABEL })
            }
            KeyKind::Eq => (COL_KEY_EQ, COL_LABEL),
        };
        // Equals anticipation pulse while an operation is pending.
        if def.key == Key::Equals && self.equals_pulse_active() {
            let pulse = 0.5 + 0.5 * (self.now * 6.0).sin();
            let (hue, _) = self.hue_for_heat(self.calc.heat.max(1));
            fill = mix(fill, hsl(hue, 95.0, 55.0, 1.0), 0.18 + 0.22 * pulse);
        }
        if press > 0.0 {
            fill = Color::rgba(
                (fill.r + 0.25 * press).min(1.0),
                (fill.g + 0.25 * press).min(1.0),
                (fill.b + 0.25 * press).min(1.0),
                1.0,
            );
        }
        batch.rounded_rect(face.x, face.y, face.w, face.h, 12.0, fill.with_alpha(alpha));
        let lsize = if def.key == Key::Hist {
            (r.h * 0.20).min(16.0)
        } else if def.key == Key::Backspace {
            (r.h * 0.34).min(24.0)
        } else {
            (r.h * 0.40).min(30.0)
        } * (1.0 - 0.03 * press);
        draw_text(
            batch,
            def.label,
            r.cx(),
            r.cy() + lsize * 0.5,
            lsize,
            label_col.with_alpha(alpha),
            Align::Center,
        );
    }

    fn draw_scatter_clone(&self, batch: &mut Batch, i: usize, layout: &Layout) {
        let clone = &self.fx.scatter[i];
        if !clone.active {
            return;
        }
        let pose = clone.pose();
        let r = layout.keys[i];
        let def = &KEY_DEFS[i];
        let (cx, cy) = (r.cx() + pose.tx, r.cy() + pose.ty);
        let hw = r.w / 2.0;
        let hh = r.h / 2.0;
        let depth = 13.0;
        // Cube corners, rotated rx/ry/rz, weak perspective from tz.
        let rot = |x: f32, y: f32, z: f32| -> (f32, f32, f32) {
            let (sx, cxr) = pose.rx.sin_cos();
            let (y1, z1) = (y * cxr - z * sx, y * sx + z * cxr);
            let (sy, cyr) = pose.ry.sin_cos();
            let (x2, z2) = (x * cyr + z1 * sy, -x * sy + z1 * cyr);
            let (sz, czr) = pose.rz.sin_cos();
            (x2 * czr - y1 * sz, x2 * sz + y1 * czr, z2)
        };
        let persp = 720.0 / (720.0 - pose.tz).max(120.0);
        let scale = pose.scale * persp;
        let mut pts = [(0.0f32, 0.0f32, 0.0f32); 8];
        for (idx, &(x, y, z)) in [
            (-hw, -hh, depth),
            (hw, -hh, depth),
            (hw, hh, depth),
            (-hw, hh, depth),
            (-hw, -hh, -depth),
            (hw, -hh, -depth),
            (hw, hh, -depth),
            (-hw, hh, -depth),
        ]
        .iter()
        .enumerate()
        {
            let (rx, ry, rz) = rot(x, y, z);
            pts[idx] = (cx + rx * scale, cy + ry * scale, rz);
        }
        let base = match def.kind {
            KeyKind::Digit => COL_KEY_DIGIT,
            KeyKind::Op => COL_KEY_OP,
            KeyKind::Util => COL_KEY_UTIL,
            KeyKind::Eq => COL_KEY_EQ,
        };
        // Faces: front, back, top, bottom, left, right with outward normals.
        let faces: [([usize; 4], (f32, f32, f32)); 6] = [
            ([0, 1, 2, 3], (0.0, 0.0, 1.0)),
            ([5, 4, 7, 6], (0.0, 0.0, -1.0)),
            ([4, 5, 1, 0], (0.0, -1.0, 0.0)),
            ([3, 2, 6, 7], (0.0, 1.0, 0.0)),
            ([4, 0, 3, 7], (-1.0, 0.0, 0.0)),
            ([1, 5, 6, 2], (1.0, 0.0, 0.0)),
        ];
        let light = (-0.42f32, -0.58f32, 0.70f32);
        let mut order: [(f32, usize); 6] = [(0.0, 0); 6];
        for (fi, (idxs, _)) in faces.iter().enumerate() {
            let avg_z = idxs.iter().map(|&k| pts[k].2).sum::<f32>() / 4.0;
            order[fi] = (avg_z, fi);
        }
        order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        for &(_, fi) in order.iter() {
            let (idxs, normal) = faces[fi];
            let n = rot(normal.0, normal.1, normal.2);
            let diffuse = (n.0 * light.0 + n.1 * light.1 + n.2 * light.2).clamp(-1.0, 1.0);
            let shade = 0.55 + 0.65 * diffuse.max(0.0);
            let col = Color::rgba(
                (base.r * shade + 0.10 * diffuse.max(0.0)).min(1.0),
                (base.g * shade + 0.10 * diffuse.max(0.0)).min(1.0),
                (base.b * shade + 0.12 * diffuse.max(0.0)).min(1.0),
                pose.opacity,
            );
            batch.quad_pts(
                [
                    (pts[idxs[0]].0, pts[idxs[0]].1),
                    (pts[idxs[1]].0, pts[idxs[1]].1),
                    (pts[idxs[2]].0, pts[idxs[2]].1),
                    (pts[idxs[3]].0, pts[idxs[3]].1),
                ],
                col,
            );
            if fi == 0 && n.2 > 0.25 {
                let lsize = (r.h * 0.40).min(30.0) * scale;
                draw_text(
                    batch,
                    def.label,
                    cx,
                    cy + lsize * 0.5,
                    lsize,
                    COL_LABEL.with_alpha(pose.opacity),
                    Align::Center,
                );
            }
        }
    }

    fn draw_impact(&self, batch: &mut Batch, layout: &Layout) -> bool {
        let Some((start, text, geo)) = &self.impact else { return false };
        let t = self.now - start;
        // 300ms total, three replacement flashes; between them the normal
        // screen shows. Never slowed down.
        let on = (0.0..0.07).contains(&t) || (0.11..0.18).contains(&t) || (0.22..0.30).contains(&t);
        if !on {
            return false;
        }
        batch.reset_shake();
        batch.rect(-40.0, -40.0, layout.units_w + 80.0, layout.units_h + 80.0, Color::rgb(0.0, 0.0, 0.0));
        let size = self.value_size(text);
        let w = text_width(text, size);
        let cx = layout.units_w - PAD_X - 6.0 - w / 2.0;
        let cy = layout.value_baseline - size / 2.0;
        let map = |p: (f32, f32)| (cx + (p.0 - 200.0) * 1.05, cy + (p.1 - 200.0) * 1.05);
        let white = Color::rgb(1.0, 1.0, 1.0);
        for bi in 0..geo.band_count {
            let mut pts = [(0.0f32, 0.0f32); 18];
            for k in 0..geo.band_lens[bi] {
                pts[k] = map(geo.bands[bi][k]);
            }
            batch.polygon((cx, cy), &pts[..geo.band_lens[bi]], white);
        }
        let mut star = [(0.0f32, 0.0f32); 152];
        for k in 0..geo.star_len {
            star[k] = map(geo.star[k]);
        }
        batch.polygon((cx, cy), &star[..geo.star_len], white);
        let mut core = [(0.0f32, 0.0f32); 26];
        for k in 0..26 {
            core[k] = map(geo.core[k]);
        }
        batch.polygon((cx, cy), &core, white);
        // Black silhouette digits with a jagged offset fringe.
        for (dx, dy) in [(2.5, 0.0), (-2.5, 0.0), (0.0, 2.5), (0.0, -2.5)] {
            draw_text(
                batch,
                text,
                cx + dx,
                layout.value_baseline + dy,
                size,
                Color::rgba(0.0, 0.0, 0.0, 0.55),
                Align::Center,
            );
        }
        draw_text(
            batch,
            text,
            cx,
            layout.value_baseline,
            size,
            Color::rgb(0.0, 0.0, 0.0),
            Align::Center,
        );
        true
    }

    pub fn draw(&self, batch: &mut Batch, layout: &Layout) {
        // Trauma² screen shake (hit areas never see this transform).
        let amp = self.fx.trauma * self.fx.trauma;
        batch.set_shake(
            (self.now * 91.0).sin() * 14.0 * amp,
            (self.now * 83.0).cos() * 11.0 * amp,
            (self.now * 77.0).sin() * 0.02 * amp,
        );
        batch.rect(-40.0, -40.0, layout.units_w + 80.0, layout.units_h + 80.0, COL_BG);

        let game = self.fx.breakout.running;
        let sink = self.sink_offset();

        // Display panel (sinks on landing; glyphs keep their shape).
        let d = layout.display;
        batch.rounded_rect(d.x, d.y + sink, d.w, d.h, 16.0, COL_PANEL_BG);
        if self.now < self.glow_until {
            let glow = hsl(self.glow_hue, 95.0, 60.0, 0.55);
            batch.rounded_rect(d.x - 2.0, d.y + sink - 2.0, d.w + 4.0, 3.0, 1.5, glow);
            batch.rounded_rect(d.x - 2.0, d.y + d.h + sink - 1.0, d.w + 4.0, 3.0, 1.5, glow);
        }

        let expr = match &self.override_expr {
            Some(e) => e.clone(),
            None => self.calc.expr_line(),
        };
        if !expr.is_empty() {
            draw_text(
                batch,
                &expr,
                layout.units_w - PAD_X - 6.0,
                layout.expr_baseline + sink,
                16.0,
                COL_EXPR,
                Align::Right,
            );
        }

        // Delta pop sits behind the value, never covering it.
        if let Some((text, start)) = &self.delta_pop {
            let q = (self.now - start) / 0.45;
            if q < 1.0 {
                let alpha = (1.0 - q).clamp(0.0, 1.0) * 0.85;
                let size = 30.0 * (0.8 + 0.35 * ease_out_cubic(q.min(0.4) / 0.4));
                draw_text(
                    batch,
                    text,
                    layout.units_w - PAD_X - 6.0,
                    layout.value_baseline - 62.0 - q * 16.0 + sink,
                    size,
                    hsl(self.glow_hue, 95.0, 68.0, alpha),
                    Align::Right,
                );
            }
        }

        // Value line with per-character fly / flash / rainbow styling.
        let value = self.display_text();
        let vsize = self.value_size(&value);
        let count = value.chars().count();
        let rainbow = self.now < self.rainbow_until;
        let glowing = self.now < self.glow_until;
        let special = self.now < self.special_until;
        let special_scale = if special {
            let q = ((self.now - self.special_start) / 0.5).clamp(0.0, 1.0);
            1.0 + 0.20 * (q * std::f32::consts::PI).sin()
        } else {
            1.0
        };
        let error_dx = if self.now < self.error_until {
            let q = 1.0 - (self.error_until - self.now) / 0.38;
            (self.now * 80.0).sin() * 4.0 * (1.0 - q)
        } else {
            0.0
        };
        let fly_mode = self.fly.map(|f| f.mode).unwrap_or(FlyMode::Digit);
        let flash = self.digit_flash.clone();
        let base_col = if self.calc.error {
            COL_ERROR
        } else if glowing {
            mix(COL_VALUE, hsl(self.glow_hue, 95.0, 72.0, 1.0), 0.55)
        } else {
            COL_VALUE
        };
        let draw_value = |batch: &mut Batch, ox: f32, oy: f32, alpha: f32| {
            draw_text_styled(
                batch,
                &value,
                layout.units_w - PAD_X - 6.0 + ox + error_dx,
                layout.value_baseline + sink + oy,
                vsize,
                Align::Right,
                |i, _c| {
                    let (dx, scale) = self.fly_style(fly_mode, i, count);
                    let mut col = base_col;
                    let mut sc = scale * special_scale;
                    if rainbow {
                        col = hsl(self.fx.rainbow_hue + i as f32 * 28.0, 95.0, 68.0, 1.0);
                    }
                    if let Some((ftext, mask, until)) = &flash {
                        if self.now < *until && *ftext == value && i < 64 && (mask >> i) & 1 == 1
                        {
                            col = hsl(45.0, 100.0, 68.0, 1.0);
                            sc *= 1.12;
                        }
                    }
                    CharStyle { dx, dy: 0.0, scale: sc, color: col.with_alpha(alpha) }
                },
            );
        };
        if glowing || special {
            // Glow / 3D extrusion copies behind the glyphs.
            let glow_col = hsl(self.glow_hue, 95.0, 60.0, 0.35);
            for (ox, oy) in [(3.0, 0.0), (-3.0, 0.0), (0.0, 3.0), (0.0, -3.0)] {
                draw_value(batch, ox, oy, 0.35);
            }
            let _ = glow_col;
            if special {
                for k in 1..=4 {
                    draw_value(batch, k as f32 * 2.2, k as f32 * 2.2, 0.18);
                }
            }
        }
        draw_value(batch, 0.0, 0.0, 1.0);

        // VIBE chip in its own band below the value (never over glyphs).
        if let Some((label, until)) = self.vibe_chip {
            if self.now < until {
                draw_text(
                    batch,
                    label,
                    PAD_X + 6.0,
                    layout.ceiling - 8.0 + sink,
                    11.0,
                    COL_EXPR.with_alpha(0.85),
                    Align::Left,
                );
            }
        }

        // Keys / scatter clones.
        if self.keys_hidden {
            for i in 0..KEY_COUNT {
                self.draw_scatter_clone(batch, i, layout);
            }
            if let Some(start) = self.keys_fade_start {
                let alpha = ((self.now - start) / 0.2).clamp(0.0, 1.0);
                for i in 0..KEY_COUNT {
                    self.draw_key(batch, i, layout.keys[i], alpha);
                }
            }
        } else if game {
            let rects = layout.game_rects();
            for i in 0..KEY_COUNT {
                self.draw_key(batch, i, rects[i], 1.0);
            }
        } else {
            for i in 0..KEY_COUNT {
                self.draw_key(batch, i, layout.keys[i], 1.0);
            }
        }

        // Key-press ripples (fixed pool).
        for ripple in self.ripples.iter() {
            if !ripple.active {
                continue;
            }
            let q = (self.now - ripple.start) / 0.45;
            if q >= 1.0 {
                continue;
            }
            let r = 12.0 + q * 46.0;
            batch.circle(ripple.x, ripple.y, r, hsl(ripple.hue, 95.0, 65.0, 0.16 * (1.0 - q)));
        }

        // History overlay (non-modal; other keys still act and close it).
        if self.hist_open {
            let p = layout.hist_panel;
            batch.rounded_rect(p.x, p.y, p.w, p.h, 14.0, COL_PANEL);
            draw_text(batch, "HISTORY", p.x + 14.0, p.y + 30.0, 15.0, COL_EXPR, Align::Left);
            if self.calc.history.is_empty() {
                draw_text(
                    batch,
                    "NO HISTORY",
                    p.cx(),
                    p.y + 92.0,
                    16.0,
                    COL_EXPR,
                    Align::Center,
                );
            } else {
                for i in 0..self.calc.history.len().min(8) {
                    let row = layout.hist_row(i);
                    let h = &self.calc.history[i];
                    let mut line = format!(
                        "{} = {}",
                        fmt_expr(&h.expr),
                        fmt_num_str(&h.result)
                    );
                    if h.repeating {
                        line.push('…');
                    }
                    draw_text(batch, &line, row.x + 8.0, row.y + 22.0, 15.0, COL_LABEL, Align::Left);
                }
            }
        }

        // Resident bar / paddle and waiting ball (visible while idle).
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
            for i in 0..MAX_BALLS {
                if bo.balls.is_active(i) {
                    let b = bo.balls.get(i);
                    batch.circle(b.x, b.y, BALL_R, COL_BALL);
                }
            }
            for i in 0..MAX_ITEMS {
                if bo.items.is_active(i) {
                    let it = bo.items.get(i);
                    let col = item_color(it.kind);
                    batch.rounded_rect(it.x - 20.0, it.y - 10.0, 40.0, 20.0, 10.0, col.with_alpha(0.92));
                    draw_text(
                        batch,
                        item_label(it),
                        it.x,
                        it.y + 3.6,
                        10.0,
                        Color::rgb(0.05, 0.06, 0.09),
                        Align::Center,
                    );
                }
            }
            if bo.has_waiting_ball() {
                draw_text(
                    batch,
                    "TAP TO LAUNCH",
                    layout.units_w / 2.0,
                    layout.bar_zone.y - 12.0,
                    13.0,
                    COL_EXPR,
                    Align::Center,
                );
            }
            if bo.combo >= 2 {
                let label = format!("COMBO {}", bo.combo);
                draw_text(
                    batch,
                    &label,
                    PAD_X,
                    layout.bar_zone.y - 12.0,
                    13.0,
                    Color::rgb(1.0, 0.85, 0.35),
                    Align::Left,
                );
            }
        } else {
            batch.circle(
                paddle_cx,
                layout.paddle_y - BALL_R,
                BALL_R,
                COL_BALL.with_alpha(0.45),
            );
        }

        // Repeat HUD.
        if let Some((op, hit, visual)) = self.repeat_hud {
            let sym = if op == '*' { "×" } else { "÷" };
            let label = format!("{} {}/{}", sym, hit, visual);
            draw_text(
                batch,
                &label,
                layout.units_w - PAD_X,
                layout.bar_zone.y - 12.0,
                13.0,
                hsl(self.glow_hue, 95.0, 70.0, 0.95),
                Align::Right,
            );
        }

        // SOUND row.
        draw_text(batch, "SOUND", PAD_X, layout.sound_baseline, 14.0, COL_EXPR, Align::Left);
        let track_x = layout.units_w - PAD_X - 48.0;
        let track_y = layout.sound_zone.y + 6.0;
        batch.rounded_rect(
            track_x,
            track_y,
            48.0,
            24.0,
            12.0,
            if self.sound_on { COL_SWITCH_ON } else { COL_SWITCH_OFF },
        );
        let knob_x = track_x + if self.sound_on { 36.0 } else { 12.0 };
        batch.circle(knob_x, track_y + 12.0, 9.0, Color::rgb(0.95, 0.96, 1.0));

        // Particles (pooled sparks, HSL colours).
        for i in 0..MAX_PARTICLES {
            if self.fx.particles.is_active(i) {
                let p = self.fx.particles.get(i);
                let a = p.life.clamp(0.0, 1.0);
                if a > 0.0 {
                    batch.circle(
                        p.x,
                        p.y,
                        p.size * (0.4 + 0.6 * a),
                        hsl(p.hue, p.saturation, p.lightness, a),
                    );
                }
            }
        }

        batch.reset_shake();

        // Full-screen flash and rainbow frame (inset glow at the edges).
        if let Some((start, dur, col)) = self.flash {
            let q = (self.now - start) / dur;
            if q < 1.0 {
                batch.rect(
                    0.0,
                    0.0,
                    layout.units_w,
                    layout.units_h,
                    col.with_alpha(col.a * (1.0 - q)),
                );
            }
        }
        if self.now < self.frame_until {
            for k in 0..4 {
                let inset = k as f32 * 3.0;
                let col = hsl(
                    self.fx.rainbow_hue + k as f32 * 40.0,
                    95.0,
                    60.0,
                    0.55 - k as f32 * 0.12,
                );
                batch.rect(inset, inset, layout.units_w - 2.0 * inset, 3.0, col);
                batch.rect(
                    inset,
                    layout.units_h - inset - 3.0,
                    layout.units_w - 2.0 * inset,
                    3.0,
                    col,
                );
                batch.rect(inset, inset, 3.0, layout.units_h - 2.0 * inset, col);
                batch.rect(
                    layout.units_w - inset - 3.0,
                    inset,
                    3.0,
                    layout.units_h - 2.0 * inset,
                    col,
                );
            }
        }

        // Impact frame replaces the whole screen while flashing.
        self.draw_impact(batch, layout);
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

    fn key_idx(label: &str) -> usize {
        KEY_DEFS.iter().position(|d| d.label == label).unwrap()
    }

    fn press(app: &mut App, layout: &Layout, labels: &[&str]) {
        for label in labels {
            app.route_key(key_idx(label), layout);
        }
    }

    fn run(app: &mut App, layout: &Layout, seconds: f32) {
        let steps = (seconds / 0.01) as usize;
        for _ in 0..steps {
            app.update(0.01, layout);
        }
    }

    #[test]
    fn layout_matches_latest_game_dimensions() {
        let layout = Layout::compute(DESIGN_W, DESIGN_H);
        assert_eq!(layout.units_w, 420.0);
        assert!((layout.units_h - 933.3333).abs() < 0.01);
        assert!((layout.paddle_y - layout.keys_bottom - BAR_GAP).abs() < 0.01);
        let game = layout.game_rects();
        let i = key_idx("7");
        assert!((game[i].w - layout.keys[i].w * GAME_KEY_SCALE).abs() < 0.01);
        assert!((game[i].h - layout.keys[i].h * GAME_KEY_SCALE).abs() < 0.01);
        // Packed upward: the last row sits far above its normal position,
        // leaving the freed space to the paddle side.
        let zero = key_idx("0");
        assert!(game[zero].y < layout.keys[zero].y - 120.0);
        // Row gap after packing is KEY_GAP + 6.
        let row2 = game[key_idx("7")].y;
        let row3 = game[key_idx("4")].y;
        let expected = layout.row_h * GAME_KEY_SCALE + KEY_GAP + PACK_ROW_GAP_EXTRA;
        assert!((row3 - row2 - expected).abs() < 0.01);
    }

    #[test]
    fn repeat_never_reveals_answer_before_last_hit() {
        let layout = Layout::compute(DESIGN_W, DESIGN_H);
        let mut app = App::new();
        press(&mut app, &layout, &["5", "×", "5", "="]);
        assert_eq!(app.display_text(), "0");
        run(&mut app, &layout, 0.30);
        assert_ne!(app.display_text(), "25", "answer must arrive at the last hit");
        run(&mut app, &layout, 1.0);
        assert_eq!(app.display_text(), "25");
        assert!(app.override_value.is_none());
    }

    #[test]
    fn repdigit_runs_impact_scatter_celebration_restore_in_series() {
        let layout = Layout::compute(DESIGN_W, DESIGN_H);
        let mut app = App::new();
        press(&mut app, &layout, &["7", "7", "7", "="]);
        run(&mut app, &layout, 0.20);
        assert!(app.impact.is_some(), "impact frame after landing");
        run(&mut app, &layout, 0.30);
        assert!(app.impact.is_none());
        assert!(app.keys_hidden, "scatter clones replace the real keys");
        run(&mut app, &layout, 1.8);
        assert!(!app.keys_hidden || app.keys_fade_start.is_some());
        run(&mut app, &layout, 1.0);
        assert!(!app.keys_hidden, "keys fade back in");
        assert_eq!(app.display_text(), "777");
        assert!(app.override_value.is_none());
    }

    #[test]
    fn new_input_cuts_payout_and_settles() {
        let layout = Layout::compute(DESIGN_W, DESIGN_H);
        let mut app = App::new();
        press(
            &mut app,
            &layout,
            &["1", "2", "3", "4", "5", "6", "7", "8", "+", "1", "1", "1", "1", "1", "1", "1", "1", "="],
        );
        run(&mut app, &layout, 0.35);
        assert!(app.payout.is_some(), "big result pays out in waves");
        app.route_key(key_idx("9"), &layout);
        assert!(app.payout.is_none());
        assert!(app.override_value.is_none());
        assert_eq!(app.calc.expr, "9");
    }

    #[test]
    fn mid_result_collapses_and_clears() {
        let layout = Layout::compute(DESIGN_W, DESIGN_H);
        let mut app = App::new();
        press(&mut app, &layout, &["2", "+", "3", "+"]);
        assert!(app.mid_active);
        assert_eq!(app.display_text(), "5");
        run(&mut app, &layout, 1.2);
        assert!(!app.mid_active);
        press(&mut app, &layout, &["4", "="]);
        run(&mut app, &layout, 1.0);
        assert_eq!(app.display_text(), "9");
    }

    #[test]
    fn static_screen_needs_no_frames() {
        let layout = Layout::compute(DESIGN_W, DESIGN_H);
        let mut app = App::new();
        assert!(app.needs_frame(), "first frame is always drawn");
        app.frame_presented();
        assert!(!app.needs_frame(), "idle screen is not redrawn");

        press(&mut app, &layout, &["5", "+"]);
        app.frame_presented();
        run(&mut app, &layout, 3.0);
        assert!(app.needs_frame(), "= pulses while an operation is pending");

        press(&mut app, &layout, &["3", "="]);
        run(&mut app, &layout, 0.05);
        app.frame_presented();
        assert!(app.needs_frame(), "result presentation still running");

        run(&mut app, &layout, 6.0);
        app.frame_presented();
        assert_eq!(app.display_text(), "8");
        assert!(!app.needs_frame(), "rendering stops once everything settles");
    }
}
