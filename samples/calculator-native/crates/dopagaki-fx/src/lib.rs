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
    item_kind, Ball, BreakoutState, FxState, GameEvent, GameGeom, Item, KeyRect, Particle,
    ScatterClone, BALL_R, BALL_SPEED, ITEM_DROP_CHANCE, KEY_COUNT, MAX_BALLS, MAX_ITEMS,
    MAX_PARTICLES, PADDLE_H, PADDLE_W,
};
