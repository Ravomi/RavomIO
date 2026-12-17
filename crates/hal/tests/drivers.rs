//! Driver tests with mocked SPI/I2C/GPIO buses.

use core::convert::Infallible;

use ravomio_ui::{Color, DamageList, IRect, InputSource, MonoPageSink, PalEvent, Rgb565};

mod embedded_hal_tests {
    use super::*;
    use embedded_hal::delay::DelayNs;
    use embedded_hal::digital::{ErrorType as PinErr, InputPin, OutputPin};
    use embedded_hal::i2c::{ErrorType as I2cErr, I2c, Operation as I2cOp};
    use embedded_hal::spi::{ErrorType as SpiErr, Operation as SpiOp, SpiDevice};
    use ravomio_hal::{
        BitBangI2c, BitBangI2cError, GpioKeypad, NoPin, OledConfig, Ssd1306I2c, Ssd1306Spi, St7789,
        St7789Config,
    };
    use ravomio_ui::render_strips;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct NoopDelay;
    impl DelayNs for NoopDelay {
        fn delay_ns(&mut self, _: u32) {}
    }

    #[derive(Clone, Default)]
    struct SharedPinState {
        dc_high: Rc<RefCell<bool>>,
    }

    struct MockDcPin(SharedPinState);
    impl PinErr for MockDcPin {
        type Error = Infallible;
    }
    impl OutputPin for MockDcPin {
        fn set_low(&mut self) -> Result<(), Self::Error> {
            *self.0.dc_high.borrow_mut() = false;
            Ok(())
        }
        fn set_high(&mut self) -> Result<(), Self::Error> {
            *self.0.dc_high.borrow_mut() = true;
            Ok(())
        }
    }

    struct RecordingSpi {
        pin: SharedPinState,
        cmds: Vec<u8>,
        data_bytes: Vec<u8>,
    }

    impl SpiErr for RecordingSpi {
        type Error = Infallible;
    }

    impl SpiDevice<u8> for RecordingSpi {
        fn transaction(&mut self, ops: &mut [SpiOp<'_, u8>]) -> Result<(), Self::Error> {
            let is_data = *self.pin.dc_high.borrow();
            for op in ops {
                if let SpiOp::Write(buf) = op {
                    if is_data {
                        self.data_bytes.extend_from_slice(buf);
                    } else {
                        self.cmds.extend_from_slice(buf);
                    }
                }
            }
            Ok(())
        }
    }

    #[test]
    fn st7789_spi_driver_sets_caset_raset_with_offset_and_streams_be_rgb565() {
        let state = SharedPinState::default();
        let spi = RecordingSpi {
            pin: state.clone(),
            cmds: Vec::new(),
            data_bytes: Vec::new(),
        };
        let mut st = St7789::without_rst(spi, MockDcPin(state), St7789Config::catcat_284x240());
        st.init(&mut NoopDelay).unwrap();

        let (mut spi, dc, _) = st.into_parts();
        assert!(spi.cmds.contains(&0x11)); // SLPOUT
        assert!(spi.cmds.contains(&0x29)); // DISPON
        spi.cmds.clear();
        spi.data_bytes.clear();

        let mut st = St7789::without_rst(spi, dc, St7789Config::catcat_284x240());
        let mut strip = [Rgb565::BLACK; 64];
        let mut dmg = DamageList::<2>::new();
        // 1px * 4h dirty strip at x=10, y=20 (with x_offset=18 -> XS=28, XE=28, YS=20, YE=23)
        let rect = IRect::new(10, 20, 1, 4);
        dmg.push(rect);
        let stats = render_strips(&dmg, Color::WHITE, &mut strip, &mut st, |_c| {}).unwrap();
        assert_eq!(stats.bytes, 8);

        let (spi, _, _) = st.into_parts();
        assert_eq!(spi.cmds, vec![0x2A, 0x2B, 0x2C]);
        // CASET (4B) + RASET (4B) + 4 white pixels (8B = 0xFF * 8)
        assert_eq!(
            spi.data_bytes,
            vec![
                0, 28, 0, 28, // CASET: XS=28, XE=28
                0, 20, 0, 23, // RASET: YS=20, YE=23
                0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            ]
        );
    }

    struct RecordingI2c {
        packets: Vec<(u8, Vec<u8>)>,
    }

    impl I2cErr for RecordingI2c {
        type Error = Infallible;
    }

    impl I2c for RecordingI2c {
        fn transaction(&mut self, addr: u8, ops: &mut [I2cOp<'_>]) -> Result<(), Self::Error> {
            for op in ops {
                if let I2cOp::Write(b) = op {
                    self.packets.push((addr, b.to_vec()));
                }
            }
            Ok(())
        }
    }

    #[test]
    fn ssd1306_and_sh1106_i2c_spi_drivers_apply_charge_pump_and_column_offset() {
        let mut sh = Ssd1306I2c::new(
            RecordingI2c {
                packets: Vec::new(),
            },
            OledConfig::sh1106_128x64(),
        );
        sh.init().unwrap();
        sh.flush_page(3, 10, &[0xAA, 0x55]).unwrap();

        let bus = sh.into_inner();
        // Init packet must contain SH1106/CH1116 DC-DC pump command 0xAD, 0x8B
        assert!(bus.packets[0].1.windows(2).any(|w| w == [0xAD, 0x8B]));
        // Address packet for page 3, x0 = 10 + col_offset(2) = 12 (0x0C -> lo=0x0C, hi=0x10)
        assert_eq!(bus.packets[1], (0x3C, vec![0x00, 0xB3, 0x0C, 0x10]));
        assert_eq!(bus.packets[2], (0x3C, vec![0x40, 0xAA, 0x55]));

        // Also test 4-wire SPI SSD1306 variant (`0x8D, 0x14` charge pump, `col_offset = 0`)
        let pstate = SharedPinState::default();
        let mut spi_oled = Ssd1306Spi::without_rst(
            RecordingSpi {
                pin: pstate.clone(),
                cmds: Vec::new(),
                data_bytes: Vec::new(),
            },
            MockDcPin(pstate),
            OledConfig::ssd1306_128x64(),
        );
        spi_oled.init(&mut NoopDelay).unwrap();
        spi_oled.flush_page(1, 5, &[0xF0]).unwrap();
        let (spi_rec, _, _) = spi_oled.into_parts();
        assert!(spi_rec.cmds.windows(2).any(|w| w == [0x8D, 0x14]));
        assert_eq!(&spi_rec.cmds[spi_rec.cmds.len() - 3..], &[0xB1, 0x05, 0x10]);
        assert_eq!(spi_rec.data_bytes, vec![0xF0]);
    }

    struct ToggleInputPin(bool);
    impl PinErr for ToggleInputPin {
        type Error = Infallible;
    }
    impl InputPin for ToggleInputPin {
        fn is_high(&mut self) -> Result<bool, Self::Error> {
            Ok(self.0)
        }
        fn is_low(&mut self) -> Result<bool, Self::Error> {
            Ok(!self.0)
        }
    }

    #[test]
    fn gpio_keypad_emits_rising_edge_events_without_duplicate_holds() {
        let mut kp = GpioKeypad::new_active_low(
            ToggleInputPin(false), // NEXT pressed (active-low = false)
            NoPin,
            ToggleInputPin(false), // CONFIRM pressed simultaneously
        );
        assert_eq!(kp.poll_event().unwrap(), Some(PalEvent::FocusNext));
        assert_eq!(kp.poll_event().unwrap(), Some(PalEvent::Confirm));
        // Still held low on next poll -> no duplicate repeat!
        assert_eq!(kp.poll_event().unwrap(), None);
    }

    struct OpenDrainPin {
        drive_high: bool,
        force_low_on_ack: bool,
        clocks: Rc<RefCell<u32>>,
        is_scl: bool,
    }

    impl PinErr for OpenDrainPin {
        type Error = Infallible;
    }

    impl OutputPin for OpenDrainPin {
        fn set_low(&mut self) -> Result<(), Self::Error> {
            self.drive_high = false;
            Ok(())
        }
        fn set_high(&mut self) -> Result<(), Self::Error> {
            self.drive_high = true;
            if self.is_scl {
                *self.clocks.borrow_mut() += 1;
            }
            Ok(())
        }
    }

    impl InputPin for OpenDrainPin {
        fn is_high(&mut self) -> Result<bool, Self::Error> {
            if !self.is_scl && self.drive_high && self.force_low_on_ack {
                Ok(false) // Slave pulls SDA low (ACK)
            } else {
                Ok(self.drive_high)
            }
        }
        fn is_low(&mut self) -> Result<bool, Self::Error> {
            Ok(!self.is_high()?)
        }
    }

    #[test]
    fn bitbang_i2c_handles_ack_and_nack_correctly() {
        let clocks = Rc::new(RefCell::new(0));
        let scl = OpenDrainPin {
            drive_high: true,
            force_low_on_ack: false,
            clocks: clocks.clone(),
            is_scl: true,
        };
        let sda_ack = OpenDrainPin {
            drive_high: true,
            force_low_on_ack: true,
            clocks: clocks.clone(),
            is_scl: false,
        };
        let mut i2c_ok = BitBangI2c::fast_mode_400khz(scl, sda_ack, NoopDelay);
        assert_eq!(i2c_ok.write(0x3C, &[0x00, 0xAF]), Ok(()));

        // Now test NACK when no slave pulls SDA low
        let clocks2 = Rc::new(RefCell::new(0));
        let scl2 = OpenDrainPin {
            drive_high: true,
            force_low_on_ack: false,
            clocks: clocks2.clone(),
            is_scl: true,
        };
        let sda_nack = OpenDrainPin {
            drive_high: true,
            force_low_on_ack: false,
            clocks: clocks2,
            is_scl: false,
        };
        let mut i2c_nack = BitBangI2c::fast_mode_400khz(scl2, sda_nack, NoopDelay);
        assert_eq!(i2c_nack.write(0x3C, &[]), Err(BitBangI2cError::NackAddress));
    }
}

mod dma {
    use ravomio_ui::{
        Canvas, Color, DamageList, IRect, Rgb565, Theme, render_strips_dma_ping_pong,
    };
    #[test]
    fn st7789_dma_driver_streams_nonblocking_rgb565_bursts() {
        use ravomio_hal::{AsyncSpiDma, NoPin, St7789Config, St7789Dma};

        #[derive(Default)]
        struct MockSpiDma {
            cmds: Vec<Vec<u8>>,
            dma_pixels: usize,
            busy: bool,
            waits: usize,
        }

        impl AsyncSpiDma for MockSpiDma {
            type Error = core::convert::Infallible;
            fn write_blocking(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
                assert!(!self.busy, "command issued before previous DMA finished");
                self.cmds.push(bytes.to_vec());
                Ok(())
            }
            fn start_dma_rgb565_be(&mut self, pixels: &[Rgb565]) -> Result<(), Self::Error> {
                assert!(!self.busy);
                self.busy = true;
                self.dma_pixels += pixels.len();
                Ok(())
            }
            fn wait_dma_idle(&mut self) -> Result<(), Self::Error> {
                self.busy = false;
                self.waits += 1;
                Ok(())
            }
        }

        let mut drv = St7789Dma::new(
            MockSpiDma::default(),
            NoPin,
            NoPin,
            St7789Config::catcat_284x240(),
        );
        let mut dmg = DamageList::<2>::with_bounds(drv.bounds());
        dmg.push(IRect::new(0, 0, 284, 8));
        let mut a = [Rgb565(0x1234); 284 * 4];
        let mut b = [Rgb565(0x5678); 284 * 4];

        let stats =
            render_strips_dma_ping_pong(&dmg, Color::BLACK, &mut a, &mut b, &mut drv, |c| {
                c.fill_rect(IRect::new(0, 0, 284, 8), Theme::DARK.accent)
            })
            .unwrap();

        assert_eq!(stats.frame.flushes, 2);
        assert_eq!(stats.dma_overlapped_strips, 1);
        assert_eq!(drv.bus_mut().dma_pixels, 284 * 8);
        assert!(!drv.bus_mut().busy);
    }
}
