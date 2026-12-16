use embassy_time::Duration;
use smart_leds::RGB8;
use smart_leds::hsv::{Hsv, hsv2rgb};

use super::Pattern;
use crate::leds::Frame;

/// Fireworks tracked at once.
const SLOTS: usize = 4;

/// Particle speeds, as a fraction of the burst's top speed. Each is thrown in both directions
/// along the strip, so a burst is `2 * SPEEDS.len()` particles, identical every time.
const SPEEDS: [f32; 4] = [1.0, 0.7, 0.4, 0.15];
/// Hue shift per particle ring, so a burst has a little colour variety.
const HUE_STEP: u8 = 12;
/// How far back in time a rocket's trail reaches, in seconds. Longer than a frame so that the
/// trail always overlaps where the head was last frame.
const TRAIL_SECS: f32 = 0.15;

/// Launches from either end of the strip, climbs to a random height, then bursts into
/// deterministic particles that decelerate and fade. Each slot is respawned after its timeout.
pub struct Fireworks {
    rng: u32,
    slots: [Slot; SLOTS],
}

#[derive(Clone, Copy, Default)]
struct Slot {
    /// Launch time in microseconds since the pattern started; may be in the future (idle).
    start_us: u64,
    /// Seconds from launch to burst.
    flight: f32,
    /// Seconds from burst until the firework times out.
    life: f32,
    origin: f32,
    target: f32,
    hue: u8,
}

impl Fireworks {
    pub fn new(seed: u32) -> Self {
        Self {
            rng: seed | 1,
            slots: [Slot::default(); SLOTS],
        }
    }

    /// xorshift32.
    fn next(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    /// Uniform in `lo..hi`.
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (self.next() >> 8) as f32 / (1u32 << 24) as f32 * (hi - lo)
    }

    /// Re-arms `slot` to launch a random delay after `now_us`.
    fn respawn(&mut self, slot: usize, now_us: u64, n: usize) {
        let last = (n - 1) as f32;
        let from_left = self.next() & 1 == 0;
        let reach = self.range(0.25, 0.6) * last;
        let (origin, target) = if from_left {
            (0.0, reach)
        } else {
            (last, last - reach)
        };
        let delay = self.range(0.1, 1.5);
        self.slots[slot] = Slot {
            start_us: now_us + (delay * 1e6) as u64,
            flight: self.range(0.6, 1.1),
            life: self.range(0.9, 1.5),
            origin,
            target,
            hue: self.next() as u8,
        };
    }
}

impl Default for Fireworks {
    fn default() -> Self {
        Self::new(0x9E37_79B9)
    }
}

fn add(frame: &mut [RGB8], pos: f32, color: RGB8) {
    let i = libm::roundf(pos);
    if i < 0.0 || i >= frame.len() as f32 {
        return;
    }
    let px = &mut frame[i as usize];
    *px = RGB8 {
        r: px.r.saturating_add(color.r),
        g: px.g.saturating_add(color.g),
        b: px.b.saturating_add(color.b),
    };
}

fn color(hue: u8, level: f32) -> RGB8 {
    hsv2rgb(Hsv {
        hue,
        sat: 255,
        val: (level.clamp(0.0, 1.0) * 255.0) as u8,
    })
}

impl<const N: usize> Pattern<N> for Fireworks {
    fn render(&mut self, t: Duration) -> Frame<N> {
        let mut frame = [RGB8::default(); N];
        if N < 2 {
            return frame;
        }
        let now_us = t.as_micros();
        let top_speed = N as f32 * 0.2;

        for i in 0..SLOTS {
            let s = self.slots[i];
            // The default (all-zero) slot has life 0, so it times out and spawns on frame one.
            if now_us >= s.start_us + ((s.flight + s.life) * 1e6) as u64 {
                self.respawn(i, now_us, N);
                continue;
            }
            if now_us < s.start_us {
                continue;
            }
            let el = (now_us - s.start_us) as f32 / 1e6;

            if el < s.flight {
                // Rocket: decelerates as it climbs (ease-out). The trail is every pixel between
                // where the head was `TRAIL_SECS` ago and where it is now, fading toward the tail.
                let pos = |secs: f32| {
                    let u = (secs / s.flight).max(0.0);
                    s.origin + (s.target - s.origin) * (1.0 - (1.0 - u) * (1.0 - u))
                };
                let head = pos(el);
                let tail = pos(el - TRAIL_SECS);
                let dist = libm::fabsf(head - tail);
                // Steps of at least one pixel, so no pixel is lit twice.
                let steps = if dist < 1.0 { 0 } else { dist as usize };
                for j in 0..=steps {
                    let f = if steps == 0 {
                        1.0
                    } else {
                        j as f32 / steps as f32
                    };
                    add(&mut frame, tail + (head - tail) * f, color(s.hue, f * f));
                }
            } else {
                // Burst: particles slow to a stop at `life` and fade out.
                let a = el - s.flight;
                let u = a / s.life;
                let travel = top_speed * a * (1.0 - 0.5 * u);
                let level = (1.0 - u) * (1.0 - u);
                for (ring, speed) in SPEEDS.iter().enumerate() {
                    let c = color(s.hue.wrapping_add(HUE_STEP * ring as u8), level);
                    add(&mut frame, s.target + travel * speed, c);
                    add(&mut frame, s.target - travel * speed, c);
                }
            }
        }
        frame
    }
}
