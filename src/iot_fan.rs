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
//!   `3a 05 01 <speed> 00 01 6e 03 84 01` as `multiSync`. Its six bytes after
//!   the speed match the status report's. What they mean is unknown, so a
//!   command copies the last reported ones.

use crate::ble::Base64HexBytes;

/// The mode in which the fan runs at a set speed.
pub const SPEED_MODE: u8 = 1;

/// The bytes after the speed, as the H7105 reported them. Used until the fan
/// has reported its own.
pub const DEFAULT_SPEED_TAIL: [u8; 6] = [0x00, 0x01, 0x6e, 0x03, 0x84, 0x01];

const STATUS: u8 = 0xaa;
const COMMAND: u8 = 0x3a;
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
            [STATUS, 0x05, 0x00, mode, rest @ ..] if rest.iter().all(|&b| b == 0) => {
                Some(Self::Mode(*mode))
            }
            [prefix @ (STATUS | COMMAND), 0x05, 0x01, speed, t0, t1, t2, t3, t4, t5, rest @ ..]
                if rest.iter().all(|&b| b == 0) && (1..=max_speed).contains(speed) =>
            {
                Some(Self::Speed {
                    speed: *speed,
                    tail: [*t0, *t1, *t2, *t3, *t4, *t5],
                    commanded: *prefix == COMMAND,
                })
            }
            _ => None,
        }
    }
}

/// What the fan last reported about its mode and speed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IotFanState {
    pub mode: Option<u8>,
    pub speed: Option<u8>,
    pub speed_tail: Option<[u8; 6]>,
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
        }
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

    #[test]
    fn rejects_other_frames() {
        let too_fast = "aa 05 01 0d 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 4a";
        let bad_checksum = "aa 05 01 06 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 42";
        // The other modes' settings in the same report
        let mode_3 = "aa 05 03 0c 00 01 6e 03 84 01 00 00 00 00 00 00 00 00 00 49";
        let other = "aa 1b 01 01 64 00 00 00 00 00 00 00 00 00 00 00 00 00 00 d5";
        for hex in [too_fast, bad_checksum, mode_3, other] {
            assert_eq!(IotFanFrame::parse(&bytes(hex), 12), None, "{hex}");
        }
        assert_eq!(IotFanFrame::parse(&[0xaa, 0x05, 0x00, 0x01], 12), None);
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
