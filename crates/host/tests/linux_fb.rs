//! Linux framebuffer and evdev tests.
#![cfg(target_os = "linux")]

use ravomio_ui::{Canvas, Color, DamageList, IRect, PalEvent, Rgb565, render_strips};

#[test]
fn evdev_mapper_translates_touch_and_keys() {
    use ravomio_host::linux_fb::{EvdevMapper, RawInputEvent};
    let mut mapper = EvdevMapper::new();
    assert_eq!(
        mapper.map_event(RawInputEvent {
            event_type: EvdevMapper::EV_ABS,
            code: EvdevMapper::ABS_X,
            value: 120,
        }),
        None
    );
    assert_eq!(
        mapper.map_event(RawInputEvent {
            event_type: EvdevMapper::EV_ABS,
            code: EvdevMapper::ABS_Y,
            value: 45,
        }),
        None
    );
    assert_eq!(
        mapper.map_event(RawInputEvent {
            event_type: EvdevMapper::EV_SYN,
            code: 0,
            value: 0,
        }),
        Some(PalEvent::PointerMove { x: 120, y: 45 })
    );
    assert_eq!(
        mapper.map_event(RawInputEvent {
            event_type: EvdevMapper::EV_KEY,
            code: EvdevMapper::BTN_TOUCH,
            value: 1,
        }),
        Some(PalEvent::PointerDown { x: 120, y: 45 })
    );
    assert_eq!(
        mapper.map_event(RawInputEvent {
            event_type: EvdevMapper::EV_KEY,
            code: EvdevMapper::KEY_DOWN,
            value: 1,
        }),
        Some(PalEvent::FocusNext)
    );
}

#[test]
fn linux_fb_sink_writes_exact_dirty_bytes_and_decodes_evdev() {
    use ravomio_host::linux_fb::{FbInfo, LinuxFbSink, RawInputEvent};
    use std::fs;

    let path = std::env::temp_dir().join("ravomio_ui_test_fb0.bin");
    // 16x8 RGB565 framebuffer = 256 bytes
    fs::write(&path, vec![0u8; 16 * 8 * 2]).unwrap();

    let info = FbInfo {
        width: 16,
        height: 8,
        bits_per_pixel: 16,
        stride_bytes: 32,
    };
    let mut sink = LinuxFbSink::open_with_info(&path, info).unwrap();
    let mut strip = [Rgb565::BLACK; 64];
    let mut dmg = DamageList::<4>::with_bounds(info.bounds());
    let dirty = IRect::new(2, 1, 4, 2);
    dmg.push(dirty);

    let stats = render_strips(&dmg, Color::BLACK, &mut strip, &mut sink, |c| {
        c.fill_rect(dirty, Color::WHITE);
    })
    .unwrap();
    assert_eq!(stats.bytes, 16); // 4 * 2 * 2 B

    let raw = fs::read(&path).unwrap();
    let _ = fs::remove_file(&path);

    for y in 0..8usize {
        for x in 0..16usize {
            let off = y * 32 + x * 2;
            let px = u16::from_le_bytes([raw[off], raw[off + 1]]);
            let expected = if dirty.contains(x as i32, y as i32) {
                Rgb565::WHITE.0
            } else {
                0
            };
            assert_eq!(px, expected, "fb0 pixel mismatch at ({x}, {y})");
        }
    }

    // Verify 64-bit Linux input_event decoding (EV_KEY=1, KEY_ENTER=28, value=1)
    let mut ev64 = [0u8; 24];
    ev64[16..18].copy_from_slice(&1u16.to_le_bytes());
    ev64[18..20].copy_from_slice(&28u16.to_le_bytes());
    ev64[20..24].copy_from_slice(&1i32.to_le_bytes());
    assert_eq!(
        RawInputEvent::from_le_bytes(&ev64),
        Some(RawInputEvent {
            event_type: 1,
            code: 28,
            value: 1,
        })
    );
}
