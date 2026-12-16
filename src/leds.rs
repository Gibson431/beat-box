//! WS2812 strip driver: SPI + DMA. Renders whatever [`Pattern`] is active.
//!
//! The LED Driver Board routes XIAO D0 through a 3V3 -> 5V level shifter to the strip data line.
//! On the XIAO ESP32-C3, D0 is GPIO2. SPI MOSI is routed there via the GPIO matrix.
//!
//! Each WS2812 bit is sent as 3 SPI bits at 2.4 MHz (~417 ns each): `100` for a 0 and `110` for a
//! 1. DMA streams the whole frame, so Wi-Fi interrupts can't cause the underruns that the
//! refill-driven RMT driver had on the C3.

use alloc::boxed::Box;
use core::sync::atomic::{AtomicU8, Ordering};
use embassy_executor::Spawner;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Ticker};
use esp_hal::Async;
use esp_hal::peripherals::{DMA_CH0, GPIO2, SPI2};
use esp_hal::spi::master::{Config, Spi, SpiDma};
use esp_hal::time::Rate;
use esp_println::println;
use smart_leds::{RGB8, gamma};

use crate::pattern::Pattern;

extern crate alloc;

/// The board's strip length; the default `N` for [`LedRunner`], [`Frame`] and [`Pattern`].
pub const NUM_LEDS: usize = 200;
/// One colour per LED: what a [`Pattern`] produces.
pub type Frame<const N: usize = NUM_LEDS> = [RGB8; N];

/// LED update rate.
const FRAMES_PER_SEC: u64 = 30;

/// Pending pattern change, picked up by the LED task on its next frame.
static NEXT_PATTERN: Signal<CriticalSectionRawMutex, Box<dyn Pattern>> = Signal::new();

/// Switches the strip to `pattern`; its clock starts at zero.
pub fn set_pattern(pattern: impl Pattern + 'static) {
    NEXT_PATTERN.signal(Box::new(pattern));
}

/// Pending brightness change (0..=255), read by the LED task every frame.
static BRIGHTNESS: AtomicU8 = AtomicU8::new(255);

/// Sets the global brightness. The current limit still applies on top of it.
pub fn set_brightness(level: u8) {
    BRIGHTNESS.store(level, Ordering::Relaxed);
}

/// Strip current budget in mA, fixed at compile time. Override with `LED_MAX_MA=800 cargo build`.
///
/// Brightness is scaled down per frame so the *estimated* draw stays under this. It is an
/// approximation (see [`LedRunner::estimate_ma`]), so leave some margin below your supply's rating.
pub const MAX_CURRENT_MA: u32 = match option_env!("LED_MAX_MA") {
    Some(s) => parse_u32(s),
    None => 500,
};

const fn parse_u32(s: &str) -> u32 {
    let b = s.as_bytes();
    let mut i = 0;
    let mut n = 0u32;
    while i < b.len() {
        assert!(
            b[i].is_ascii_digit(),
            "LED_MAX_MA must be a whole number of mA"
        );
        n = n * 10 + (b[i] - b'0') as u32;
        i += 1;
    }
    n
}

/// Approximate draw of one WS2812 colour channel at full value.
const CHANNEL_MA: u32 = 36;
/// Approximate draw of a lit-off pixel (its controller IC).
const IDLE_MA: u32 = 1;

const SPI_HZ: u32 = 2_400_000;
/// 24 colour bits per LED, 3 SPI bits per colour bit = 9 bytes per LED.
const BYTES_PER_LED: usize = 9;
/// Trailing zeros hold the line low for the >50 us reset/latch (20 bytes = ~67 us).
const RESET_BYTES: usize = 20;

/// Starts the LED task on `SPI2` + `DMA_CH0`, with data out on GPIO2 (XIAO D0).
///
/// Shows the default `pulse` pattern until another is selected.
pub fn start(spawner: Spawner, spi: SPI2<'static>, dma: DMA_CH0<'static>, pin: GPIO2<'static>) {
    crate::pattern::select("fireworks");
    spawner.spawn(task(spi, dma, pin).unwrap());
}

/// Expands one colour byte (MSB first) into 3 SPI bytes.
fn expand(byte: u8) -> [u8; 3] {
    let mut acc: u32 = 0;
    for bit in (0..8).rev() {
        acc = (acc << 3) | if byte >> bit & 1 == 1 { 0b110 } else { 0b100 };
    }
    let [_, a, b, c] = acc.to_be_bytes();
    [a, b, c]
}

/// Encodes pixels (GRB wire order) into `buf`, followed by the reset gap.
fn encode(buf: &mut [u8], pixels: &[RGB8]) {
    buf.fill(0);
    for (chunk, px) in buf.chunks_exact_mut(BYTES_PER_LED).zip(pixels) {
        for (dst, byte) in chunk.chunks_exact_mut(3).zip([px.g, px.r, px.b]) {
            dst.copy_from_slice(&expand(byte));
        }
    }
}

/// Scales every channel by `scale / 256` (`256` = unchanged).
fn scale_frame(frame: &mut [RGB8], scale: u32) {
    for px in frame {
        px.r = (px.r as u32 * scale >> 8) as u8;
        px.g = (px.g as u32 * scale >> 8) as u8;
        px.b = (px.b as u32 * scale >> 8) as u8;
    }
}

/// Drives the strip: renders the active [`Pattern`], applies gamma, brightness and the current
/// limit, and streams the result over SPI + DMA.
///
/// `N` is the number of pixels and `MAX_MA` the current budget in mA. Whenever a frame would exceed it, the whole frame is
/// dimmed by the same factor (hue is preserved) until the estimated draw fits.
pub struct LedRunner<const N: usize, const MAX_MA: u32> {
    spi: SpiDma<'static, Async>,
    buf: Box<[u8]>,
    pattern: Option<Box<dyn Pattern<N>>>,
    started: Instant,
    brightness: u8,
    /// Scale applied by the limiter on the last frame, `256` = not limited.
    limit_scale: u32,
    /// Estimated draw of the last frame, after brightness and limiting.
    last_ma: u32,
}

impl<const N: usize, const MAX_MA: u32> LedRunner<N, MAX_MA> {
    /// Bytes per frame: the pixel data plus the reset gap.
    const BUF_LEN: usize = N * BYTES_PER_LED + RESET_BYTES;

    pub fn new(spi: SPI2<'static>, dma: DMA_CH0<'static>, pin: GPIO2<'static>) -> Self {
        let spi = Spi::new(spi, Config::default().with_frequency(Rate::from_hz(SPI_HZ)))
            .unwrap()
            .with_mosi(pin)
            .with_dma(dma)
            .into_async();
        Self {
            spi,
            buf: alloc::vec![0; Self::BUF_LEN].into_boxed_slice(),
            pattern: None,
            started: Instant::now(),
            brightness: 255,
            limit_scale: 256,
            last_ma: 0,
        }
    }

    /// Switches to `pattern`; its clock restarts at zero.
    pub fn set_pattern(&mut self, pattern: Box<dyn Pattern<N>>) {
        self.pattern = Some(pattern);
        self.started = Instant::now();
    }

    /// Whether a pattern is active (nothing is drawn until one is set).
    pub fn has_pattern(&self) -> bool {
        self.pattern.is_some()
    }

    /// Sets the brightness (0..=255) applied before the current limit.
    pub fn set_brightness(&mut self, level: u8) {
        self.brightness = level;
    }

    pub fn brightness(&self) -> u8 {
        self.brightness
    }

    /// The compile-time current budget in mA.
    pub const fn max_current_ma(&self) -> u32 {
        MAX_MA
    }

    /// Estimated draw of the last frame sent, in mA.
    pub fn current_ma(&self) -> u32 {
        self.last_ma
    }

    /// How much the limiter dimmed the last frame: `1.0` = untouched, lower = limited.
    pub fn limit_factor(&self) -> f32 {
        self.limit_scale as f32 / 256.0
    }

    /// Whether the limiter dimmed the last frame.
    pub fn is_limited(&self) -> bool {
        self.limit_scale < 256
    }

    /// Estimated strip draw for `frame`: linear in channel value, [`CHANNEL_MA`] per channel at 255
    /// plus [`IDLE_MA`] per pixel. Real LEDs vary by batch, so treat it as +/-20%.
    pub fn estimate_ma(frame: &[RGB8; N]) -> u32 {
        let sum: u32 = frame
            .iter()
            .map(|p| p.r as u32 + p.g as u32 + p.b as u32)
            .sum();
        sum * CHANNEL_MA / 255 + N as u32 * IDLE_MA
    }

    /// Dims `frame` in place so its estimated draw fits in `MAX_MA`.
    fn limit(&mut self, frame: &mut [RGB8; N]) {
        let draw = Self::estimate_ma(frame);
        self.limit_scale = 256;
        if draw > MAX_MA {
            // Only the lit part scales; the idle draw is fixed.
            let idle = N as u32 * IDLE_MA;
            let lit = draw - idle;
            let budget = MAX_MA.saturating_sub(idle);
            self.limit_scale = (budget * 256 / lit).min(256);
            scale_frame(frame, self.limit_scale);
        }
        self.last_ma = Self::estimate_ma(frame);
    }

    /// Renders and sends one frame. Does nothing until a pattern is set.
    pub async fn show(&mut self) {
        let Some(pattern) = self.pattern.as_mut() else {
            return;
        };
        let mut frame: Frame<N> = [RGB8::default(); N];
        for (dst, px) in frame
            .iter_mut()
            .zip(gamma(pattern.render(self.started.elapsed()).into_iter()))
        {
            *dst = px;
        }
        scale_frame(&mut frame, self.brightness as u32 * 256 / 255);
        self.limit(&mut frame);
        encode(&mut self.buf, &frame);
        if let Err(e) = self.spi.write_async(&self.buf).await {
            println!("led spi error: {:?}", e);
        }
    }
}

/// The global [`set_pattern`] / [`set_brightness`] channels carry patterns for the board's strip,
/// so only a [`NUM_LEDS`]-long runner can be driven by them.
impl<const MAX_MA: u32> LedRunner<NUM_LEDS, MAX_MA> {
    /// Runs forever at [`FRAMES_PER_SEC`], picking up [`set_pattern`] / [`set_brightness`] calls.
    pub async fn run(&mut self) -> ! {
        let mut ticker = Ticker::every(Duration::from_hz(FRAMES_PER_SEC));
        loop {
            if let Some(next) = NEXT_PATTERN.try_take() {
                self.set_pattern(next);
            }
            self.set_brightness(BRIGHTNESS.load(Ordering::Relaxed));
            self.show().await;
            ticker.next().await;
        }
    }
}

#[embassy_executor::task]
async fn task(spi: SPI2<'static>, dma: DMA_CH0<'static>, pin: GPIO2<'static>) {
    LedRunner::<NUM_LEDS, MAX_CURRENT_MA>::new(spi, dma, pin)
        .run()
        .await
}
