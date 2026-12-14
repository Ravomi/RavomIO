#![no_std]
#![no_main]

#[cfg(feature = "catcat")]
mod catcat;
mod model;
#[cfg(feature = "catcat")]
mod view;
#[cfg(not(feature = "catcat"))]
use model::Counter;

esp_bootloader_esp_idf::esp_app_desc!();

#[cfg(feature = "catcat")]
#[esp_hal::main]
fn main() -> ! {
    catcat::run(esp_hal::init(esp_hal::Config::default()))
}

#[cfg(not(feature = "catcat"))]
#[esp_hal::main]
fn main() -> ! {
    let _peripherals = esp_hal::init(esp_hal::Config::default());
    let delay = esp_hal::delay::Delay::new();
    let mut counter = Counter::default();
    loop {
        esp_println::println!("Progress: {} / {}", counter.value(), Counter::MAX);
        delay.delay_millis(1000);
        counter.advance();
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
