use embassy_time::Duration;
use smart_leds::RGB8;

use super::Pattern;
use crate::leds::Frame;

const RED: RGB8 = RGB8 { r: 255, g: 0, b: 0 };
const GREEN: RGB8 = RGB8 { r: 0, g: 255, b: 0 };
const WHITE: RGB8 = RGB8 {
    r: 255,
    g: 255,
    b: 255,
};

#[derive(Clone, Copy)]
pub enum Motion {
    /// The two colours trade places every step; the off LEDs stay off.
    Swap,
    /// The whole pattern, off LEDs included, moves one LED along the strip every step.
    Scroll,
}

/// Colour A, off, colour B, off repeating along the strip, advanced one step every `period`.
pub struct Christmas {
    pub period: Duration,
    pub colors: [RGB8; 2],
    pub motion: Motion,
}

impl Christmas {
    /// Green and red, swapping.
    pub fn classic(period: Duration) -> Self {
        Self {
            period,
            colors: [GREEN, RED],
            motion: Motion::Swap,
        }
    }

    /// Red and white, scrolling along the strip.
    pub fn candy_cane(period: Duration) -> Self {
        Self {
            period,
            colors: [WHITE, RED],
            motion: Motion::Scroll,
        }
    }
}

impl<const N: usize> Pattern<N> for Christmas {
    fn render(&mut self, t: Duration) -> Frame<N> {
        let step = (t.as_micros() / self.period.as_micros().max(1)) as usize;
        let mut frame = [RGB8::default(); N];
        for (i, px) in frame.iter_mut().enumerate() {
            let (slot, color_step) = match self.motion {
                Motion::Swap => (i % 4, step),
                Motion::Scroll => ((i + step % 4) % 4, 0),
            };
            *px = if slot % 2 == 1 {
                RGB8::default()
            } else {
                self.colors[(slot / 2 + color_step) % 2]
            };
        }
        frame
    }
}
