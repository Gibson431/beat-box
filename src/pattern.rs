//! LED patterns.
//!
//! A [`Pattern`] turns "time since the pattern started" into a [`Frame`]. The LED driver in
//! [`crate::leds`] owns timing, gamma and the wire format, so a pattern is pure colour logic and
//! knows nothing about SPI or frame rates.
//!
//! To add one: define a struct, `impl Pattern for` it, and hand it to [`crate::leds::set_pattern`].

extern crate alloc;

use alloc::boxed::Box;
use core::sync::atomic::{AtomicUsize, Ordering};
use embassy_time::Duration;

use smart_leds::RGB8;

use crate::leds::{self, Frame, NUM_LEDS};

mod christmas;
mod fireworks;
mod pulse;
mod rainbow;
mod solid;

pub use christmas::Christmas;
pub use fireworks::Fireworks;
pub use pulse::Pulse;
pub use rainbow::Rainbow;
pub use solid::Solid;

/// `N` is the strip length; it defaults to the board's [`NUM_LEDS`]. The built-in patterns work
/// for any `N`.
pub trait Pattern<const N: usize = NUM_LEDS>: Send {
    /// Renders the frame for time `t` since this pattern became active.
    ///
    /// `&mut self` lets a pattern keep state (a chase position, a beat count, ...). Stateless
    /// patterns should derive everything from `t` so that they stay deterministic.
    fn render(&mut self, t: Duration) -> Frame<N>;
}

/// Lets `Box<dyn Pattern>` be used anywhere a pattern is expected.
impl<const N: usize, P: Pattern<N> + ?Sized> Pattern<N> for Box<P> {
    fn render(&mut self, t: Duration) -> Frame<N> {
        (**self).render(t)
    }
}

/// Position within a repeating cycle of length `period`, in `0.0..1.0`.
pub fn phase(t: Duration, period: Duration) -> f32 {
    let p = period.as_micros().max(1);
    (t.as_micros() % p) as f32 / p as f32
}

/// Raised sine over a cycle: starts at 0, peaks at 1 halfway, returns to 0.
pub fn raised_sine(phase: f32) -> f32 {
    0.5 - 0.5 * libm::cosf(core::f32::consts::TAU * phase)
}

/// Names of the patterns that [`select`] accepts, in the order the UI lists them.
pub const NAMES: &[&str] = &["christmas", "candycane", "rainbow", "fireworks"];
// pub const NAMES: &[&str] = &["rainbow", "fireworks", "pulse", "solid"];

/// Index into [`NAMES`] of the pattern last activated by [`select`].
static CURRENT: AtomicUsize = AtomicUsize::new(0);

const ORANGE: RGB8 = RGB8 {
    r: 255,
    g: 80,
    b: 0,
};

/// Activates the pattern called `name` with its default settings.
/// Returns `false` if there is no such pattern.
///
/// To make a new pattern selectable from the UI, add an arm here and its name to [`NAMES`].
pub fn select(name: &str) -> bool {
    match name {
        "pulse" => leds::set_pattern(Pulse {
            color: ORANGE,
            period: Duration::from_secs(1),
        }),
        "rainbow" => leds::set_pattern(Rainbow {
            period: Duration::from_secs(4),
        }),
        "solid" => leds::set_pattern(Solid(ORANGE)),
        "fireworks" => leds::set_pattern(Fireworks::default()),
        "christmas" => leds::set_pattern(Christmas::classic(Duration::from_millis(500))),
        "candycane" => leds::set_pattern(Christmas::candy_cane(Duration::from_millis(125))),
        _ => return false,
    }
    let index = NAMES.iter().position(|n| *n == name).unwrap_or(0);
    CURRENT.store(index, Ordering::Relaxed);
    true
}

/// Name of the pattern last activated by [`select`] (initially `NAMES[0]`).
pub fn current() -> &'static str {
    NAMES[CURRENT.load(Ordering::Relaxed)]
}

/// Activates the next pattern in [`NAMES`], wrapping around.
pub fn next() {
    let i = (CURRENT.load(Ordering::Relaxed) + 1) % NAMES.len();
    select(NAMES[i]);
}
