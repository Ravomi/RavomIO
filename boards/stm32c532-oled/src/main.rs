//! Real bare-metal `#![no_std]` firmware driving **波特律动 STM32C532CCT6** (`F 00001`,
//! ARM Cortex-M33 @ 48 MHz / 144 MHz HSI) + **1.3" I2C OLED** (`OLED_1.3 F 00003`, CH1116/SH1106
//! 128×64 + 3-way thumbwheel `UP`/`DN`/`OK`) using `ravomio-ui` (`128 B` stack page buffer).
//!
//! Capabilities:
//! 1. Full CPUI immediate-mode UI (`col`, `row`, `label`, `bar_framed`, `button`, `list`).
//! 2. On-device hardware FPS benchmark (`[BNCH]` button or `'b'` over `/dev/ttyACM0`) measuring
//!    400 kHz Fast-Mode vs max zero-NACK Turbo I2C across Full-Screen (1024 B), Label (120 B),
//!    and ±1px Progress Bar Delta (2 B).
//! 3. Live Hot-Reload & Desktop Simulator Hardware-in-the-Loop sync over `/dev/ttyACM0`
//!    (`!T:<title>`, `!P:<0..120>`, `!I:<0|1>`, `!A:<0|1>`, `!F:<0..3>`).

#![no_std]
#![no_main]

use core::convert::Infallible;
use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};

use embedded_hal::delay::DelayNs;
use embedded_hal::digital::{ErrorType, InputPin, OutputPin};
use embedded_hal::i2c::I2c;
use ravomio_hal::{BitBangI2c, GpioKeypad, OledConfig, Ssd1306I2c};
use ravomio_ui::pal::{AtomicClock, EmbeddedPal, InputTracker, Pal, PalEvent, elapsed_ms};
use ravomio_ui::{
    AnimContext, Animator, ButtonVariant, Canvas, Color, DamageList, DialogAction, FONT_5X7,
    FONT_CJK_12_1BPP, FixedText, FrameStats, IRect, IconName, Input, MonoPageBuffer, MonoPageSink,
    StatusState, Style, Theme, Tone, Ui, render_mono_pages,
};

// --- STM32C532CCT6 Register Map (from ST CMSIS stm32c532xx.h) ---
const FLASH_ACR: *mut u32 = 0x4002_2000 as *mut u32;
const ICACHE_CR: *mut u32 = 0x4003_0400 as *mut u32;

const RCC_BASE: usize = 0x4402_0C00;
const RCC_CR1: *mut u32 = RCC_BASE as *mut u32;
const RCC_CFGR1: *mut u32 = (RCC_BASE + 0x01C) as *mut u32;
const RCC_AHB2ENR: *mut u32 = (RCC_BASE + 0x08C) as *mut u32;
const RCC_APB1LENR: *mut u32 = (RCC_BASE + 0x09C) as *mut u32;

const GPIOA_BASE: usize = 0x4202_0000;
const GPIOB_BASE: usize = 0x4202_0400;
const GPIOE_BASE: usize = 0x4202_1000;

const USART2_BASE: usize = 0x4000_4400;
const USART2_CR1: *mut u32 = USART2_BASE as *mut u32;
const USART2_BRR: *mut u32 = (USART2_BASE + 0x0C) as *mut u32;
const USART2_ISR: *const u32 = (USART2_BASE + 0x1C) as *const u32;
const USART2_ICR: *mut u32 = (USART2_BASE + 0x20) as *mut u32;
const USART2_RDR: *const u32 = (USART2_BASE + 0x24) as *const u32;
const USART2_TDR: *mut u32 = (USART2_BASE + 0x28) as *mut u32;

const SYST_CSR: *mut u32 = 0xE000_E010 as *mut u32;
const SYST_RVR: *mut u32 = 0xE000_E014 as *mut u32;
const SYST_CVR: *mut u32 = 0xE000_E018 as *mut u32;
const SCB_VTOR: *mut u32 = 0xE000_ED08 as *mut u32;

const SYSCLK_HZ: u32 = 144_000_000;
const TICKS_PER_US: u32 = SYSCLK_HZ / 1_000_000; // 144 ticks/us @ 144 MHz HSIS
const SYSTICK_RELOAD: u32 = (SYSCLK_HZ / 1_000) - 1; // 143_999 (1 ms @ 144 MHz)

static CLOCK: AtomicClock = AtomicClock::new(0);

#[repr(C)]
union Vector {
    ptr: *const u8,
    reset: unsafe extern "C" fn() -> !,
    handler: unsafe extern "C" fn(),
}

unsafe impl Sync for Vector {}

unsafe extern "C" {
    static _estack: u8;
    static _sidata: u32;
    static mut _sdata: u32;
    static mut _edata: u32;
    static mut _sbss: u32;
    static mut _ebss: u32;
}

#[unsafe(link_section = ".vectors")]
#[used]
static VECTOR_TABLE: [Vector; 16] = [
    Vector {
        ptr: &raw const _estack,
    },
    Vector {
        reset: Reset_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: HardFault_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: Default_Handler,
    },
    Vector {
        handler: SysTick_Handler,
    },
];

/// # Safety
/// Only the Cortex-M33 core may invoke this through the vector table; never call it from Rust.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Reset_Handler() -> ! {
    unsafe {
        let mut src = &raw const _sidata;
        let mut dst = &raw mut _sdata;
        let end = &raw mut _edata;
        while dst < end {
            write_volatile(dst, read_volatile(src));
            src = src.add(1);
            dst = dst.add(1);
        }

        let mut bss = &raw mut _sbss;
        let bss_end = &raw mut _ebss;
        while bss < bss_end {
            write_volatile(bss, 0);
            bss = bss.add(1);
        }

        write_volatile(SCB_VTOR, 0x0800_0000);
        core::arch::asm!("cpsie i", options(nomem, nostack));
    }

    app::firmware_main()
}

/// # Safety
/// Only the Cortex-M33 core may invoke this through the vector table; never call it from Rust.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SysTick_Handler() {
    CLOCK.tick(1);
}

/// # Safety
/// Only the Cortex-M33 core may invoke this through the vector table; never call it from Rust.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn HardFault_Handler() {
    uart_write_str("\r\n[FAULT] HardFault!\r\n");
    loop {
        core::hint::spin_loop();
    }
}

/// # Safety
/// Only the Cortex-M33 core may invoke this through the vector table; never call it from Rust.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Default_Handler() {
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    uart_write_str("\r\n[PANIC] firmware halted\r\n");
    loop {
        core::hint::spin_loop();
    }
}

#[derive(Clone, Copy)]
struct Stm32Pin {
    port_base: usize,
    pin: u8,
}

impl Stm32Pin {
    const fn new(port_base: usize, pin: u8) -> Self {
        Self { port_base, pin }
    }

    fn moder(&self) -> *mut u32 {
        self.port_base as *mut u32
    }
    fn otyper(&self) -> *mut u32 {
        (self.port_base + 0x04) as *mut u32
    }
    fn ospeedr(&self) -> *mut u32 {
        (self.port_base + 0x08) as *mut u32
    }
    fn pupdr(&self) -> *mut u32 {
        (self.port_base + 0x0C) as *mut u32
    }
    fn idr(&self) -> *const u32 {
        (self.port_base + 0x10) as *const u32
    }
    fn bsrr(&self) -> *mut u32 {
        (self.port_base + 0x18) as *mut u32
    }
    fn afr(&self, idx: usize) -> *mut u32 {
        (self.port_base + 0x20 + idx * 4) as *mut u32
    }

    fn into_fast_push_pull_high(self) -> Self {
        let shift = (self.pin as u32) * 2;
        unsafe {
            write_volatile(self.bsrr(), 1u32 << self.pin);
            let otyper = read_volatile(self.otyper()) & !(1u32 << self.pin);
            write_volatile(self.otyper(), otyper);
            let ospeedr = read_volatile(self.ospeedr()) | (0b11 << shift);
            write_volatile(self.ospeedr(), ospeedr);
            let pupdr = (read_volatile(self.pupdr()) & !(0b11 << shift)) | (0b01 << shift);
            write_volatile(self.pupdr(), pupdr);
            let moder = (read_volatile(self.moder()) & !(0b11 << shift)) | (0b01 << shift);
            write_volatile(self.moder(), moder);
        }
        self
    }

    fn into_push_pull_output(self) -> Self {
        let shift = (self.pin as u32) * 2;
        unsafe {
            write_volatile(self.bsrr(), 1u32 << (self.pin + 16));
            let otyper = read_volatile(self.otyper()) & !(1u32 << self.pin);
            write_volatile(self.otyper(), otyper);
            let pupdr = read_volatile(self.pupdr()) & !(0b11 << shift);
            write_volatile(self.pupdr(), pupdr);
            let moder = (read_volatile(self.moder()) & !(0b11 << shift)) | (0b01 << shift);
            write_volatile(self.moder(), moder);
        }
        self
    }

    fn into_open_drain_pullup(self) -> Self {
        let shift = (self.pin as u32) * 2;
        unsafe {
            write_volatile(self.bsrr(), 1u32 << self.pin);
            let otyper = read_volatile(self.otyper()) | (1u32 << self.pin);
            write_volatile(self.otyper(), otyper);

            // Very High Speed (0b11) for crisp I2C Fm+ edges
            let ospeedr = read_volatile(self.ospeedr()) | (0b11 << shift);
            write_volatile(self.ospeedr(), ospeedr);

            let pupdr = (read_volatile(self.pupdr()) & !(0b11 << shift)) | (0b01 << shift);
            write_volatile(self.pupdr(), pupdr);

            let moder = (read_volatile(self.moder()) & !(0b11 << shift)) | (0b01 << shift);
            write_volatile(self.moder(), moder);
        }
        self
    }

    fn into_floating_input(self) -> Self {
        let shift = (self.pin as u32) * 2;
        unsafe {
            let moder = read_volatile(self.moder()) & !(0b11 << shift);
            write_volatile(self.moder(), moder);
            let pupdr = read_volatile(self.pupdr()) & !(0b11 << shift);
            write_volatile(self.pupdr(), pupdr);
        }
        self
    }

    fn into_input_pull(self, pull: u32) -> Self {
        let shift = (self.pin as u32) * 2;
        unsafe {
            let moder = read_volatile(self.moder()) & !(0b11 << shift);
            write_volatile(self.moder(), moder);
            let pupdr = (read_volatile(self.pupdr()) & !(0b11 << shift)) | ((pull & 0b11) << shift);
            write_volatile(self.pupdr(), pupdr);
        }
        self
    }

    fn into_af_push_pull(self, af: u32) -> Self {
        let shift = (self.pin as u32) * 2;
        let afr_idx = (self.pin / 8) as usize;
        let afr_shift = ((self.pin % 8) as u32) * 4;
        unsafe {
            let otyper = read_volatile(self.otyper()) & !(1u32 << self.pin);
            write_volatile(self.otyper(), otyper);

            let ospeedr = (read_volatile(self.ospeedr()) & !(0b11 << shift)) | (0b10 << shift);
            write_volatile(self.ospeedr(), ospeedr);

            let pupdr = (read_volatile(self.pupdr()) & !(0b11 << shift)) | (0b01 << shift);
            write_volatile(self.pupdr(), pupdr);

            let afr_val = (read_volatile(self.afr(afr_idx)) & !(0xF << afr_shift))
                | ((af & 0xF) << afr_shift);
            write_volatile(self.afr(afr_idx), afr_val);

            let moder = (read_volatile(self.moder()) & !(0b11 << shift)) | (0b10 << shift);
            write_volatile(self.moder(), moder);
        }
        self
    }

    #[inline]
    fn read_level(&self) -> bool {
        unsafe { (read_volatile(self.idr()) & (1u32 << self.pin)) != 0 }
    }
}

impl ErrorType for Stm32Pin {
    type Error = Infallible;
}

impl OutputPin for Stm32Pin {
    #[inline]
    fn set_low(&mut self) -> Result<(), Self::Error> {
        unsafe {
            write_volatile(self.bsrr(), 1u32 << (self.pin + 16));
        }
        Ok(())
    }

    #[inline]
    fn set_high(&mut self) -> Result<(), Self::Error> {
        unsafe {
            write_volatile(self.bsrr(), 1u32 << self.pin);
        }
        Ok(())
    }
}

impl InputPin for Stm32Pin {
    #[inline]
    fn is_high(&mut self) -> Result<bool, Self::Error> {
        Ok(self.read_level())
    }

    #[inline]
    fn is_low(&mut self) -> Result<bool, Self::Error> {
        Ok(!self.read_level())
    }
}

#[derive(Clone, Copy, Default)]
struct SysTickDelay;

impl DelayNs for SysTickDelay {
    #[inline(always)]
    fn delay_ns(&mut self, ns: u32) {
        if ns == 0 {
            return;
        }
        // Pure 32-bit arithmetic (no software u64 division!):
        // At 144 MHz, 144 / 1000 ~= 147 / 1024 (`(ns * 147) >> 10`) for sub-millisecond waits.
        if ns <= 20_000 {
            let target_ticks = ((ns * 147) >> 10).max(1);
            let reload = SYSTICK_RELOAD + 1;
            let mut elapsed = 0u32;
            let mut last = unsafe { read_volatile(SYST_CVR) & 0x00FF_FFFF };
            while elapsed < target_ticks {
                let now = unsafe { read_volatile(SYST_CVR) & 0x00FF_FFFF };
                let delta = if last >= now {
                    last - now
                } else {
                    last + reload - now
                };
                elapsed += delta;
                last = now;
            }
        } else {
            let mut rem_us = ns / 1_000;
            while rem_us > 0 {
                let chunk = rem_us.min(10);
                self.delay_ns(chunk * 1_000);
                rem_us -= chunk;
            }
        }
    }
}

/// High-resolution microsecond timestamp combining 1 ms `CLOCK` + 144 MHz `SYST_CVR`.
fn now_us() -> u64 {
    loop {
        let ms1 = ravomio_ui::Clock::now_ms(&CLOCK) as u64;
        let cvr = unsafe { read_volatile(SYST_CVR) & 0x00FF_FFFF } as u64;
        let ms2 = ravomio_ui::Clock::now_ms(&CLOCK) as u64;
        if ms1 == ms2 {
            let sub_us = ((SYSTICK_RELOAD as u64).saturating_sub(cvr)) / (TICKS_PER_US as u64);
            return ms1 * 1_000 + sub_us;
        }
    }
}

fn init_clocks_uart_systick() {
    unsafe {
        // 1. Set Flash read latency to 4 wait states before switching to 144 MHz HSIS
        let acr = (read_volatile(FLASH_ACR) & !0xF) | 4;
        write_volatile(FLASH_ACR, acr);
        while (read_volatile(FLASH_ACR) & 0xF) != 4 {}

        // 2. Enable Cortex-M33 Instruction Cache (ICACHE) for zero-wait-state loop execution
        write_volatile(ICACHE_CR, read_volatile(ICACHE_CR) | 1);

        // 3. Enable 144 MHz HSIS oscillator and switch SYSCLK to HSIS
        write_volatile(RCC_CR1, read_volatile(RCC_CR1) | 1); // HSISON
        while (read_volatile(RCC_CR1) & (1 << 4)) == 0 {} // wait HSISRDY
        let cfgr1 = (read_volatile(RCC_CFGR1) & !0x3) | 0x1; // SW = HSIS
        write_volatile(RCC_CFGR1, cfgr1);
        while ((read_volatile(RCC_CFGR1) >> 3) & 0x3) != 0x1 {} // wait SWS == HSIS

        // 4. Enable GPIOA, GPIOB, GPIOE clocks
        let ahb2 = read_volatile(RCC_AHB2ENR) | (1 << 0) | (1 << 1) | (1 << 4);
        write_volatile(RCC_AHB2ENR, ahb2);
        let _ = read_volatile(RCC_AHB2ENR);

        let apb1 = read_volatile(RCC_APB1LENR) | (1 << 17);
        write_volatile(RCC_APB1LENR, apb1);
        let _ = read_volatile(RCC_APB1LENR);

        Stm32Pin::new(GPIOA_BASE, 2).into_af_push_pull(7);
        Stm32Pin::new(GPIOA_BASE, 3).into_af_push_pull(7);

        // 144_000_000 / 115_200 = 1250 (exact 0.00% baud error!)
        write_volatile(USART2_CR1, 0);
        write_volatile(USART2_BRR, SYSCLK_HZ / 115_200);
        write_volatile(USART2_CR1, (1 << 3) | (1 << 2) | (1 << 0));

        write_volatile(SYST_CSR, 0);
        write_volatile(SYST_RVR, SYSTICK_RELOAD);
        write_volatile(SYST_CVR, 0);
        write_volatile(SYST_CSR, 0x07);
    }
}

fn uart_write_byte(b: u8) {
    unsafe {
        while (read_volatile(USART2_ISR) & (1 << 7)) == 0 {}
        write_volatile(USART2_TDR, b as u32);
    }
}

fn uart_write_str(s: &str) {
    for &b in s.as_bytes() {
        uart_write_byte(b);
    }
}

fn uart_try_read_byte() -> Option<u8> {
    unsafe {
        let isr = read_volatile(USART2_ISR);
        if (isr & (1 << 3)) != 0 {
            write_volatile(USART2_ICR, 1 << 3);
        }
        if (isr & (1 << 5)) != 0 {
            Some((read_volatile(USART2_RDR) & 0xFF) as u8)
        } else {
            None
        }
    }
}

fn i2c_bus_recover(scl: &mut Stm32Pin, sda: &mut Stm32Pin, delay: &mut SysTickDelay) {
    let _ = sda.set_high();
    let _ = scl.set_high();
    delay.delay_us(10);
    for _ in 0..9 {
        let _ = scl.set_low();
        delay.delay_us(5);
        let _ = scl.set_high();
        delay.delay_us(5);
    }
    let _ = sda.set_low();
    delay.delay_us(5);
    let _ = scl.set_high();
    delay.delay_us(5);
    let _ = sda.set_high();
    delay.delay_us(10);
}

#[derive(Clone, Copy)]
struct PinLayout {
    name: &'static str,
    sda: Stm32Pin,
    scl: Stm32Pin,
    up: Stm32Pin,
    dn: Stm32Pin,
    ok: Stm32Pin,
}

const CANDIDATE_LAYOUTS: [PinLayout; 4] = [
    PinLayout {
        name: "SDA=PB2, SCL=PA7, UP=PB10, DN=PB1, OK=PB0",
        sda: Stm32Pin::new(GPIOB_BASE, 2),
        scl: Stm32Pin::new(GPIOA_BASE, 7),
        up: Stm32Pin::new(GPIOB_BASE, 10),
        dn: Stm32Pin::new(GPIOB_BASE, 1),
        ok: Stm32Pin::new(GPIOB_BASE, 0),
    },
    PinLayout {
        name: "SDA=PB2, SCL=PA6, UP=PB10, DN=PB1, OK=PB0",
        sda: Stm32Pin::new(GPIOB_BASE, 2),
        scl: Stm32Pin::new(GPIOA_BASE, 6),
        up: Stm32Pin::new(GPIOB_BASE, 10),
        dn: Stm32Pin::new(GPIOB_BASE, 1),
        ok: Stm32Pin::new(GPIOB_BASE, 0),
    },
    PinLayout {
        name: "SDA=PB10, SCL=PB1, UP=PB0, DN=PA7, OK=PA6",
        sda: Stm32Pin::new(GPIOB_BASE, 10),
        scl: Stm32Pin::new(GPIOB_BASE, 1),
        up: Stm32Pin::new(GPIOB_BASE, 0),
        dn: Stm32Pin::new(GPIOA_BASE, 7),
        ok: Stm32Pin::new(GPIOA_BASE, 6),
    },
    PinLayout {
        name: "SDA=PB9, SCL=PB8, UP=PB7, DN=PB6, OK=PB5",
        sda: Stm32Pin::new(GPIOB_BASE, 9),
        scl: Stm32Pin::new(GPIOB_BASE, 8),
        up: Stm32Pin::new(GPIOB_BASE, 7),
        dn: Stm32Pin::new(GPIOB_BASE, 6),
        ok: Stm32Pin::new(GPIOB_BASE, 5),
    },
];

fn probe_oled_layout(delay: &mut SysTickDelay) -> Option<(PinLayout, u8)> {
    for layout in CANDIDATE_LAYOUTS {
        let mut scl = layout.scl.into_open_drain_pullup();
        let mut sda = layout.sda.into_open_drain_pullup();
        delay.delay_us(50);
        if scl.read_level() && sda.read_level() {
            i2c_bus_recover(&mut scl, &mut sda, delay);
            let mut i2c = BitBangI2c::fast_mode_400khz(scl, sda, *delay);
            for addr in [0x3Cu8, 0x3Du8] {
                // Verify both address and command byte ACK (`0x00, 0xA4` = Display Resume)
                if i2c.write(addr, &[0x00, 0xA4]).is_ok() {
                    return Some((layout, addr));
                }
            }
            let (scl_back, sda_back, _) = i2c.into_parts();
            let _ = scl_back.into_floating_input();
            let _ = sda_back.into_floating_input();
        } else {
            let _ = scl.into_floating_input();
            let _ = sda.into_floating_input();
        }
    }
    None
}

mod app;
