//! Effect and game state machines (state + update only, no drawing).
//!
//! Everything here is plain data updated with a fixed `dt`; rendering reads
//! this state but never mutates it. All transient objects (particles, items,
//! balls, scattered key clones) come from [`crate::pool::Pool`]s sized at
//! startup, so a frame performs zero heap allocation.

use crate::pool::Pool;

/// Maximum simultaneous particles (sparks). The mockup's bursts stay well
/// below this; the cap replaces unbounded DOM node creation.
pub const MAX_PARTICLES: usize = 512;
/// Maximum falling bonus items in the breakout game.
pub const MAX_ITEMS: usize = 16;
/// Maximum simultaneous balls in the breakout game (multiball cap).
pub const MAX_BALLS: usize = 5;
/// Keypad size (4 columns × 6 rows in the mockup layout, 22 keys total:
/// `=` spans two rows and `0` spans two columns).
pub const KEY_COUNT: usize = 22;

/// Ball radius in design units (mockup: BALL_R = 8 at 400-unit width).
pub const BALL_R: f32 = 8.0;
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

/// A key's collision rectangle during the game (already shrunk to 0.78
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
            it.vy = (it.vy + 540.0 * dt).min(360.0);
            it.y += it.vy * dt;
            if it.y >= geom.paddle_y - 4.0 {
                if (it.x - self.paddle_x).abs() <= pw / 2.0 + 18.0 {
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
/// only these pooled clones animate.
#[derive(Clone, Copy, Default)]
pub struct ScatterClone {
    pub key_index: u8,
    /// Progress 0.0..=1.0 through the fly-off (eased by the curve table).
    pub t: f32,
    pub active: bool,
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
}

impl FxState {
    pub fn new() -> Self {
        FxState {
            particles: Pool::new(),
            scatter: [ScatterClone::default(); KEY_COUNT],
            breakout: BreakoutState::new(),
            pitch_stage: 0,
            progress: 0,
        }
    }

    /// Advance all time-based state by `dt` seconds. No allocation.
    pub fn tick(&mut self, dt: f32) {
        // Particles: integrate and retire expired ones.
        let mut expired: [usize; MAX_PARTICLES] = [usize::MAX; MAX_PARTICLES];
        let mut expired_n = 0;
        self.particles.for_each_active_mut(|p| {
            p.life -= dt;
            p.x += p.vx * dt;
            p.y += p.vy * dt;
            p.vy += 900.0 * dt; // gravity for sparks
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
        fx.particles.get_mut(i).life = 0.1;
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
        p.max_life = 0.05;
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
}
