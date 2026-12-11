//! Dopagaki calculator — effects and game state.
//!
//! Fixed-capacity object pools and pure state machines for particles, the
//! key-scatter celebration and the breakout mini-game (multiball, classic
//! wide / split / launch-two items). Drawing and input live in
//! `dopagaki-android`; this crate only owns state and its per-frame update.

pub mod pool;
pub mod state;

pub use pool::Pool;
pub use state::{
    cubic_bezier_y, item_kind, Ball, BreakoutState, FxState, GameEvent, GameGeom, ImpactGeometry,
    Item, KeyRect, Particle, ScatterClone, ScatterPose, BALL_R, BALL_SPEED, BAR_GAP,
    GAME_KEY_SCALE, ITEM_CATCH_EXTRA, ITEM_DROP_CHANCE, ITEM_FALL_ACCEL, ITEM_FALL_MAX, KEY_COUNT,
    MAX_BALLS, MAX_ITEMS, MAX_PARTICLES, PACK_ROW_GAP_EXTRA, PADDLE_H, PADDLE_W,
};
