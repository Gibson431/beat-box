#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::gpio::{Input, InputConfig, Pull};
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;

mod leds;
mod pattern;
mod ui;

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0);

    esp_alloc::heap_allocator!(size: 72 * 1024);

    println!("beat-box booted");

    ui::start(spawner, peripherals.WIFI);

    // spawner.spawn(heartbeat().unwrap());
    leds::start(
        spawner,
        peripherals.SPI2,
        peripherals.DMA_CH0,
        peripherals.GPIO2,
    );

    // Board USER KEY is XIAO D3 (GPIO5 on ESP32-C3), active-low with an on-board pull-up.
    let button = Input::new(
        peripherals.GPIO5,
        InputConfig::default().with_pull(Pull::Up),
    );
    spawner.spawn(button_task(button).unwrap());

    loop {
        Timer::after(Duration::from_secs(10)).await;
    }
}

#[embassy_executor::task]
async fn heartbeat() {
    let mut n: u32 = 0;
    loop {
        println!("tick {n}");
        n = n.wrapping_add(1);
        Timer::after(Duration::from_secs(1)).await;
    }
}

#[embassy_executor::task]
async fn button_task(mut button: Input<'static>) {
    loop {
        button.wait_for_falling_edge().await;
        Timer::after(Duration::from_millis(30)).await;
        if !button.is_low() {
            continue;
        }
        pattern::next();
        println!("pattern {}", pattern::current());
        button.wait_for_high().await;
        Timer::after(Duration::from_millis(30)).await;
    }
}
