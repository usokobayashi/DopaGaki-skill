//! Dopagaki calculator — calculation core.
//!
//! UI-independent exact decimal arithmetic, ported 1:1 from the mockup's
//! JavaScript implementation (the specification of record). No external
//! dependencies; the only allocation-heavy part is the big-integer
//! mantissa, which stays tiny (guarded at 300 digits by the power op).

pub mod bigint;
pub mod dec;
pub mod eval;

pub use dec::{division_repeats, Dec};
pub use eval::{evaluate, last_op_operand, EvalError, EvalOutcome};
