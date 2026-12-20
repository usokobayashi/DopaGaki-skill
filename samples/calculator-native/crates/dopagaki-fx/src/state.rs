//! Effect and game state machines (state + update only, no drawing).
//!
//! Everything here is plain data updated with a fixed `dt`; rendering reads
//! this state but never mutates it. All transient objects (particles, items,
//! balls, scattered key clones) come from [`crate::pool::Pool`]s sized at
//! startup, so a frame performs zero heap allocation.

use crate::pool::Pool;

/// Maximum simultaneous particles (sparks). The mockup's bursts stay well
/// below this; the cap replaces unbounded DOM node creation.
pub const MAX_PARTICLES: usize = 320;
/// Maximum falling bonus items in the breakout game.
pub const MAX_ITEMS: usize = 16;
/// Maximum simultaneous balls in the breakout game (multiball cap).
pub const MAX_BALLS: usize = 5;
/// Keypad size (4 columns × 6 rows in the mockup layout, 22 keys total:
/// `=` spans two rows and `0` spans two columns).
pub const KEY_COUNT: usize = 22;

/// Ball radius in design units (mockup latest: diameter 13, so radius 6.5).
pub const BALL_R: f32 = 6.5;
/// Game-mode key shrink (mockup latest: 0.60, packed toward the display).
pub const GAME_KEY_SCALE: f32 = 0.60;
/// Extra vertical row gap while packed (mockup: PACK_ROW_GAP_EXTRA = 6).
pub const PACK_ROW_GAP_EXTRA: f32 = 6.0;
/// Distance from keypad bottom to the bar (mockup latest: BAR_GAP = 44).
pub const BAR_GAP: f32 = 44.0;
/// Falling-item acceleration / terminal speed after the mockup slow-down.
pub const ITEM_FALL_ACCEL: f32 = 430.0;
pub const ITEM_FALL_MAX: f32 = 310.0;
/// Extra horizontal catch tolerance around the paddle.
pub const ITEM_CATCH_EXTRA: f32 = 22.0;
/// Ball speed in design units per second; constant, as in the mockup.
pub const BALL_SPEED: f32 = 330.0;
/// Paddle width at scale 1.0 (mockup: 84 design units), height 12.
pub const PADDLE_W: f32 = 84.0;
pub const PADDLE_H: f32 = 12.0;
/// Paddle growth per caught wide item, and its ceiling.
pub const PADDLE_SCALE_STEP: f32 = 0.5;
pub const PADDLE_SCALE_MAX: f32 = 3.0;
/// Item spawn chance on a key hit (mockup rule: 2%).
pub const ITEM_DROP_CHANCE: f32 = 0.02;

#[derive(Clone, Copy, Default)]
pub struct Particle {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    /// Remaining life in seconds; <= 0 retires the particle.
    pub life: f32,
    pub max_life: f32,
    pub size: f32,
    /// Hue bucket index into the grade palette (blue→green→red→gold→rainbow).
    pub grade: u8,
    /// Exact HSL colour from the mockup particle grammar.
    pub hue: f32,
    pub saturation: f32,
    pub lightness: f32,
    /// Life decay per second; `life` itself is normalised to 1 at spawn.
    pub decay: f32,
}

/// Item kinds: the classic breakout trio (decided 2026-12-09 — items never
/// touch the calculated value).
pub mod item_kind {
    /// Paddle grows to 1.5×; lasts until every ball is lost.
    pub const WIDE: u8 = 0;
    /// Every flying ball splits in two (cap [`super::MAX_BALLS`]).
    pub const SPLIT: u8 = 1;
    /// Two extra balls are launched from the paddle.
    pub const LAUNCH2: u8 = 2;
}

#[derive(Clone, Copy, Default)]
pub struct Item {
    pub x: f32,
    pub y: f32,
    pub vy: f32,
    /// One of [`item_kind`] (0 = wide, 1 = split, 2 = launch two).
    pub kind: u8,
    /// Wide items only: the paddle scale after catching it, shown on the
    /// item's label. Fixed at spawn so the label never changes mid-fall.
    pub bar_scale: f32,
    pub active_fall: bool,
}

/// One ball. Inactive slots are pooled; a ball is either resting on the
/// paddle (`flying == false`, waiting for the launch tap) or in flight.
#[derive(Clone, Copy)]
pub struct Ball {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub flying: bool,
    /// Index of the key this ball is currently touching, or -1. A key is
    /// only input once per contact (the mockup's `lastKey` rule).
    pub last_key: i32,
}

impl Default for Ball {
    fn default() -> Self {
        Ball { x: 0.0, y: 0.0, vx: 0.0, vy: 0.0, flying: false, last_key: -1 }
    }
}

/// Play-field geometry handed in by the renderer each frame. Coordinates
/// are design units, y growing downward (screen coordinates).
#[derive(Clone, Copy)]
pub struct GameGeom {
    pub left: f32,
    pub right: f32,
    /// Ceiling: the bottom edge of the display area. The ball never goes
    /// above the calculation result.
    pub top: f32,
    pub bottom: f32,
    pub paddle_y: f32,
    pub paddle_h: f32,
    pub ball_r: f32,
}

/// A key's collision rectangle during the game (already shrunk to 0.60 and packed upward
/// about its centre by the layout side). `input == false` keys (C, ⌫,
/// HIST) bounce the ball but are never input by it, as in the mockup.
#[derive(Clone, Copy)]
pub struct KeyRect {
    pub cx: f32,
    pub cy: f32,
    pub hw: f32,
    pub hh: f32,
    pub index: u8,
    pub input: bool,
}

/// Events the breakout game raises for the app layer to act on.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum GameEvent {
    #[default]
    None,
    /// The ball touched an inputtable key; the app feeds it to the
    /// calculator exactly like a touch.
    KeyHit(u8),
    /// An item was caught by the paddle and its effect applied.
    ItemCaught(u8),
    /// An item fell past the paddle and vanished.
    ItemMissed,
    /// The last flying ball was lost; a waiting ball is back on the paddle
    /// (and the wide-paddle bonus has expired).
    Served,
    /// A waiting ball was launched.
    Launched,
}

const MAX_EVENTS: usize = 16;

/// Breakout ("block-kuzushi") game state.
///
/// Rules (mockup spec, latest revision): the resident bar itself is the
/// mode switch — pressing it starts the game, pressing again launches.
/// The paddle follows the finger. Balls hit keys to input them; keys are
/// never destroyed. Only the bottom is open. Items drop on 2% of key hits
/// (only while fewer than two balls are active), fall straight down, and
/// take effect only when caught by the paddle.
pub struct BreakoutState {
    pub running: bool,
    pub balls: Pool<Ball, MAX_BALLS>,
    pub paddle_x: f32,
    pub paddle_target_x: f32,
    /// Paddle width multiplier (1.0 = normal; the wide item sets 1.5).
    pub paddle_scale: f32,
    /// Combo counter: grows when the value changes again within 5 s.
    pub combo: u32,
    /// Seconds since the last value change (for the 5 s combo window).
    pub since_value_change: f32,
    pub items: Pool<Item, MAX_ITEMS>,
    rng: u32,
    events: [GameEvent; MAX_EVENTS],
    event_len: usize,
}

impl BreakoutState {
    pub fn new() -> Self {
        BreakoutState {
            running: false,
            balls: Pool::new(),
            paddle_x: 0.0,
            paddle_target_x: 0.0,
            paddle_scale: 1.0,
            combo: 0,
            since_value_change: f32::INFINITY,
            items: Pool::new(),
            rng: 0x9E37_79B9,
            events: [GameEvent::None; MAX_EVENTS],
            event_len: 0,
        }
    }

    /// Reseed the item-drop RNG (tests use this for determinism).
    pub fn seed_rng(&mut self, seed: u32) {
        self.rng = if seed == 0 { 0x9E37_79B9 } else { seed };
    }

    fn next_rand(&mut self) -> u32 {
        // xorshift32; the game needs no cryptographic randomness.
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    fn rand01(&mut self) -> f32 {
        (self.next_rand() >> 8) as f32 / (1u32 << 24) as f32
    }

    fn push_event(&mut self, ev: GameEvent) {
        if self.event_len < MAX_EVENTS {
            self.events[self.event_len] = ev;
            self.event_len += 1;
        }
    }

    /// Drain pending events, oldest first.
    pub fn take_events(&mut self, mut f: impl FnMut(GameEvent)) {
        for i in 0..self.event_len {
            f(self.events[i]);
        }
        self.event_len = 0;
    }

    pub fn active_ball_count(&self) -> usize {
        self.balls.active_count()
    }

    pub fn flying_ball_count(&self) -> usize {
        let mut n = 0;
        for i in 0..MAX_BALLS {
            if self.balls.is_active(i) && self.balls.get(i).flying {
                n += 1;
            }
        }
        n
    }

    fn waiting_ball(&self) -> Option<usize> {
        for i in 0..MAX_BALLS {
            if self.balls.is_active(i) && !self.balls.get(i).flying {
                return Some(i);
            }
        }
        None
    }

    pub fn has_waiting_ball(&self) -> bool {
        self.waiting_ball().is_some()
    }

    /// Start the game with the paddle centred at `paddle_x`: one ball
    /// resting on the paddle, waiting for the launch press.
    pub fn start(&mut self, paddle_x: f32) {
        self.running = true;
        self.balls.clear();
        self.items.clear();
        self.paddle_x = paddle_x;
        self.paddle_target_x = paddle_x;
        self.paddle_scale = 1.0;
        self.combo = 0;
        self.since_value_change = f32::INFINITY;
        self.event_len = 0;
        self.serve();
    }

    pub fn stop(&mut self) {
        self.running = false;
        self.balls.clear();
        self.items.clear();
        self.event_len = 0;
    }

    /// Put a fresh waiting ball on the paddle. Also expires the wide
    /// bonus: it lasts only until every ball has been lost.
    fn serve(&mut self) {
        self.paddle_scale = 1.0;
        if self.balls.active_count() == 0 {
            if let Some(idx) = self.balls.spawn() {
                let b = self.balls.get_mut(idx);
                b.flying = false;
                b.x = self.paddle_x;
                b.vx = 0.0;
                b.vy = 0.0;
                b.last_key = -1;
            }
        }
    }

    /// The bar was pressed. When the game is off this starts it (the app
    /// passes the bar's current centre); when a ball is waiting this
    /// launches it. The paddle target also moves to the press point so
    /// starting and steering are one seamless gesture, as in the mockup.
    pub fn press_bar(&mut self, x: f32, paddle_center: f32) {
        if !self.running {
            self.start(paddle_center);
            self.paddle_target_x = x;
            return;
        }
        self.paddle_target_x = x;
        self.launch_waiting();
    }

    /// Launch the waiting ball, if any, at a slight random angle.
    pub fn launch_waiting(&mut self) {
        if let Some(idx) = self.waiting_ball() {
            let spread = (self.rand01() * 2.0 - 1.0) * 18.0_f32.to_radians();
            let b = self.balls.get_mut(idx);
            b.flying = true;
            b.vx = BALL_SPEED * spread.sin();
            b.vy = -BALL_SPEED * spread.cos();
            self.push_event(GameEvent::Launched);
        }
    }

    pub fn set_paddle_target(&mut self, x: f32) {
        self.paddle_target_x = x;
    }

    pub fn paddle_width(&self) -> f32 {
        PADDLE_W * self.paddle_scale
    }

    /// Register a value change (a key hit that actually changed the value).
    pub fn on_value_changed(&mut self) {
        if self.since_value_change <= 5.0 {
            self.combo += 1;
        } else {
            self.combo = 0;
        }
        self.since_value_change = 0.0;
    }

    pub fn tick_timers(&mut self, dt: f32) {
        if self.running {
            self.since_value_change += dt;
            if self.combo > 0 && self.since_value_change > 5.0 {
                self.combo = 0;
            }
        }
    }

    /// Advance the whole game by `dt` seconds. `keys` are the game's
    /// (shrunk) key rectangles for this frame.
    pub fn update(&mut self, dt: f32, geom: &GameGeom, keys: &[KeyRect]) {
        if !self.running {
            return;
        }
        // Paddle: ease toward the finger almost without lag (mockup rule),
        // clamped so its centre never leaves the field.
        let pw = self.paddle_width();
        let k = (dt * 30.0).min(1.0);
        self.paddle_x += (self.paddle_target_x - self.paddle_x) * k;
        let min_x = geom.left + pw / 2.0 + 2.0;
        let max_x = geom.right - pw / 2.0 - 2.0;
        self.paddle_x = self.paddle_x.clamp(min_x, max_x);

        // Substep so a fast ball cannot tunnel through a key at low fps.
        let steps = ((dt / (1.0 / 120.0)).ceil() as usize).clamp(1, 4);
        let sdt = dt / steps as f32;
        for _ in 0..steps {
            self.step_balls(sdt, geom, keys);
        }
        self.step_items(dt, geom);
    }

    fn step_balls(&mut self, dt: f32, geom: &GameGeom, keys: &[KeyRect]) {
        let r = geom.ball_r;
        let mut lost_any = false;
        for i in 0..MAX_BALLS {
            if !self.balls.is_active(i) {
                continue;
            }
            // Copy out, integrate, write back: collision handling below
            // may spawn items, which borrows `self` again.
            let mut b = *self.balls.get(i);
            if !b.flying {
                b.x = self.paddle_x;
                b.y = geom.paddle_y - r - 2.0;
                *self.balls.get_mut(i) = b;
                continue;
            }
            b.x += b.vx * dt;
            b.y += b.vy * dt;
            // Walls: left, right and the ceiling (display bottom edge)
            // bounce; only the bottom is open.
            if b.x < geom.left + r {
                b.x = geom.left + r;
                b.vx = b.vx.abs();
            }
            if b.x > geom.right - r {
                b.x = geom.right - r;
                b.vx = -b.vx.abs();
            }
            if b.y < geom.top + r {
                b.y = geom.top + r;
                b.vy = b.vy.abs();
            }
            // Paddle: the bounce angle depends on where the ball lands.
            let pw = self.paddle_width();
            if b.vy > 0.0
                && b.y + r >= geom.paddle_y
                && b.y - r <= geom.paddle_y + geom.paddle_h
                && (b.x - self.paddle_x).abs() <= pw / 2.0 + r
            {
                let off = ((b.x - self.paddle_x) / (pw / 2.0)).clamp(-1.0, 1.0);
                let ang = (-90.0 + off * 60.0).to_radians();
                b.vx = ang.cos() * BALL_SPEED;
                b.vy = ang.sin() * BALL_SPEED;
                b.y = geom.paddle_y - r - 1.0;
            }
            *self.balls.get_mut(i) = b;
            self.collide_keys(i, geom, keys);
            // Bottom: the ball is lost. With several balls in play the
            // others keep flying; only the last one returns to the paddle.
            if self.balls.is_active(i) && self.balls.get(i).y - r > geom.bottom {
                self.balls.retire(i);
                lost_any = true;
            }
        }
        if lost_any && self.balls.active_count() == 0 {
            self.serve();
            self.push_event(GameEvent::Served);
        }
    }

    fn collide_keys(&mut self, ball_idx: usize, geom: &GameGeom, keys: &[KeyRect]) {
        let r = geom.ball_r;
        let mut b = *self.balls.get(ball_idx);
        for k in keys {
            let cxp = b.x.clamp(k.cx - k.hw, k.cx + k.hw);
            let cyp = b.y.clamp(k.cy - k.hh, k.cy + k.hh);
            let dx = b.x - cxp;
            let dy = b.y - cyp;
            if dx * dx + dy * dy > r * r {
                continue;
            }
            // Reflect on the shallower axis and push the ball out; the
            // key itself is never destroyed or moved.
            let pen_x = (k.hw + r) - (b.x - k.cx).abs();
            let pen_y = (k.hh + r) - (b.y - k.cy).abs();
            if pen_x < pen_y {
                b.vx = if b.x >= k.cx { b.vx.abs() } else { -b.vx.abs() };
                b.x += if b.x >= k.cx { pen_x } else { -pen_x };
            } else {
                b.vy = if b.y >= k.cy { b.vy.abs() } else { -b.vy.abs() };
                b.y += if b.y >= k.cy { pen_y } else { -pen_y };
            }
            // Speed stays constant; keep a minimum vertical component so
            // the ball cannot drift sideways forever (mockup rules).
            let mag = (b.vx * b.vx + b.vy * b.vy).sqrt();
            if mag > 0.0 {
                b.vx = b.vx / mag * BALL_SPEED;
                b.vy = b.vy / mag * BALL_SPEED;
                if b.vy.abs() < BALL_SPEED * 0.25 {
                    b.vy = if b.vy >= 0.0 { 1.0 } else { -1.0 } * BALL_SPEED * 0.25;
                    let m2 = (b.vx * b.vx + b.vy * b.vy).sqrt();
                    b.vx = b.vx / m2 * BALL_SPEED;
                    b.vy = b.vy / m2 * BALL_SPEED;
                }
            }
            if k.index as i32 != b.last_key {
                b.last_key = k.index as i32;
                *self.balls.get_mut(ball_idx) = b;
                if k.input {
                    self.push_event(GameEvent::KeyHit(k.index));
                    // Items appear on 2% of key hits, and only while
                    // fewer than two balls are in play (classic rule:
                    // no new items while the balls are multiplied).
                    if self.balls.active_count() < 2 && self.rand01() < ITEM_DROP_CHANCE {
                        self.spawn_item(k.cx, k.cy);
                    }
                }
            } else {
                *self.balls.get_mut(ball_idx) = b;
            }
            return;
        }
        // No key is touching the ball any more: the next contact with
        // the previous key counts as a fresh input.
        if b.last_key != -1 {
            b.last_key = -1;
            *self.balls.get_mut(ball_idx) = b;
        }
    }

    /// Paddle scale once every falling wide item has been caught.
    fn bar_scale_after_falling(&self) -> f32 {
        let mut s = self.paddle_scale;
        for i in 0..MAX_ITEMS {
            if self.items.is_active(i) {
                let it = self.items.get(i);
                if it.kind == item_kind::WIDE && it.bar_scale > s {
                    s = it.bar_scale;
                }
            }
        }
        s
    }

    fn spawn_item(&mut self, x: f32, y: f32) {
        // A wide item that could no longer grow the paddle is never
        // offered: catching an item must always visibly do something.
        let next_bar = self.bar_scale_after_falling() + PADDLE_SCALE_STEP;
        let mut pick = self.rand01();
        if next_bar > PADDLE_SCALE_MAX + 1e-4 {
            pick = 1.0 / 3.0 + pick * 2.0 / 3.0;
        }
        if let Some(idx) = self.items.spawn() {
            let it = self.items.get_mut(idx);
            it.x = x;
            it.y = y;
            it.vy = 50.0;
            it.kind = if pick < 1.0 / 3.0 {
                item_kind::WIDE
            } else if pick < 2.0 / 3.0 {
                item_kind::SPLIT
            } else {
                item_kind::LAUNCH2
            };
            it.bar_scale = next_bar;
            it.active_fall = true;
        }
    }

    fn step_items(&mut self, dt: f32, geom: &GameGeom) {
        let pw = self.paddle_width();
        for i in 0..MAX_ITEMS {
            if !self.items.is_active(i) {
                continue;
            }
            let mut it = *self.items.get(i);
            // Falls straight down, accelerating like the mockup's items.
            it.vy = (it.vy + ITEM_FALL_ACCEL * dt).min(ITEM_FALL_MAX);
            it.y += it.vy * dt;
            if it.y >= geom.paddle_y - 4.0 {
                if (it.x - self.paddle_x).abs() <= pw / 2.0 + ITEM_CATCH_EXTRA {
                    let kind = it.kind;
                    self.items.retire(i);
                    self.apply_item(kind, geom);
                    if kind == item_kind::WIDE {
                        // Honour the number on the label even if an earlier
                        // wide item was missed.
                        self.paddle_scale = self.paddle_scale.max(it.bar_scale).min(PADDLE_SCALE_MAX);
                    }
                    self.push_event(GameEvent::ItemCaught(kind));
                } else if it.y > geom.bottom + 28.0 {
                    self.items.retire(i);
                    self.push_event(GameEvent::ItemMissed);
                } else {
                    *self.items.get_mut(i) = it;
                }
                continue;
            }
            if it.y > geom.bottom + 28.0 {
                self.items.retire(i);
                self.push_event(GameEvent::ItemMissed);
                continue;
            }
            *self.items.get_mut(i) = it;
        }
    }

    /// Apply a caught item's effect. Public so the app layer (and tests)
    /// can drive it directly; the game itself calls it on a paddle catch.
    pub fn apply_item(&mut self, kind: u8, geom: &GameGeom) {
        match kind {
            item_kind::WIDE => {
                // Every catch grows the paddle: 1.5x → 2x → 2.5x → 3x.
                self.paddle_scale = (self.paddle_scale + PADDLE_SCALE_STEP).min(PADDLE_SCALE_MAX);
            }
            item_kind::SPLIT => {
                // Every flying ball splits in two (mirrored x velocity),
                // up to the cap. With no ball flying, launch one extra
                // ball from the paddle instead.
                let mut sources: [usize; MAX_BALLS] = [usize::MAX; MAX_BALLS];
                let mut n = 0;
                for i in 0..MAX_BALLS {
                    if self.balls.is_active(i) && self.balls.get(i).flying {
                        sources[n] = i;
                        n += 1;
                    }
                }
                if n == 0 {
                    self.launch_from_paddle(geom, -30.0);
                    return;
                }
                for &src in sources.iter().take(n) {
                    if self.balls.active_count() >= MAX_BALLS {
                        break;
                    }
                    let s = *self.balls.get(src);
                    if let Some(idx) = self.balls.spawn() {
                        let b = self.balls.get_mut(idx);
                        b.x = s.x;
                        b.y = s.y;
                        b.vx = if s.vx.abs() > 1.0 { -s.vx } else { BALL_SPEED * 0.5 };
                        b.vy = s.vy;
                        // Re-normalise to the constant ball speed.
                        let mag = (b.vx * b.vx + b.vy * b.vy).sqrt();
                        if mag > 0.0 {
                            b.vx = b.vx / mag * BALL_SPEED;
                            b.vy = b.vy / mag * BALL_SPEED;
                        }
                        b.flying = true;
                        b.last_key = -1;
                    }
                }
            }
            item_kind::LAUNCH2 => {
                self.launch_from_paddle(geom, -30.0);
                self.launch_from_paddle(geom, 30.0);
            }
            _ => {}
        }
    }

    /// Spawn one flying ball at the paddle, angled `deg` from vertical.
    fn launch_from_paddle(&mut self, geom: &GameGeom, deg: f32) {
        if self.balls.active_count() >= MAX_BALLS {
            return;
        }
        if let Some(idx) = self.balls.spawn() {
            let ang = deg.to_radians();
            let b = self.balls.get_mut(idx);
            b.x = self.paddle_x;
            b.y = geom.paddle_y - geom.ball_r - 2.0;
            b.vx = BALL_SPEED * ang.sin();
            b.vy = -BALL_SPEED * ang.cos();
            b.flying = true;
            b.last_key = -1;
        }
    }
}

impl Default for BreakoutState {
    fn default() -> Self {
        Self::new()
    }
}

/// One scattered key clone (the 3D fly-off copies). The real keys never move;
/// only these pooled clones animate. The four control states mirror the
/// mockup: start -> fast jump -> slow drift -> accelerating exit.
#[derive(Clone, Copy)]
pub struct ScatterClone {
    pub key_index: u8,
    pub elapsed: f32,
    pub duration: f32,
    pub active: bool,
    /// [tx, ty, tz, rz, rx, ry, uniform scale] at offsets 0/.22/.5/.84.
    pub states: [[f32; 7]; 4],
}

impl Default for ScatterClone {
    fn default() -> Self {
        ScatterClone {
            key_index: 0,
            elapsed: 0.0,
            duration: 0.845,
            active: false,
            states: [[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]; 4],
        }
    }
}

/// Interpolated scatter pose. Scale is uniform; the 3D tilt is the only
/// intentional glyph deformation and belongs to this scene-limited effect.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScatterPose {
    pub tx: f32,
    pub ty: f32,
    pub tz: f32,
    pub rz: f32,
    pub rx: f32,
    pub ry: f32,
    pub scale: f32,
    pub opacity: f32,
}

const SCATTER_EASE: [[f32; 4]; 3] = [
    [0.17, 0.67, 0.30, 1.0],
    [0.25, 0.60, 0.35, 1.0],
    [0.80, 0.02, 1.0, 0.35],
];

/// Cubic-bezier y for x, solved by Newton iteration exactly as the mockup.
/// Time stays uniform and only the state is warped by the curve; warping
/// both would cancel the easing out.
pub fn cubic_bezier_y(e: [f32; 4], x: f32) -> f32 {
    let mut t = x.clamp(0.0, 1.0);
    for _ in 0..6 {
        let u = 1.0 - t;
        let cx = 3.0 * u * u * t * e[0] + 3.0 * u * t * t * e[2] + t * t * t - x;
        let dx = 3.0 * u * u * e[0] + 6.0 * u * t * (e[2] - e[0]) + 3.0 * t * t * (1.0 - e[2]);
        if dx.abs() < 1e-5 {
            break;
        }
        t = (t - cx / dx).clamp(0.0, 1.0);
    }
    let u = 1.0 - t;
    3.0 * u * u * t * e[1] + 3.0 * u * t * t * e[3] + t * t * t
}

impl ScatterClone {
    pub fn pose(&self) -> ScatterPose {
        if !self.active {
            return ScatterPose::default();
        }
        let p = (self.elapsed / self.duration.max(0.001)).clamp(0.0, 1.0);
        const OFF: [f32; 4] = [0.0, 0.22, 0.5, 0.84];
        let (seg, local) = if p < OFF[1] {
            (0, p / OFF[1])
        } else if p < OFF[2] {
            (1, (p - OFF[1]) / (OFF[2] - OFF[1]))
        } else if p < OFF[3] {
            (2, (p - OFF[2]) / (OFF[3] - OFF[2]))
        } else {
            (2, 1.0)
        };
        let e = cubic_bezier_y(SCATTER_EASE[seg], local.clamp(0.0, 1.0));
        let a = self.states[seg];
        let b = self.states[seg + 1];
        let lerp = |i: usize| a[i] + (b[i] - a[i]) * e;
        ScatterPose {
            tx: lerp(0),
            ty: lerp(1),
            tz: lerp(2),
            rz: lerp(3),
            rx: lerp(4),
            ry: lerp(5),
            scale: lerp(6),
            opacity: if p <= 0.84 { 1.0 } else { (1.0 - (p - 0.84) / 0.16).clamp(0.0, 1.0) },
        }
    }
}

/// Fixed impact-frame geometry in the mockup's 400×400 burst box.
/// Generated from the same fixed mulberry32 seed on every trigger, so the
/// silhouette never changes between touches. Only the core radii follow
/// the value string's size, as in the mockup.
pub struct ImpactGeometry {
    pub core: [(f32, f32); 26],
    pub star: [(f32, f32); 152],
    pub star_len: usize,
    pub bands: [[(f32, f32); 18]; 7],
    pub band_lens: [usize; 7],
    pub band_count: usize,
}

struct Mulberry32(u32);

impl Mulberry32 {
    fn next01(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let mut t = (self.0 ^ (self.0 >> 15)).wrapping_mul(1 | self.0);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        ((t ^ (t >> 14)) as f64 / 4_294_967_296.0) as f32
    }
}

fn jag(
    rng: &mut Mulberry32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    segs: usize,
    amp: f32,
    notch: f32,
    out: &mut [(f32, f32)],
) -> usize {
    let ex = x1 - x0;
    let ey = y1 - y0;
    let len = (ex * ex + ey * ey).sqrt().max(1.0);
    let nx = -ey / len;
    let ny = ex / len;
    let mut n = 0;
    for s in 1..segs {
        let t = s as f32 / segs as f32;
        let mut off = (rng.next01() * 2.0 - 1.0) * amp;
        if rng.next01() < 0.32 {
            off += if rng.next01() < 0.5 { -1.0 } else { 1.0 }
                * notch
                * (0.4 + rng.next01() * 0.6);
        }
        out[n] = (x0 + ex * t + nx * off, y0 + ey * t + ny * off);
        n += 1;
    }
    n
}

impl ImpactGeometry {
    pub fn generate(core_rx: f32, core_ry: f32) -> ImpactGeometry {
        let mut rng = Mulberry32(20261209);
        let (cx, cy) = (200.0, 200.0);
        let mut core = [(0.0, 0.0); 26];
        for (i, pt) in core.iter_mut().enumerate() {
            let a = i as f32 / 26.0 * std::f32::consts::TAU;
            let mut cr = 1.0 + (rng.next01() * 2.0 - 1.0) * 0.13;
            if rng.next01() < 0.2 {
                cr -= 0.1 * rng.next01();
            }
            *pt = (cx + a.cos() * core_rx * cr, cy + a.sin() * core_ry * cr);
        }

        let spikes = 15 + (rng.next01() * 5.0).floor() as usize;
        let base_ang = rng.next01() * std::f32::consts::TAU;
        let mut raw = [(0.0, 0.0); 38];
        for i in 0..spikes {
            let a_o = base_ang + i as f32 / spikes as f32 * std::f32::consts::TAU
                + (rng.next01() - 0.5) * 0.24;
            let r_o = 215.0 + rng.next01() * 120.0;
            let a_i = base_ang + (i as f32 + 0.5) / spikes as f32 * std::f32::consts::TAU
                + (rng.next01() - 0.5) * 0.24;
            let r_i = 40.0 + rng.next01() * 50.0;
            raw[i * 2] = (cx + a_o.cos() * r_o, cy + a_o.sin() * r_o);
            raw[i * 2 + 1] = (cx + a_i.cos() * r_i, cy + a_i.sin() * r_i);
        }
        let mut star = [(0.0, 0.0); 152];
        let mut star_len = 0;
        for i in 0..spikes * 2 {
            let p0 = raw[i];
            let p1 = raw[(i + 1) % (spikes * 2)];
            star[star_len] = p0;
            star_len += 1;
            let mut mid = [(0.0, 0.0); 3];
            let n = jag(&mut rng, p0.0, p0.1, p1.0, p1.1, 4, 15.0, 13.0, &mut mid);
            star[star_len..star_len + n].copy_from_slice(&mid[..n]);
            star_len += n;
        }

        let band_count = 5 + (rng.next01() * 3.0).floor() as usize;
        let mut bands = [[(0.0, 0.0); 18]; 7];
        let mut band_lens = [0; 7];
        for bi in 0..band_count {
            let ang = if rng.next01() < 0.7 {
                (if rng.next01() < 0.5 { 0.0 } else { std::f32::consts::PI })
                    + (rng.next01() - 0.5) * 0.85
            } else {
                rng.next01() * std::f32::consts::TAU
            };
            let len = 330.0 + rng.next01() * 130.0;
            let w0 = 10.0 + rng.next01() * 12.0;
            let w1 = w0 * (1.05 + rng.next01() * 0.3);
            let (px, py) = (ang.cos(), ang.sin());
            let (nx, ny) = (-py, px);
            let a = (cx + px * 34.0 + nx * w0, cy + py * 34.0 + ny * w0);
            let b = (cx + px * len + nx * w1, cy + py * len + ny * w1);
            let c = (cx + px * len - nx * w1, cy + py * len - ny * w1);
            let d = (cx + px * 34.0 - nx * w0, cy + py * 34.0 - ny * w0);
            let pts = &mut bands[bi];
            let mut n = 0;
            pts[n] = a;
            n += 1;
            n += jag(&mut rng, a.0, a.1, b.0, b.1, 7, 8.0, 10.0, &mut pts[n..]);
            pts[n] = b;
            n += 1;
            n += jag(&mut rng, b.0, b.1, c.0, c.1, 2, 5.0, 5.0, &mut pts[n..]);
            pts[n] = c;
            n += 1;
            n += jag(&mut rng, c.0, c.1, d.0, d.1, 7, 8.0, 10.0, &mut pts[n..]);
            pts[n] = d;
            n += 1;
            n += jag(&mut rng, d.0, d.1, a.0, a.1, 2, 4.0, 4.0, &mut pts[n..]);
            band_lens[bi] = n;
        }

        ImpactGeometry { core, star, star_len, bands, band_lens, band_count }
    }
}

/// Global effects state shared by the calculator screen.
pub struct FxState {
    pub particles: Pool<Particle, MAX_PARTICLES>,
    pub scatter: [ScatterClone; KEY_COUNT],
    pub breakout: BreakoutState,
    /// Result pitch stage (0..=6), rises per confirmed result, reset by C.
    pub pitch_stage: u8,
    /// Calculation progress score driving the celebration grade
    /// (progress-based, never input-speed-based, per spec).
    pub progress: u32,
    /// Screen-shake energy; shake amplitude follows trauma².
    pub trauma: f32,
    /// Remaining hit-stop time. Particles freeze; input never does.
    pub hit_stop: f32,
    /// Rotating hue for rainbow grade.
    pub rainbow_hue: f32,
    particle_cursor: usize,
    rng: u32,
}

impl FxState {
    pub fn new() -> Self {
        FxState {
            particles: Pool::new(),
            scatter: [ScatterClone::default(); KEY_COUNT],
            breakout: BreakoutState::new(),
            pitch_stage: 0,
            progress: 0,
            trauma: 0.0,
            hit_stop: 0.0,
            rainbow_hue: 0.0,
            particle_cursor: 0,
            rng: 0xA53A_9D01,
        }
    }

    pub fn rand01(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    pub fn add_trauma(&mut self, amount: f32) {
        self.trauma = (self.trauma + amount).min(1.0);
    }

    /// Spawn sparks from one point, reusing pool slots when full.
    pub fn spawn_particles(
        &mut self,
        x: f32,
        y: f32,
        n: usize,
        power: f32,
        hue: f32,
        big: bool,
        rainbow: bool,
        mono: bool,
    ) {
        for _ in 0..n {
            let idx = self.particles.spawn_or_reuse(self.particle_cursor);
            self.particle_cursor = (idx + 1) % MAX_PARTICLES;
            let a = self.rand01() * std::f32::consts::TAU;
            let sp = (36.0 + self.rand01() * 88.0) * power * 0.45;
            let size = if big { 2.6 + self.rand01() * 3.4 } else { 1.6 + self.rand01() * 2.0 };
            let decay = 0.9 + self.rand01() * 0.9;
            let particle_hue = if rainbow {
                self.rand01() * 360.0
            } else {
                hue + (self.rand01() - 0.5) * 26.0
            };
            let p = self.particles.get_mut(idx);
            p.x = x;
            p.y = y;
            p.vx = a.cos() * sp;
            p.vy = a.sin() * sp - 42.0 * power * 0.45;
            p.life = 1.0;
            p.max_life = 1.0;
            p.decay = decay;
            p.size = size;
            p.hue = particle_hue;
            p.saturation = if mono { 0.0 } else { 95.0 };
            p.lightness = if mono { 80.0 } else { 65.0 };
            p.grade = 0;
        }
    }

    /// Spawn sparks across the full rendered width of the value string,
    /// never from a single box centre or right edge.
    pub fn spawn_from_value_rect(
        &mut self,
        left: f32,
        cy: f32,
        width: f32,
        height: f32,
        n: usize,
        power: f32,
        hue: f32,
        big: bool,
        rainbow: bool,
        mono: bool,
    ) {
        for _ in 0..n {
            let x = left + self.rand01() * width.max(1.0);
            let y = cy + (self.rand01() - 0.5) * (height * 0.72).max(10.0);
            self.spawn_particles(x, y, 1, power, hue, big, rainbow, mono);
        }
    }

    /// Advance all time-based state by `dt` seconds. No allocation.
    pub fn tick(&mut self, dt: f32) {
        self.rainbow_hue = (self.rainbow_hue + dt * 280.0) % 360.0;
        for clone in self.scatter.iter_mut() {
            if clone.active {
                clone.elapsed += dt;
            }
        }
        if self.hit_stop > 0.0 {
            self.hit_stop = (self.hit_stop - dt).max(0.0);
            self.breakout.tick_timers(dt);
            return;
        }
        self.trauma = (self.trauma - dt * 1.4).max(0.0);
        let drag = 0.985f32.powf(dt * 60.0);
        let mut expired: [usize; MAX_PARTICLES] = [usize::MAX; MAX_PARTICLES];
        let mut expired_n = 0;
        self.particles.for_each_active_mut(|p| {
            p.x += p.vx * dt;
            p.y += p.vy * dt;
            p.vy += 300.0 * dt;
            p.vx *= drag;
            p.vy *= drag;
            p.life -= p.decay.max(0.01) * dt;
            p.max_life = 1.0;
        });
        for i in 0..MAX_PARTICLES {
            if self.particles.is_active(i) && self.particles.get(i).life <= 0.0 {
                expired[expired_n] = i;
                expired_n += 1;
            }
        }
        for &i in expired.iter().take(expired_n) {
            self.particles.retire(i);
        }
        self.breakout.tick_timers(dt);
    }

    /// Whether anything time-based is still moving. When false, the screen
    /// is static and the app layer can skip rendering until the next input.
    pub fn is_animating(&self) -> bool {
        self.particles.active_count() > 0
            || self.breakout.running
            || self.scatter.iter().any(|s| s.active)
    }
}

impl Default for FxState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geom() -> GameGeom {
        GameGeom { left: 0.0, right: 400.0, top: 100.0, bottom: 800.0, paddle_y: 700.0, paddle_h: PADDLE_H, ball_r: BALL_R }
    }

    #[test]
    fn combo_window_is_five_seconds() {
        let mut g = BreakoutState::new();
        g.start(100.0);
        g.on_value_changed();
        assert_eq!(g.combo, 0);
        g.tick_timers(3.0);
        g.on_value_changed();
        assert_eq!(g.combo, 1);
        g.tick_timers(6.0);
        g.on_value_changed();
        assert_eq!(g.combo, 0, "window expired, combo restarts");
    }

    #[test]
    fn animating_only_while_something_moves() {
        let mut fx = FxState::new();
        assert!(!fx.is_animating());
        let i = fx.particles.spawn().unwrap();
        let p = fx.particles.get_mut(i);
        p.life = 0.1;
        p.decay = 1.0;
        assert!(fx.is_animating());
        fx.tick(0.2);
        assert!(!fx.is_animating(), "idle again once the last spark retires");
    }

    #[test]
    fn particles_retire_after_life() {
        let mut fx = FxState::new();
        let idx = fx.particles.spawn().unwrap();
        let p = fx.particles.get_mut(idx);
        p.life = 0.05;
        p.max_life = 1.0;
        p.decay = 1.0;
        fx.tick(0.1);
        assert_eq!(fx.particles.active_count(), 0);
    }

    #[test]
    fn start_serves_one_waiting_ball_and_bar_press_launches() {
        let mut g = BreakoutState::new();
        g.start(200.0);
        assert_eq!(g.active_ball_count(), 1);
        assert!(g.has_waiting_ball());
        g.press_bar(200.0, 200.0);
        assert_eq!(g.flying_ball_count(), 1);
        let mut launched = false;
        g.take_events(|ev| launched |= ev == GameEvent::Launched);
        assert!(launched);
    }

    #[test]
    fn last_ball_lost_returns_to_waiting_and_expires_wide() {
        let gm = geom();
        let mut g = BreakoutState::new();
        g.start(200.0);
        g.apply_item(item_kind::WIDE, &gm);
        assert_eq!(g.paddle_scale, 1.5);
        g.launch_waiting();
        // Aim the ball straight down beside the paddle so it is lost.
        for i in 0..MAX_BALLS {
            if g.balls.is_active(i) {
                let b = g.balls.get_mut(i);
                b.x = 20.0;
                b.y = gm.bottom - 30.0;
                b.vx = 0.0;
                b.vy = BALL_SPEED;
            }
        }
        g.update(0.2, &gm, &[]);
        assert_eq!(g.active_ball_count(), 1, "a waiting ball is served again");
        assert!(g.has_waiting_ball());
        assert_eq!(g.paddle_scale, 1.0, "wide expires when every ball was lost");
        let mut served = false;
        g.take_events(|ev| served |= ev == GameEvent::Served);
        assert!(served);
    }

    #[test]
    fn wide_grows_on_every_catch_and_is_not_offered_when_full() {
        let gm = geom();
        let mut g = BreakoutState::new();
        g.start(200.0);
        for want in [1.5, 2.0, 2.5, 3.0] {
            g.apply_item(item_kind::WIDE, &gm);
            assert_eq!(g.paddle_scale, want, "each catch grows the paddle");
        }
        // At the ceiling, spawned items are never wide (nothing would happen).
        for n in 0..200 {
            g.items.clear();
            g.seed_rng(n);
            g.spawn_item(100.0, 200.0);
            assert_ne!(g.items.get(0).kind, item_kind::WIDE);
        }
        // Labels are fixed at spawn and count falling wide items too.
        let mut g = BreakoutState::new();
        g.start(200.0);
        let mut labels = Vec::new();
        for n in 0..400 {
            if labels.len() == 3 {
                break;
            }
            g.seed_rng(n);
            g.spawn_item(100.0, 200.0);
            for i in 0..MAX_ITEMS {
                if g.items.is_active(i) && g.items.get(i).kind != item_kind::WIDE {
                    g.items.retire(i);
                }
            }
            let falling: Vec<f32> = (0..MAX_ITEMS)
                .filter(|&i| g.items.is_active(i))
                .map(|i| g.items.get(i).bar_scale)
                .collect();
            if falling.len() > labels.len() {
                labels = falling;
            }
        }
        labels.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(labels, vec![1.5, 2.0, 2.5]);
    }

    #[test]
    fn split_doubles_flying_balls_up_to_cap() {
        let gm = geom();
        let mut g = BreakoutState::new();
        g.start(200.0);
        g.launch_waiting();
        g.apply_item(item_kind::SPLIT, &gm);
        assert_eq!(g.active_ball_count(), 2);
        g.apply_item(item_kind::SPLIT, &gm);
        assert_eq!(g.active_ball_count(), 4);
        g.apply_item(item_kind::SPLIT, &gm);
        assert_eq!(g.active_ball_count(), MAX_BALLS, "capped at 5");
        // One ball of several falls: it just disappears, no re-serve.
        for i in 0..MAX_BALLS {
            if g.balls.is_active(i) {
                let b = g.balls.get_mut(i);
                b.x = 20.0;
                b.y = gm.bottom - 30.0;
                b.vx = 0.0;
                b.vy = BALL_SPEED;
                break;
            }
        }
        g.update(0.2, &gm, &[]);
        assert_eq!(g.active_ball_count(), MAX_BALLS - 1);
        assert_eq!(g.flying_ball_count(), MAX_BALLS - 1);
    }

    #[test]
    fn launch2_adds_two_balls_from_the_paddle() {
        let gm = geom();
        let mut g = BreakoutState::new();
        g.start(200.0);
        g.apply_item(item_kind::LAUNCH2, &gm);
        assert_eq!(g.active_ball_count(), 3, "waiting ball + two launched");
        assert_eq!(g.flying_ball_count(), 2);
    }

    #[test]
    fn ball_bounces_off_ceiling_and_inputs_key_once_per_contact() {
        let gm = geom();
        // One inputtable key floating in the field.
        let keys = [KeyRect { cx: 200.0, cy: 300.0, hw: 30.0, hh: 30.0, index: 7, input: true }];
        let mut g = BreakoutState::new();
        g.start(200.0);
        g.launch_waiting();
        // Force the ball just above the key, moving down into it.
        for i in 0..MAX_BALLS {
            if g.balls.is_active(i) {
                let b = g.balls.get_mut(i);
                b.x = 200.0;
                b.y = 262.0;
                b.vx = 0.0;
                b.vy = BALL_SPEED;
            }
        }
        let mut hits = 0;
        for _ in 0..10 {
            g.update(1.0 / 60.0, &gm, &keys);
            g.take_events(|ev| {
                if ev == GameEvent::KeyHit(7) {
                    hits += 1;
                }
            });
        }
        assert_eq!(hits, 1, "one input per contact");
        // Ball bounced back up and hits the ceiling (display bottom edge).
        for i in 0..MAX_BALLS {
            if g.balls.is_active(i) {
                let b = g.balls.get(i);
                assert!(b.y >= gm.top + BALL_R - 0.01, "never above the ceiling");
            }
        }
    }
    #[test]
    fn latest_game_dimensions_are_synced() {
        assert_eq!(BALL_R, 6.5);
        assert_eq!(GAME_KEY_SCALE, 0.60);
        assert_eq!(PACK_ROW_GAP_EXTRA, 6.0);
        assert_eq!(BAR_GAP, 44.0);
        assert_eq!(ITEM_FALL_ACCEL, 430.0);
        assert_eq!(ITEM_FALL_MAX, 310.0);
    }

    #[test]
    fn impact_geometry_is_fixed_between_triggers() {
        let a = ImpactGeometry::generate(90.0, 55.0);
        let b = ImpactGeometry::generate(90.0, 55.0);
        assert_eq!(a.core, b.core);
        assert_eq!(a.star_len, b.star_len);
        assert_eq!(&a.star[..a.star_len], &b.star[..b.star_len]);
        assert_eq!(a.band_count, b.band_count);
        assert_eq!(a.bands, b.bands);
        assert!((15..=19).contains(&(a.star_len / 8)));
    }

    #[test]
    fn scatter_easing_is_not_linear_and_pose_ends_transparent() {
        assert!((cubic_bezier_y(SCATTER_EASE[0], 0.5) - 0.5).abs() > 0.05);
        let mut c = ScatterClone::default();
        c.active = true;
        c.duration = 1.0;
        c.states[1][0] = 200.0;
        c.states[3][0] = 900.0;
        c.elapsed = 0.11;
        let early = c.pose().tx;
        c.elapsed = 1.0;
        assert!(early > 0.0);
        assert_eq!(c.pose().opacity, 0.0);
    }

    #[test]
    fn particle_pool_reuses_slots_at_mockup_cap() {
        let mut fx = FxState::new();
        fx.spawn_particles(0.0, 0.0, MAX_PARTICLES + 25, 1.0, 210.0, false, false, false);
        assert_eq!(fx.particles.active_count(), MAX_PARTICLES);
    }

}
