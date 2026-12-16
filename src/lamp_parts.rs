//! Experimental control of the separate lights of some lamps, over LAN.
//!
//! The documented LAN API only controls a lamp as a whole, but it carries the
//! packets that the Govee app sends over Bluetooth. Which of those a model
//! accepts was found by kaisengit by trying them on their own H16B0, H60B0
//! and H7025; see
//! <https://github.com/kaisengit/govee2mqtt/blob/custom/docs/PROBING.md>.
//! Add a model only once someone with that lamp has seen its packets work: a
//! wrong one can leave a lamp dark.
//!
//! The lamp reports none of this back, so what is shown is what was last
//! asked for.

use crate::segment_frames;

/// The white range that the parts which take a colour temperature accept;
/// outside it an H60B0 part goes dark
pub const MIN_KELVIN: u32 = 2700;
pub const MAX_KELVIN: u32 = 6500;

/// A part of a segmented lamp has no off switch of its own; this is as dark
/// as it gets
const DIMMEST: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// One of the H60B0's light sources, addressed with `33 05 2c`
    Source {
        source: u8,
        mask: Option<u16>,
        white_only: bool,
    },
    /// Some of the lamp's segments, addressed with `33 05 15`
    Segments { mask: u32, has_white: bool },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Part {
    /// Part of the topics and the unique id: never change one
    pub slug: &'static str,
    pub name: &'static str,
    pub control: Control,
    /// The number `33 30` switches it by
    pub power: Option<u8>,
    /// The part that the lamp switches off when this one is switched on while
    /// all the others are on
    pub displaces: Option<&'static str>,
    /// The lamp switches this part along with this one, so it has to be put
    /// back
    pub restores: Option<&'static str>,
}

const fn source(source: u8, mask: Option<u16>, white_only: bool) -> Control {
    Control::Source {
        source,
        mask,
        white_only,
    }
}

/// Never lit all at once: switching on the third switches one of the other two
/// off, and never the side light
const H60B0: &[Part] = &[
    Part {
        slug: "ripple",
        name: "Ripple Light",
        control: source(1, None, false),
        power: Some(1),
        displaces: Some("lower"),
        restores: None,
    },
    Part {
        slug: "side",
        name: "Side Light",
        control: source(2, Some(0x00ff), false),
        power: Some(2),
        displaces: Some("lower"),
        restores: None,
    },
    Part {
        slug: "lower",
        name: "Lower Light",
        control: source(3, None, true),
        power: Some(3),
        displaces: Some("ripple"),
        restores: None,
    },
];

const fn segments(mask: u32, has_white: bool) -> Control {
    Control::Segments { mask, has_white }
}

/// A bar of 8 segments and rings of 4 and 5. `33 30 01` switches both rings.
const H16B0: &[Part] = &[
    Part {
        slug: "bar",
        name: "Bar",
        control: segments(0x0000ff, true),
        power: Some(0),
        displaces: None,
        restores: None,
    },
    Part {
        slug: "upper",
        name: "Upper Ring",
        control: segments(0x000f00, true),
        power: Some(1),
        displaces: None,
        restores: Some("lower"),
    },
    Part {
        slug: "lower",
        name: "Lower Ring",
        control: segments(0x01f000, true),
        power: Some(2),
        displaces: None,
        restores: None,
    },
];

const fn bulb(number: u32, slug: &'static str, name: &'static str) -> Part {
    Part {
        slug,
        name,
        control: segments(1 << (number - 1), false),
        power: None,
        displaces: None,
        restores: None,
    }
}

const H7025: &[Part] = &[
    bulb(1, "bulb1", "Bulb 1"),
    bulb(2, "bulb2", "Bulb 2"),
    bulb(3, "bulb3", "Bulb 3"),
    bulb(4, "bulb4", "Bulb 4"),
    bulb(5, "bulb5", "Bulb 5"),
    bulb(6, "bulb6", "Bulb 6"),
    bulb(7, "bulb7", "Bulb 7"),
    bulb(8, "bulb8", "Bulb 8"),
    bulb(9, "bulb9", "Bulb 9"),
    bulb(10, "bulb10", "Bulb 10"),
    bulb(11, "bulb11", "Bulb 11"),
    bulb(12, "bulb12", "Bulb 12"),
    bulb(13, "bulb13", "Bulb 13"),
    bulb(14, "bulb14", "Bulb 14"),
    bulb(15, "bulb15", "Bulb 15"),
];

/// The separate lights of a model, empty when none are known
pub fn parts(sku: &str) -> &'static [Part] {
    match sku {
        "H60B0" => H60B0,
        "H16B0" => H16B0,
        "H7025" => H7025,
        _ => &[],
    }
}

/// Whether the lamp has the app's "Gradient" setting as a switch of its own
/// (`33 a3 <on>`). On the H16B0 it decides how the parts meet: while it is on,
/// the topmost section of the bar shows the colour of the upper ring, so the
/// Bar only covers the whole bar while it is off. The Govee app behaves the
/// same. The lamp does not report the setting over LAN.
pub fn has_gradient_switch(sku: &str) -> bool {
    sku == "H16B0"
}

pub fn part(sku: &str, slug: &str) -> Option<&'static Part> {
    parts(sku).iter().find(|part| part.slug == slug)
}

/// The lamps take multiples of 100 K within their range
fn kelvin_step(kelvin: u32) -> u32 {
    (kelvin.clamp(MIN_KELVIN, MAX_KELVIN) + 50) / 100 * 100
}

impl Part {
    pub fn has_colour(&self) -> bool {
        !matches!(
            self.control,
            Control::Source {
                white_only: true,
                ..
            }
        )
    }

    pub fn has_white(&self) -> bool {
        !matches!(
            self.control,
            Control::Segments {
                has_white: false,
                ..
            }
        )
    }

    fn power_packet(&self, on: bool) -> Option<Vec<u8>> {
        self.power.map(|part| vec![0x33, 0x30, part, u8::from(on)])
    }

    fn source_packet(source: u8, operation: u8, value: &[u8], mask: Option<u16>) -> Vec<u8> {
        let mut packet = vec![0x33, 0x05, 0x2c, source, operation];
        packet.extend_from_slice(value);
        if let Some(mask) = mask {
            packet.extend_from_slice(&mask.to_le_bytes());
        }
        packet
    }

    fn brightness_packet(&self, percent: u8) -> Vec<u8> {
        let percent = percent.min(100);
        match self.control {
            Control::Source { source, mask, .. } => {
                Self::source_packet(source, 2, &[percent], mask)
            }
            Control::Segments { mask, .. } => segment_frames::brightness_frame(mask, percent),
        }
    }

    fn colour_packet(&self, (r, g, b): (u8, u8, u8)) -> Option<Vec<u8>> {
        if !self.has_colour() {
            return None;
        }
        Some(match self.control {
            // The trailing zeros are the colour temperature, which would
            // take precedence over the colour
            Control::Source { source, mask, .. } => {
                Self::source_packet(source, 1, &[r, g, b, 0, 0], mask)
            }
            Control::Segments { mask, .. } => segment_frames::colour_frame(mask, [r, g, b]),
        })
    }

    fn white_packet(&self, kelvin: u32) -> Option<Vec<u8>> {
        if !self.has_white() {
            return None;
        }
        let kelvin = kelvin_step(kelvin);
        let [high, low] = (kelvin as u16).to_be_bytes();
        Some(match self.control {
            Control::Source {
                source,
                mask,
                white_only,
            } => {
                if white_only {
                    Self::source_packet(source, 1, &[high, low], mask)
                } else {
                    Self::source_packet(source, 1, &[0xff, 0xff, 0xff, high, low], mask)
                }
            }
            Control::Segments { mask, .. } => {
                let white_point = segment_frames::govee_white(kelvin)?;
                segment_frames::white_frame(mask, kelvin as u16, [0xff; 3], white_point)
            }
        })
    }
}

/// What was last asked of a part
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PartState {
    pub on: bool,
    pub brightness: Option<u8>,
    pub rgb: Option<(u8, u8, u8)>,
    pub kelvin: Option<u32>,
}

/// What Home Assistant asks of a part
#[derive(Debug, Clone, Copy, Default)]
pub struct PartCommand {
    pub on: bool,
    pub brightness: Option<u8>,
    pub rgb: Option<(u8, u8, u8)>,
    pub kelvin: Option<u32>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct PartPlan {
    pub packets: Vec<Vec<u8>>,
    pub changes: Vec<(&'static str, PartState)>,
    /// A colour, white or brightness is sent, which ends an effect
    pub changes_look: bool,
}

/// The packets for a command, and what the parts are believed to be after it.
/// `known` gives what was last asked of a part, if anything was.
pub fn plan(
    sku: &str,
    part: &'static Part,
    known: impl Fn(&str) -> Option<PartState>,
    command: PartCommand,
) -> PartPlan {
    let previous = known(part.slug);
    let mut state = previous.unwrap_or_default();
    state.on = command.on;
    let mut plan = PartPlan::default();

    let switch = |packets: &mut Vec<Vec<u8>>| {
        let Some(packet) = part.power_packet(command.on) else {
            return;
        };
        packets.push(packet);
        // A part that we know nothing of is on, as that is how the lamp
        // starts out
        if let Some(other) = part.restores.and_then(|slug| self::part(sku, slug)) {
            let other_on = known(other.slug).is_none_or(|state| state.on);
            if other_on != command.on {
                packets.extend(other.power_packet(other_on));
            }
        }
    };

    if !command.on {
        if part.power.is_some() {
            switch(&mut plan.packets);
        } else {
            plan.packets.push(part.brightness_packet(DIMMEST));
        }
        plan.changes.push((part.slug, state));
        return plan;
    }

    let was_on = previous.map(|state| state.on);
    // Switching a part that takes another one along makes that one flash, so
    // don't when there is no need
    if part.restores.is_none() || was_on != Some(true) {
        switch(&mut plan.packets);
    }

    if let Some(rgb) = command.rgb {
        if let Some(packet) = part.colour_packet(rgb) {
            plan.packets.push(packet);
            state.rgb = Some(rgb);
            state.kelvin = None;
            plan.changes_look = true;
        }
    } else if let Some(kelvin) = command.kelvin {
        if let Some(packet) = part.white_packet(kelvin) {
            plan.packets.push(packet);
            state.kelvin = Some(kelvin_step(kelvin));
            state.rgb = None;
            plan.changes_look = true;
        }
    }

    // Without an off switch, "off" left the part dimmed: undo that
    let undim = part.power.is_none() && was_on != Some(true);
    let brightness = command
        .brightness
        .map(|percent| percent.clamp(DIMMEST, 100))
        .or_else(|| undim.then(|| state.brightness.unwrap_or(100)));
    if let Some(percent) = brightness {
        plan.packets.push(part.brightness_packet(percent));
        state.brightness = Some(percent);
        plan.changes_look = true;
    }

    plan.changes.push((part.slug, state));
    if let Some(displaced) = part.displaces.and_then(|slug| self::part(sku, slug)) {
        let others_on = parts(sku)
            .iter()
            .filter(|other| other.slug != part.slug)
            .all(|other| known(other.slug).is_some_and(|state| state.on));
        if let Some(mut other) = known(displaced.slug).filter(|_| others_on) {
            other.on = false;
            plan.changes.push((displaced.slug, other));
        }
    }
    plan
}

/// What the parts are after a white is sent to the whole lamp. An H60B0 then
/// shows its lower light alone, as kaisengit saw on their lamp (revived#44).
/// Other models are not known to change, so give no changes.
pub fn after_whole_lamp_white(
    sku: &str,
    kelvin: u32,
    known: impl Fn(&str) -> Option<PartState>,
) -> Vec<(&'static str, PartState)> {
    if sku != "H60B0" {
        return vec![];
    }
    parts(sku)
        .iter()
        .map(|part| {
            let mut state = known(part.slug).unwrap_or_default();
            if part.slug == "lower" {
                state.on = true;
                state.kelvin = Some(kelvin_step(kelvin));
                state.rgb = None;
            } else {
                state.on = false;
            }
            (part.slug, state)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(packets: &[Vec<u8>]) -> Vec<String> {
        packets
            .iter()
            .map(|packet| packet.iter().map(|b| format!("{b:02x}")).collect())
            .collect()
    }

    fn on() -> PartCommand {
        PartCommand {
            on: true,
            ..Default::default()
        }
    }

    const COLOUR: Option<(u8, u8, u8)> = Some((1, 2, 3));

    fn send(sku: &str, slug: &str, command: PartCommand) -> Vec<String> {
        hex(&plan(sku, part(sku, slug).unwrap(), |_| None, command).packets)
    }

    /// The packets that kaisengit's H60B0 reacted to
    #[test]
    fn h60b0_packets() {
        let colour = PartCommand {
            rgb: COLOUR,
            ..on()
        };
        assert_eq!(
            send("H60B0", "ripple", colour),
            ["33300101", "33052c01010102030000"]
        );
        assert_eq!(
            send("H60B0", "side", colour),
            ["33300201", "33052c02010102030000ff00"]
        );
        // The lower light is white only
        assert_eq!(send("H60B0", "lower", colour), ["33300301"]);

        let dim = PartCommand {
            brightness: Some(40),
            ..on()
        };
        assert_eq!(send("H60B0", "side", dim)[1], "33052c020228ff00");

        let white = |kelvin| PartCommand {
            kelvin: Some(kelvin),
            ..on()
        };
        assert_eq!(send("H60B0", "lower", white(4040))[1], "33052c03010fa0");
        assert_eq!(send("H60B0", "lower", white(9000))[1], "33052c03011964");
        assert_eq!(
            send("H60B0", "ripple", white(4000))[1],
            "33052c0101ffffff0fa0"
        );
        assert_eq!(
            send("H60B0", "side", white(2000))[1],
            "33052c0201ffffff0a8cff00"
        );
    }

    /// The packets that kaisengit's H16B0 and H7025 reacted to
    #[test]
    fn segment_packets() {
        let white = PartCommand {
            kelvin: Some(2710),
            ..on()
        };
        assert_eq!(
            send("H16B0", "lower", white),
            ["33300201", "33051501ffffff0a8cffae5400f001"]
        );
        assert_eq!(
            send(
                "H16B0",
                "bar",
                PartCommand {
                    rgb: COLOUR,
                    ..on()
                }
            ),
            ["33300001", "330515010102030000000000ff0000"]
        );
        // No off switch: dimmed, then undimmed
        assert_eq!(
            send("H7025", "bulb14", PartCommand::default()),
            ["3305150201002000"]
        );
        assert_eq!(send("H7025", "bulb14", on()), ["3305150264002000"]);
        // No white on the H7025
        assert_eq!(send("H7025", "bulb1", white), ["3305150264010000"]);
    }

    /// The exact `33 05 15` packets of every segment part of every model
    #[test]
    fn segment_part_packets_are_pinned() {
        // (sku, slug, little-endian mask)
        let mut table: Vec<(&str, String, [u8; 3])> = vec![
            ("H16B0", "bar".into(), [0xff, 0x00, 0x00]),
            ("H16B0", "upper".into(), [0x00, 0x0f, 0x00]),
            ("H16B0", "lower".into(), [0x00, 0xf0, 0x01]),
        ];
        for n in 1u32..=15 {
            let [m0, m1, m2, _] = (1u32 << (n - 1)).to_le_bytes();
            table.push(("H7025", format!("bulb{n}"), [m0, m1, m2]));
        }
        for (sku, slug, [m0, m1, m2]) in table {
            let part = part(sku, &slug).unwrap();
            assert_eq!(
                part.brightness_packet(55),
                vec![0x33, 0x05, 0x15, 0x02, 55, m0, m1, m2],
                "{sku} {slug}"
            );
            assert_eq!(
                part.brightness_packet(200),
                vec![0x33, 0x05, 0x15, 0x02, 100, m0, m1, m2],
                "{sku} {slug}"
            );
            assert_eq!(
                part.colour_packet((1, 2, 3)),
                Some(vec![
                    0x33, 0x05, 0x15, 0x01, 1, 2, 3, 0, 0, 0, 0, 0, m0, m1, m2
                ]),
                "{sku} {slug}"
            );
            if sku == "H7025" {
                assert_eq!(part.white_packet(4000), None, "{sku} {slug}");
                continue;
            }
            for (kelvin, high, low, g, b) in [
                (2700, 0x0a, 0x8c, 0xae, 0x54),
                (4000, 0x0f, 0xa0, 0xd5, 0xa1),
                (6300, 0x18, 0x9c, 0xf7, 0xf7),
                (6500, 0x19, 0x64, 0xf9, 0xfb),
            ] {
                assert_eq!(
                    part.white_packet(kelvin),
                    Some(vec![
                        0x33, 0x05, 0x15, 0x01, 0xff, 0xff, 0xff, high, low, 0xff, g, b, m0, m1, m2
                    ]),
                    "{sku} {slug} {kelvin}"
                );
            }
        }
    }

    /// Switching the upper ring switches the lower one too
    #[test]
    fn a_part_taken_along_is_put_back() {
        let upper = part("H16B0", "upper").unwrap();
        let off = plan("H16B0", upper, |_| None, PartCommand::default());
        assert_eq!(hex(&off.packets), ["33300100", "33300201"]);

        // Already on: no switching, so nothing flashes
        let already_on = |_: &str| {
            Some(PartState {
                on: true,
                ..Default::default()
            })
        };
        assert!(plan("H16B0", upper, already_on, on()).packets.is_empty());
    }

    #[test]
    fn a_white_for_the_whole_h60b0_leaves_only_the_lower_light() {
        let ripple = PartState {
            on: true,
            brightness: Some(30),
            rgb: Some((1, 2, 3)),
            kelvin: None,
        };
        let known = |slug: &str| (slug == "ripple").then_some(ripple);
        let changes = after_whole_lamp_white("H60B0", 4040, known);
        let state = |slug: &str| changes.iter().find(|(s, _)| *s == slug).map(|(_, s)| *s);

        let lower = state("lower").unwrap();
        assert!(lower.on);
        assert_eq!((lower.kelvin, lower.rgb), (Some(4000), None));
        // The others go off, and keep what they showed
        assert_eq!(state("side").map(|s| s.on), Some(false));
        assert_eq!(
            state("ripple"),
            Some(PartState {
                on: false,
                ..ripple
            })
        );
        assert_eq!(changes.len(), 3);

        for sku in ["H16B0", "H7025", "H6062"] {
            assert!(
                after_whole_lamp_white(sku, 4000, |_| None).is_empty(),
                "{sku}"
            );
        }
    }

    /// The H60B0's lights that are believed to be on after switching the given
    /// ones on, one at a time, starting from all off
    fn lit_after(order: &[&str]) -> Vec<&'static str> {
        let mut states: std::collections::HashMap<&str, PartState> = parts("H60B0")
            .iter()
            .map(|part| (part.slug, PartState::default()))
            .collect();
        for slug in order {
            let spec = part("H60B0", slug).unwrap();
            let changes = plan("H60B0", spec, |s| states.get(s).copied(), on()).changes;
            states.extend(changes);
        }
        parts("H60B0")
            .iter()
            .map(|part| part.slug)
            .filter(|slug| states.get(slug).is_some_and(|state| state.on))
            .collect()
    }

    /// All six orders, as kaisengit saw them on their lamp (revived#44)
    #[test]
    fn a_third_h60b0_light_switches_another_off() {
        for (order, lit) in [
            (["ripple", "side", "lower"], ["side", "lower"]),
            (["ripple", "lower", "side"], ["ripple", "side"]),
            (["side", "ripple", "lower"], ["side", "lower"]),
            (["side", "lower", "ripple"], ["ripple", "side"]),
            (["lower", "ripple", "side"], ["ripple", "side"]),
            (["lower", "side", "ripple"], ["ripple", "side"]),
        ] {
            assert_eq!(lit_after(&order), lit, "{order:?}");
        }
    }

    #[test]
    fn two_h60b0_lights_stay_on_together() {
        assert_eq!(lit_after(&["lower", "ripple"]), ["ripple", "lower"]);
        assert_eq!(lit_after(&["ripple", "lower"]), ["ripple", "lower"]);
        assert_eq!(lit_after(&["side", "lower"]), ["side", "lower"]);
        assert_eq!(lit_after(&["side", "ripple"]), ["ripple", "side"]);
    }

    /// After a restart nothing is known, so nothing is claimed to be off
    #[test]
    fn an_unknown_part_is_not_switched_off() {
        let ripple = part("H60B0", "ripple").unwrap();
        let changed = plan("H60B0", ripple, |_| None, on()).changes;
        let slugs: Vec<&str> = changed.iter().map(|(slug, _)| *slug).collect();
        assert_eq!(slugs, ["ripple"]);
    }

    #[test]
    fn a_part_keeps_its_brightness_across_off_and_on() {
        let bulb = part("H7025", "bulb1").unwrap();
        let off = |_: &str| {
            Some(PartState {
                on: false,
                brightness: Some(30),
                ..Default::default()
            })
        };
        let plan = plan("H7025", bulb, off, on());
        assert_eq!(hex(&plan.packets), ["330515021e010000"]);
    }

    #[test]
    fn only_tried_models_and_distinct_slugs() {
        assert!(parts("H6062").is_empty());
        for (sku, count) in [("H60B0", 3), ("H16B0", 3), ("H7025", 15)] {
            let slugs: std::collections::HashSet<_> = parts(sku).iter().map(|p| p.slug).collect();
            assert_eq!((parts(sku).len(), slugs.len()), (count, count), "{sku}");
        }
        assert_eq!(kelvin_step(MIN_KELVIN - 500), MIN_KELVIN);
        assert_eq!(
            segment_frames::GOVEE_WHITES.len() as u32,
            (MAX_KELVIN - MIN_KELVIN) / 100 + 1
        );
    }
}
