use crate::{model::Counter, view};
use embedded_hal::spi::SpiBus;
use esp_hal::{
    delay::Delay,
    gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull},
    spi::{
        Mode,
        master::{Config, Spi},
    },
    time::{Instant, Rate},
};

pub fn run(p: esp_hal::peripherals::Peripherals) -> ! {
    let delay = Delay::new();
    let mut light = Output::new(p.GPIO8, Level::High, OutputConfig::default());
    let mut dc = Output::new(p.GPIO4, Level::Low, OutputConfig::default());
    let clock = Output::new(p.GPIO7, Level::High, OutputConfig::default());
    let config = Config::default()
        .with_frequency(Rate::from_mhz(20))
        .with_mode(Mode::_3);
    let mut spi = Spi::new(p.SPI2, config).unwrap().with_mosi(p.GPIO6);
    spi.write(&[0]).unwrap();
    spi.flush().unwrap();
    let mut spi = spi.with_sck(clock.into_peripheral_output());
    let mut send = |data: bool, bytes: &[u8]| {
        if data {
            dc.set_high()
        } else {
            dc.set_low()
        }
        delay.delay_micros(1);
        spi.write(bytes).unwrap();
        spi.flush().unwrap();
    };
    for _ in 0..2 {
        send(false, &[1]);
        delay.delay_millis(150);
    }
    send(false, &[0x11]);
    delay.delay_millis(120);
    send(false, &[0x3a]);
    send(true, &[0x55]);
    send(false, &[0x36]);
    send(true, &[0x60]);
    send(false, &[0x13]);
    delay.delay_millis(10);
    send(false, &[0x21]);
    let pull = InputConfig::default().with_pull(Pull::Up);
    let keys = [Input::new(p.GPIO1, pull), Input::new(p.GPIO5, pull)];
    let mut held = [false; 2];
    let mut counter = Counter::default();
    let mut tick = Instant::now();
    let mut first = true;
    let mut dirty = true;
    loop {
        if tick.elapsed().as_millis() >= 1000 {
            counter.advance();
            tick = Instant::now();
            dirty = true;
        }
        for (i, key) in keys.iter().enumerate() {
            let down = key.is_low();
            if down
                && !held[i]
                && let Some(action) = ravomio_ui::press(&view::dashboard(&counter), i)
            {
                view::apply(&mut counter, action);
                tick = Instant::now();
                dirty = true;
            }
            held[i] = down;
        }
        if dirty {
            send(false, &[0x2a]);
            send(true, &[0, 0, 1, 27]);
            send(false, &[0x2b]);
            send(true, &[0, 0, 0, 239]);
            send(false, &[0x2c]);
            ravomio_ui::render(&view::dashboard(&counter), |bytes| send(true, bytes));
            if first {
                send(false, &[0x29]);
                delay.delay_millis(20);
                light.set_low();
                first = false;
            }
            esp_println::println!("Progress: {} / {}", counter.value(), Counter::MAX);
            dirty = false;
        }
        delay.delay_millis(20);
    }
}
