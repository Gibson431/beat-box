use embassy_time::Duration;
use smart_leds::RGB8;

use super::Pattern;
use crate::leds::Frame;

/// Every LED the same colour.
pub struct Solid(pub RGB8);

impl<const N: usize> Pattern<N> for Solid {
    fn render(&mut self, _t: Duration) -> Frame<N> {
        [self.0; N]
    }
}
