use embassy_time::Duration;
use smart_leds::{RGB8, brightness};

use super::{Pattern, phase, raised_sine};
use crate::leds::Frame;

/// Whole strip fades up and down on a sine wave.
pub struct Pulse {
    pub color: RGB8,
    pub period: Duration,
}

impl<const N: usize> Pattern<N> for Pulse {
    fn render(&mut self, t: Duration) -> Frame<N> {
        let level = (raised_sine(phase(t, self.period)) * 255.0 + 0.5) as u8;
        let mut frame = [RGB8::default(); N];
        for (dst, px) in frame
            .iter_mut()
            .zip(brightness([self.color; N].into_iter(), level))
        {
            *dst = px;
        }
        frame
    }
}
