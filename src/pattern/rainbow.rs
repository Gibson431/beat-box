use embassy_time::Duration;
use smart_leds::RGB8;
use smart_leds::hsv::{Hsv, hsv2rgb};

use super::{Pattern, phase};
use crate::leds::Frame;

/// A rainbow that scrolls along the strip once per `period`.
pub struct Rainbow {
    pub period: Duration,
}

impl<const N: usize> Pattern<N> for Rainbow {
    fn render(&mut self, t: Duration) -> Frame<N> {
        let base = phase(t, self.period);
        let mut frame = [RGB8::default(); N];
        for (i, px) in frame.iter_mut().enumerate() {
            let h = base + i as f32 / N as f32;
            let hue = h - libm::floorf(h);
            *px = hsv2rgb(Hsv {
                hue: (hue * 255.0) as u8,
                sat: 255,
                val: 255,
            });
        }
        frame
    }
}
