//! AWS IoT frames of fans that Govee's Platform API does not describe.
//!
//! Such a fan has no `workMode` metadata to build controls from, so its frames
//! are decoded here instead. Quirks name the models (`with_iot_fan_speeds`).
//!
//! Captured from an H7105 tower fan (firmware 1.00.29), upstream
//! wez/govee2mqtt#237 and wez/govee2mqtt#620:
//!
//! * Its status report carries `aa 05 00 <mode>`, the current mode, and
//!   `aa 05 01 <speed> 00 01 6e 03 84 01`, the speed of mode 1. Mode 1 is the
//!   plain speed mode. Speeds run from 1 to 12. Power is the report's `onOff`.
//! * Setting the speed in the Govee app makes the fan push
//!   `3a 05 01 <speed> 00 01 6e 03 84 01` as `multiSync`. A command copies the
//!   six bytes after the speed from what the fan last reported.
//! * Oscillation is `aa 1d <on> 01 6e 03 84 01`, in the status report and
//!   pushed as `multiSync` when it is switched in the Govee app. Those six
//!   bytes, the "oscillation block", also end each mode's settings in
//!   `aa 05`: every capture so far had them equal. So switching oscillation
//!   also updates the bytes the speed command copies, or the next speed
//!   command could switch it back. The bytes after `<on>` are unknown and
//!   copied. The command is an analogy, as for the night light:
//!   `3a 1d <on> 01 6e 03 84 01`.
//! * Its night light is `aa 1b 01 <on> <brightness>`, the brightness in
//!   percent (1 and 100 seen),
//!   in the status report and pushed as `multiSync` when it is switched in
//!   the Govee app. That push is the new status, not the app's command, so
//!   the command is not captured. `3a 1b 01 <on> <brightness>`, an analogy
//!   with the speed command, did nothing on an H7105: it neither switched
//!   the light nor changed its brightness. The command is now `33 1b 01 <on>
//!   <brightness>`, following the H7160 humidifier, whose night light
//!   reports as `aa 1b` and is set with `33 1b` (see [`crate::ble`]). `33` is
//!   the prefix Govee uses for most settings.

use crate::ble::Base64HexBytes;

/// The mode in which the fan runs at a set speed.
pub const SPEED_MODE: u8 = 1;

/// The oscillation block, as the H7105 reported it with oscillation off. Used
/// until the fan has reported its own.
pub const DEFAULT_SPEED_TAIL: [u8; 6] = [0x00, 0x01, 0x6e, 0x03, 0x84, 0x01];

/// The night light brightness the H7105 reported. Used until the fan has
/// reported its own.
pub const DEFAULT_NIGHT_LIGHT_BRIGHTNESS: u8 = 0x64;

const STATUS: u8 = 0xaa;
const COMMAND: u8 = 0x3a;
/// The prefix of the night light command
const SET: u8 = 0x33;
const FRAME_LEN: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IotFanFrame {
    /// `aa 05 00 <mode>`: the mode the fan is in.
    Mode(u8),
    /// `aa 05 01 <speed> ...` from a status report, or the `3a 05 01` command
    /// the fan was given. A command also puts the fan in [`SPEED_MODE`].
    Speed {
        speed: u8,
        tail: [u8; 6],
        commanded: bool,
    },
    /// `aa 1b 01 <on> <brightness>`, or the `33 1b 01` command.
    NightLight { on: bool, brightness: u8 },
    /// `aa 1d <oscillation block>`, or the `3a 1d` command. The block's first
    /// byte is 1 when it oscillates.
    Oscillation { block: [u8; 6] },
}

impl IotFanFrame {
    /// Read one frame. `None` for anything else, including a frame whose
    /// checksum is wrong or whose speed is outside `1..=max_speed`.
    pub fn parse(data: &[u8], max_speed: u8) -> Option<Self> {
        let frame: &[u8; FRAME_LEN] = data.try_into().ok()?;
        let (body, checksum) = frame.split_at(FRAME_LEN - 1);
        if body.iter().fold(0u8, |acc, b| acc ^ b) != checksum[0] {
            return None;
        }
        match body {
            [STATUS, 0x05, 0x00, mode, rest @ ..] if all_zero(rest) => Some(Self::Mode(*mode)),
            [prefix @ (STATUS | COMMAND), 0x05, 0x01, speed, t0, t1, t2, t3, t4, t5, rest @ ..]
                if all_zero(rest) && (1..=max_speed).contains(speed) =>
            {
                Some(Self::Speed {
                    speed: *speed,
                    tail: [*t0, *t1, *t2, *t3, *t4, *t5],
                    commanded: *prefix == COMMAND,
                })
            }
            [STATUS | SET, 0x1b, 0x01, on @ (0 | 1), brightness, rest @ ..] if all_zero(rest) => {
                Some(Self::NightLight {
                    on: *on == 1,
                    brightness: *brightness,
                })
            }
            [STATUS | COMMAND, 0x1d, on @ (0 | 1), b1, b2, b3, b4, b5, rest @ ..]
                if all_zero(rest) =>
            {
                Some(Self::Oscillation {
                    block: [*on, *b1, *b2, *b3, *b4, *b5],
                })
            }
            _ => None,
        }
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == 0)
}

/// What the fan last reported about its mode, speed and night light.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IotFanState {
    pub mode: Option<u8>,
    pub speed: Option<u8>,
    pub speed_tail: Option<[u8; 6]>,
    pub night_light: Option<bool>,
    pub night_light_brightness: Option<u8>,
    pub oscillation: Option<[u8; 6]>,
}

impl IotFanState {
    pub fn apply(&mut self, frame: IotFanFrame) {
        match frame {
            IotFanFrame::Mode(mode) => self.mode = Some(mode),
            IotFanFrame::Speed {
                speed,
                tail,
                commanded,
            } => {
                self.speed = Some(speed);
                self.speed_tail = Some(tail);
                if commanded {
                    self.mode = Some(SPEED_MODE);
                }
            }
            IotFanFrame::NightLight { on, brightness } => {
                self.night_light = Some(on);
                self.night_light_brightness = Some(brightness);
            }
            IotFanFrame::Oscillation { block } => {
                self.oscillation = Some(block);
                // The speed settings carry the same block (see the module
                // documentation), and the fan does not report them again
                self.speed_tail = Some(block);
            }
        }
    }

    /// Whether the fan oscillates, once it has said
    pub fn oscillating(&self) -> Option<bool> {
        self.oscillation.map(|block| block[0] == 1)
    }

    /// The speed the fan runs at, when it is in the speed mode. In its other
    /// modes it varies the speed by itself.
    pub fn current_speed(&self) -> Option<u8> {
        if self.mode == Some(SPEED_MODE) {
            self.speed
        } else {
            None
        }
    }
}

/// The frame that sets the speed, which also puts the fan in the speed mode.
pub fn set_speed_command(speed: u8, tail: [u8; 6]) -> Base64HexBytes {
    let mut bytes = vec![COMMAND, 0x05, 0x01, speed];
    bytes.extend_from_slice(&tail);
    Base64HexBytes::with_bytes(bytes)
}

/// The frame that switches oscillation, keeping the rest of the block.
pub fn set_oscillation_command(on: bool, block: [u8; 6]) -> Base64HexBytes {
    let mut bytes = vec![COMMAND, 0x1d, u8::from(on)];
    bytes.extend_from_slice(&block[1..]);
    Base64HexBytes::with_bytes(bytes)
}

/// The frame that sets the night light: on or off, and its brightness in
/// percent.
pub fn set_night_light_command(on: bool, brightness: u8) -> Base64HexBytes {
    Base64HexBytes::with_bytes(vec![SET, 0x1b, 0x01, u8::from(on), brightness])
}

#[cfg(test)]
mod test {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        hex.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    const MODE_1: &str = "aa 05 00 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 ae";
    const SPEED_6: &str = "aa 05 01 06 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 41";
    const SET_7: &str = "3a 05 01 07 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 d0";
    const SET_1: &str = "3a 05 01 01 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 d6";
    const SET_12: &str = "3a 05 01 0c 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 db";
    const LIGHT_ON: &str = "aa 1b 01 01 64 00 00 00 00 00 00 00 00 00 00 00 00 00 00 d5";
    const LIGHT_OFF: &str = "aa 1b 01 00 64 00 00 00 00 00 00 00 00 00 00 00 00 00 00 d4";
    const SWING_ON: &str = "aa 1d 01 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 00 00 5f";
    const SWING_OFF: &str = "aa 1d 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 00 00 5e";
    const LIGHT_1_PERCENT: &str = "aa 1b 01 01 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 b0";

    #[test]
    fn reads_the_captured_status_frames() {
        assert_eq!(
            IotFanFrame::parse(&bytes(MODE_1), 12),
            Some(IotFanFrame::Mode(1))
        );
        assert_eq!(
            IotFanFrame::parse(&bytes(SPEED_6), 12),
            Some(IotFanFrame::Speed {
                speed: 6,
                tail: DEFAULT_SPEED_TAIL,
                commanded: false
            })
        );
        assert_eq!(
            IotFanFrame::parse(&bytes(LIGHT_ON), 12),
            Some(IotFanFrame::NightLight {
                on: true,
                brightness: 0x64
            })
        );
        assert_eq!(
            IotFanFrame::parse(&bytes(LIGHT_1_PERCENT), 12),
            Some(IotFanFrame::NightLight {
                on: true,
                brightness: 1
            })
        );
        assert_eq!(
            IotFanFrame::parse(&bytes(LIGHT_OFF), 12),
            Some(IotFanFrame::NightLight {
                on: false,
                brightness: 0x64
            })
        );
    }

    #[test]
    fn reads_the_captured_app_commands() {
        for (hex, speed) in [(SET_7, 7), (SET_1, 1), (SET_12, 12)] {
            assert_eq!(
                IotFanFrame::parse(&bytes(hex), 12),
                Some(IotFanFrame::Speed {
                    speed,
                    tail: DEFAULT_SPEED_TAIL,
                    commanded: true
                }),
                "{hex}"
            );
        }
    }

    /// The command the bridge sends must be byte-for-byte what the Govee app
    /// sent, checksum included.
    #[test]
    fn builds_the_command_the_app_sends() {
        for (hex, speed) in [(SET_7, 7), (SET_1, 1), (SET_12, 12)] {
            assert_eq!(
                set_speed_command(speed, DEFAULT_SPEED_TAIL).as_bytes(),
                bytes(hex).as_slice(),
                "{hex}"
            );
        }
    }

    /// Not captured from the app: the status frame with the `33` prefix
    #[test]
    fn builds_the_night_light_command() {
        assert_eq!(
            set_night_light_command(true, 0x64).as_bytes(),
            bytes("33 1b 01 01 64 00 00 00 00 00 00 00 00 00 00 00 00 00 00 4c").as_slice()
        );
        assert_eq!(
            set_night_light_command(false, 0x64).as_bytes(),
            bytes("33 1b 01 00 64 00 00 00 00 00 00 00 00 00 00 00 00 00 00 4d").as_slice()
        );
    }

    /// The bridge shows the command's effect before the fan reports it, so
    /// the frame it sends must read back as the same night light
    #[test]
    fn reads_back_the_night_light_command() {
        for on in [true, false] {
            assert_eq!(
                IotFanFrame::parse(set_night_light_command(on, 40).as_bytes(), 12),
                Some(IotFanFrame::NightLight { on, brightness: 40 })
            );
        }
        // The old guess is not taken as a night light change
        let old = "3a 1b 01 00 64 00 00 00 00 00 00 00 00 00 00 00 00 00 00 44";
        assert_eq!(IotFanFrame::parse(&bytes(old), 12), None);
    }

    #[test]
    fn rejects_other_frames() {
        let too_fast = "aa 05 01 0d 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 4a";
        let bad_checksum = "aa 05 01 06 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 42";
        // The other modes' settings in the same report
        let mode_3 = "aa 05 03 0c 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 49";
        // The other `aa 1b` frame in the same report
        let light_other = "aa 1b 05 13 00 04 00 00 00 00 00 00 00 00 00 00 00 00 00 a3";
        for hex in [too_fast, bad_checksum, mode_3, light_other] {
            assert_eq!(IotFanFrame::parse(&bytes(hex), 12), None, "{hex}");
        }
        assert_eq!(IotFanFrame::parse(&[0xaa, 0x05, 0x00, 0x01], 12), None);
    }

    #[test]
    fn reads_oscillation() {
        let mut on_block = DEFAULT_SPEED_TAIL;
        on_block[0] = 1;
        assert_eq!(
            IotFanFrame::parse(&bytes(SWING_ON), 12),
            Some(IotFanFrame::Oscillation { block: on_block })
        );
        assert_eq!(
            IotFanFrame::parse(&bytes(SWING_OFF), 12),
            Some(IotFanFrame::Oscillation {
                block: DEFAULT_SPEED_TAIL
            })
        );
    }

    /// Not captured from the app: the status frame with the command prefix
    #[test]
    fn builds_the_oscillation_command() {
        assert_eq!(
            set_oscillation_command(true, DEFAULT_SPEED_TAIL).as_bytes(),
            bytes("3a 1d 01 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 00 00 cf").as_slice()
        );
        assert_eq!(
            set_oscillation_command(false, DEFAULT_SPEED_TAIL).as_bytes(),
            bytes("3a 1d 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 00 00 ce").as_slice()
        );
    }

    /// Switching oscillation in the app is pushed as `aa 1d` alone. A speed
    /// command after it must carry the new block, not the stale one.
    #[test]
    fn oscillation_updates_what_the_speed_command_copies() {
        let mut state = IotFanState::default();
        state.apply(IotFanFrame::parse(&bytes(SPEED_6), 12).unwrap());
        state.apply(IotFanFrame::parse(&bytes(SWING_OFF), 12).unwrap());
        assert_eq!(state.oscillating(), Some(false));

        state.apply(IotFanFrame::parse(&bytes(SWING_ON), 12).unwrap());
        assert_eq!(state.oscillating(), Some(true));
        let tail = state.speed_tail.unwrap();
        assert_eq!(
            set_speed_command(7, tail).as_bytes(),
            bytes("3a 05 01 07 01 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 d1").as_slice()
        );
    }

    #[test]
    fn speed_counts_only_in_the_speed_mode() {
        let mut state = IotFanState::default();
        state.apply(IotFanFrame::Mode(3));
        state.apply(IotFanFrame::parse(&bytes(SPEED_6), 12).unwrap());
        assert_eq!(state.current_speed(), None);

        // The app's speed command switches the fan to the speed mode
        state.apply(IotFanFrame::parse(&bytes(SET_7), 12).unwrap());
        assert_eq!(state.mode, Some(SPEED_MODE));
        assert_eq!(state.current_speed(), Some(7));
    }
}
