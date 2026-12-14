//! The speed of a light effect.
//!
//! Govee's Platform API has no speed setting. The speed is part of the
//! `scenceParam` blob of an effect in Govee's scene library, so changing it
//! means rewriting those bytes and sending the effect again. The library says
//! which fields hold a speed in `speedInfo`.
//!
//! The parsing comes from wez/govee2mqtt#724 by Numline1, extended by
//! kaisengit for colour speeds, the H60B0 and the H6022.
//!
//! The usual layout is:
//! ```text
//! [num_layers]
//! for each layer:
//!   [len]
//!   [applied_area] [select_type] [select_param_1] [select_param_2] [flags]
//!   [num_brightness_blocks]
//!   for each brightness block:
//!     [scope_start, scope_end, order, change_speed, brightest, darkest]
//!   [direction_distribution] [colour_speed] [colour_retention] [num_palette]
//!   num_palette * [r, g, b]
//!   [selected_area_movement: packed, interval, speed]
//!   [overall_movement: packed, interval, speed]
//!   [priority]
//! [zero padding]
//! ```
//! See <https://github.com/AlgoClaw/Govee/blob/main/decoded/v1.2/explanation_v1.2.md>
//!
//! Nothing here may index or slice without a check: the data is Govee's.

use serde_json::Value as JsonValue;

/// The speed which leaves an effect as it is
pub const NORMAL_SPEED: u8 = 50;

/// Govee's speed steps rarely span what the light accepts, so 0% and 100% go
/// past the slowest and fastest step by the width of the steps, and by at
/// least this much
const MIN_EXTENSION: u8 = 64;

/// One byte of an effect that holds a speed, and its values at 0% and 100%
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Field {
    at: usize,
    slowest: u8,
    fastest: u8,
}

/// The speed control of one effect
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneSpeed {
    data: Vec<u8>,
    fields: Vec<Field>,
}

impl SceneSpeed {
    /// `None` if the effect has no speed to set, or is laid out in a way
    /// that is not understood
    pub fn of(scence_param: &str, speed_info: &JsonValue) -> Option<Self> {
        if !speed_info.get("supSpeed")?.as_bool()? {
            return None;
        }
        // The config is JSON that has itself been serialized as a string
        let config: JsonValue = serde_json::from_str(speed_info.get("config")?.as_str()?).ok()?;
        let data = data_encoding::BASE64.decode(scence_param.as_bytes()).ok()?;
        let fields = match config.as_array() {
            Some(pages) => fields_of_pages(&data, pages)?,
            None => fields_of_layer_speeds(&data, config.get("speed")?)?,
        };
        if fields.is_empty() {
            return None;
        }
        Some(Self { data, fields })
    }

    /// The effect, base64 encoded, at `percent` speed. [`NORMAL_SPEED`]
    /// gives back the effect unchanged.
    pub fn at(&self, percent: u8) -> String {
        let percent = percent.min(100);
        let mut data = self.data.clone();
        for field in &self.fields {
            if let Some(byte) = data.get_mut(field.at) {
                *byte = interpolate(field.slowest, *byte, field.fastest, percent);
            }
        }
        data_encoding::BASE64.encode(&data)
    }
}

fn interpolate(slowest: u8, normal: u8, fastest: u8, percent: u8) -> u8 {
    let (from, to, step) = if percent <= NORMAL_SPEED {
        (slowest, normal, percent)
    } else {
        (normal, fastest, percent - NORMAL_SPEED)
    };
    let (from, to, step) = (i32::from(from), i32::from(to), i32::from(step));
    // Rounded to the nearest; the result lies between `from` and `to`
    (from + ((to - from) * step * 2 + 50).div_euclid(100)).clamp(0, 255) as u8
}

fn byte_list(value: Option<&JsonValue>) -> Vec<u8> {
    value
        .and_then(JsonValue::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect()
        })
        .unwrap_or_default()
}

fn number(value: &JsonValue) -> Option<usize> {
    match value {
        JsonValue::Number(n) => usize::try_from(n.as_u64()?).ok(),
        JsonValue::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// The field for the speed steps of the byte at `at`
fn stepped_field(data: &[u8], at: usize, steps: &[u8]) -> Option<Field> {
    let normal = *data.get(at)?;
    let low = steps.iter().copied().fold(normal, u8::min);
    let high = steps.iter().copied().fold(normal, u8::max);
    let extension = (high - low).max(MIN_EXTENSION);
    Some(Field {
        at,
        slowest: low.saturating_sub(extension),
        fastest: high.saturating_add(extension),
    })
}

/// The fields named by a list of pages, one per layer. `None` if a page names
/// something that the effect does not have.
fn fields_of_pages(data: &[u8], pages: &[JsonValue]) -> Option<Vec<Field>> {
    let scene = parse_scene(data)?;
    let mut fields = vec![];
    // Lists with a single entry offer no choice
    let mut has_choice = false;

    for page in pages {
        let index = number(page.get("page")?)?;
        let mut steps_of = |value: Option<&JsonValue>| {
            let steps = byte_list(value);
            has_choice |= steps.len() > 1;
            steps
        };

        let move_in = steps_of(page.get("moveIn"));
        let move_all = steps_of(page.get("moveAll"));
        let colour = steps_of(page.get("color"));
        let mut brightness = vec![];
        for block in page
            .get("bright")
            .and_then(JsonValue::as_array)
            .into_iter()
            .flatten()
        {
            let steps = steps_of(block.get("brightValue"));
            if !steps.is_empty() {
                brightness.push((number(block.get("brightPage")?)?, steps));
            }
        }

        // An H60B0 effect also has records for its ripple light. The library
        // lists ripple speeds for other models too, where they do nothing.
        if let Some(&ripple) = scene.ripples.get(index) {
            for (offset, key) in [
                (RIPPLE_MOVEMENT_SPEED, "shuiBoWenLiudongSpeed"),
                (RIPPLE_COLOUR_SPEED, "shuiBoWenColorSpeed"),
            ] {
                let steps = steps_of(page.get(key));
                if !steps.is_empty() {
                    fields.push(stepped_field(data, ripple + offset, &steps)?);
                }
            }
        }

        if move_in.is_empty() && move_all.is_empty() && colour.is_empty() && brightness.is_empty() {
            continue;
        }
        let layer = scene.layers.get(index)?;
        for (at, steps) in [
            (layer.move_in, &move_in),
            (layer.move_all, &move_all),
            (layer.colour, &colour),
        ] {
            if !steps.is_empty() {
                fields.push(stepped_field(data, at, steps)?);
            }
        }
        for (block, steps) in &brightness {
            fields.push(stepped_field(data, *layer.brightness.get(*block)?, steps)?);
        }
    }

    has_choice.then_some(fields)
}

/// Where the speeds of one layer are
struct Layer {
    colour: usize,
    move_in: usize,
    move_all: usize,
    brightness: Vec<usize>,
}

struct Scene {
    layers: Vec<Layer>,
    /// Where each ripple record starts; only H60B0 effects have them
    ripples: Vec<usize>,
}

/// The layers of `data`, which starts `base` bytes into the effect
fn parse_layers(data: &[u8], base: usize) -> Option<Vec<Layer>> {
    let count = *data.first()?;
    let mut off = 1usize;
    let mut layers = vec![];
    for _ in 0..count {
        let len = usize::from(*data.get(off)?);
        off += 1;
        let body = data.get(off..off + len)?;

        let blocks = usize::from(*body.get(5)?);
        // direction_distribution follows the brightness blocks
        let after_blocks = 6 + 6 * blocks;
        let palette = usize::from(*body.get(after_blocks + 3)?);
        let move_in = after_blocks + 4 + 3 * palette + 2;
        let move_all = move_in + 3;
        // The priority byte must follow
        body.get(move_all + 1)?;

        let start = base + off;
        layers.push(Layer {
            colour: start + after_blocks + 1,
            move_in: start + move_in,
            move_all: start + move_all,
            // change_speed is the fourth byte of a block
            brightness: (0..blocks).map(|i| start + 6 + 6 * i + 3).collect(),
        });
        off += len;
    }
    // Only zero padding may follow
    data.get(off..)?.iter().all(|&b| b == 0).then_some(layers)
}

/// Offsets within a ripple record
const RIPPLE_MOVEMENT_SPEED: usize = 3;
const RIPPLE_COLOUR_SPEED: usize = 6;

/// Besides plain layers, an H16B0 effect has a `0x0a` marker before them, and
/// an H60B0 effect with a second light engine is:
/// ```text
/// [0x51]
/// [len: u16 BE] [0x0a] [layers]
/// [len: u16 BE] [num_ripples]
/// for each ripple record:
///   [len] [effect] [duration: u16] [movement_speed] [movement]
///   [colour_mode] [colour_speed] ...
/// ```
/// See <https://github.com/teh-hippo/ha-govee-led-ble/blob/master/tools/ble/kaitai/speculative/h60b0_scene_body.ksy>
fn parse_scene(data: &[u8]) -> Option<Scene> {
    let [0x51, high, low, 0x0a, ..] = *data else {
        let layers = parse_layers(data, 0).or_else(|| match data.split_first() {
            Some((0x0a, rest)) => parse_layers(rest, 1),
            _ => None,
        })?;
        return Some(Scene {
            layers,
            ripples: vec![],
        });
    };

    let layers_end = 3 + usize::from(u16::from_be_bytes([high, low]));
    let layers = parse_layers(data.get(4..layers_end)?, 4)?;

    let &[high, low] = data.get(layers_end..layers_end + 2)? else {
        return None;
    };
    let start = layers_end + 2;
    let section = data.get(start..start + usize::from(u16::from_be_bytes([high, low])))?;

    let mut off = 1usize;
    let mut ripples = vec![];
    for _ in 0..*section.first()? {
        let len = usize::from(*section.get(off)?);
        off += 1;
        if len <= RIPPLE_COLOUR_SPEED {
            return None;
        }
        section.get(off..off + len)?;
        ripples.push(start + off);
        off += len;
    }

    Some(Scene { layers, ripples })
}

/// Where the speed of each layer of an H6022 effect is:
/// ```text
/// [0x41] [r, g, b] [brightness] [show_type] [num_layers]
/// for each layer:
///   [len: u16 LE]
///   [kind]
///   [len of the colour groups, including their count: u16 LE]
///   [num_groups]
///   for each colour group: [num_pixels] [r, g, b] [num_pixels pixel indexes]
///   [speed]
///   [brightness, action, priority, duration and padding]
/// ```
/// Govee does not document it. kaisengit derived it from the scene library.
fn single_speed_offsets(data: &[u8]) -> Option<Vec<usize>> {
    let [0x41, _, _, _, _, _, count, ..] = *data else {
        return None;
    };
    let u16_at = |at: usize| match data.get(at..at + 2) {
        Some(&[low, high]) => Some(usize::from(u16::from_le_bytes([low, high]))),
        _ => None,
    };

    let mut off = 7usize;
    let mut speeds = vec![];
    for _ in 0..count {
        let start = off + 2;
        let end = start + u16_at(off)?;
        let speed = start + 3 + u16_at(start + 1)?;

        // The colour groups must end where their total length says
        let mut group = start + 4;
        for _ in 0..*data.get(start + 3)? {
            group += 4 + usize::from(*data.get(group)?);
        }
        if group != speed || speed >= end || end > data.len() {
            return None;
        }

        speeds.push(speed);
        off = end;
    }
    (off == data.len()).then_some(speeds)
}

/// The fields of a config such as
/// `{"speeds":[[60,0],[55,2],[75,1]],"range":[2,90]}`, which lists the speed
/// and role of each layer. The roles are not documented; kaisengit inferred
/// them from the library: 1 is the layer that the control sets, 2 keeps its
/// speed relative to that one, and 0 stays as it is.
fn fields_of_layer_speeds(data: &[u8], speed: &JsonValue) -> Option<Vec<Field>> {
    let &[min, max] = byte_list(speed.get("range")).as_slice() else {
        return None;
    };
    if min >= max {
        return None;
    }
    let roles = speed
        .get("speeds")?
        .as_array()?
        .iter()
        .map(|entry| entry.get(1)?.as_u64().filter(|role| *role <= 2))
        .collect::<Option<Vec<u64>>>()?;

    let offsets = single_speed_offsets(data)?;
    if offsets.len() != roles.len() {
        return None;
    }
    let layers = || offsets.iter().copied().zip(roles.iter().copied());
    let primary = u32::from(*data.get(layers().find(|(_, role)| *role == 1)?.0)?);

    let mut fields = vec![];
    for (at, role) in layers() {
        let normal = *data.get(at)?;
        let (slowest, fastest) = match role {
            1 => (min, max),
            2 if primary > 0 && normal > 0 => {
                let scaled = |to: u8| {
                    ((u32::from(normal) * u32::from(to) + primary / 2) / primary).clamp(1, 100)
                        as u8
                };
                (scaled(min), scaled(max))
            }
            _ => continue,
        };
        fields.push(Field {
            at,
            slowest: slowest.min(normal),
            fastest: fastest.max(normal),
        });
    }
    Some(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// River (H61F2): three layers, the speed is the first movement of the
    /// first layer
    const RIVER_PARAM: &str = "AyMAAAABAAGbmwKAFBQDgBQEIf53Vf6mPP72Mv+5FADyAACAACAAAgEBAAEyAADJFKoAgBQD/3xL/0FO/+kyEwD0AACAACMAAAABAAExEQCAFBQDgBQEG0L/KJT/PP72Mv+5EAD5AACAAA==";

    /// Firefly (H6022): three layers with one speed each
    const FIREFLY_PARAM: &str = "QQBbJDIAAxgAAwoAAQXj5RYOF05VdTxQAAAC//8AAAAAFwADCQABBL/SAA4iYWg3MgcAAf//AAAAABYAAwgAAQP/0gAfSV9LWgQAAf//AAAAAA==";

    /// Fire (H16B0): six layers behind a 0x0a marker
    const H16B0_FIRE_PARAM: &str = "CgYmIgAAAgIB5pUAABQUAPQUA/8qAP8AAP88ABcA9xMA+QAAAwABAv8gMgAAAQIB5pUAABQUAgAUAf8WABcA+QMA+QAAAwABAv8pAAAAAgACrzEDzBQU2VkDzBQUA/QUAv8AAP8tAAAAgAAAgAAAAwABAv8gJgAAAQIB5pUAgBQUAgAUAf83ABcA9wMA9wAAAwABAv8mNgAAAgIB5lUAgBQUAPQUA/8qAP8AAP8xABUA9xEA+QAAAwABAv8mAAIIBAIB5lUAABQUAPQUA/8qAP8AAP8xABUA9xMA+QAAAwABAv8=";

    /// Dusk (H60B0): one layer and one ripple record
    const DUSK_PARAM: &str =
        "UQAlCgEiAAAAAQAB/3sDlxQUAJoUAgAA/0wR/gAAgAAAgAAAAgAB/wASARABAAErWAErAAEC////AP//";

    fn decode(param: &str) -> Vec<u8> {
        data_encoding::BASE64.decode(param.as_bytes()).unwrap()
    }

    fn info(config: &str) -> JsonValue {
        json!({ "supSpeed": true, "speedIndex": 0, "config": config })
    }

    /// `(offset, before, after)` of each byte that differs
    fn changes(param: &str, patched: &str) -> Vec<(usize, u8, u8)> {
        let (before, after) = (decode(param), decode(patched));
        assert_eq!(before.len(), after.len());
        before
            .iter()
            .zip(&after)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, (a, b))| (i, *a, *b))
            .collect()
    }

    fn river() -> JsonValue {
        info(r#"[{"page":0,"defaultIndex":2,"moveIn":[242,249,252]}]"#)
    }

    /// The effect stores the first step, while the library names the third as
    /// the default: normal speed is what the effect stores
    #[test]
    fn normal_speed_leaves_the_effect_as_it_is() {
        let speed = SceneSpeed::of(RIVER_PARAM, &river()).unwrap();
        assert_eq!(speed.at(NORMAL_SPEED), RIVER_PARAM);
        assert_eq!(changes(RIVER_PARAM, &speed.at(0)), vec![(32, 242, 178)]);
        assert_eq!(changes(RIVER_PARAM, &speed.at(100)), vec![(32, 242, 255)]);
        assert_eq!(speed.at(200), speed.at(100));
    }

    #[test]
    fn speed_only_rises_with_the_percentage() {
        let speed = SceneSpeed::of(RIVER_PARAM, &river()).unwrap();
        let mut last = 0;
        for percent in 0..=100 {
            let value = decode(&speed.at(percent))[32];
            assert!(value >= last, "{percent}% went backwards");
            last = value;
        }
    }

    #[test]
    fn layers_behind_a_marker() {
        let speed = SceneSpeed::of(
            H16B0_FIRE_PARAM,
            &info(r#"[{"page":0,"moveIn":[237,244,247,252],"moveAll":[239,247,249,255]}]"#),
        )
        .unwrap();
        let changed = changes(H16B0_FIRE_PARAM, &speed.at(0));
        let values: Vec<(u8, u8)> = changed.iter().map(|(_, a, b)| (*a, *b)).collect();
        assert_eq!(values, vec![(247, 173), (249, 175)]);
    }

    #[test]
    fn both_light_engines_of_an_h60b0() {
        let speed = SceneSpeed::of(
            DUSK_PARAM,
            &info(
                r#"[{"page":0,"bright":[{"brightPage":"0","brightValue":[128,151,173]}],"color":[128,154,180],"shuiBoWenColorSpeed":[28,43,66],"shuiBoWenLiudongSpeed":[30,43,67]}]"#,
            ),
        )
        .unwrap();
        assert_eq!(speed.at(NORMAL_SPEED), DUSK_PARAM);
        let changed: Vec<usize> = changes(DUSK_PARAM, &speed.at(100))
            .into_iter()
            .map(|(at, _, _)| at)
            .collect();
        assert_eq!(changed, vec![15, 19, 47, 50]);
    }

    #[test]
    fn ripple_speeds_need_a_ripple_light() {
        let config = info(r#"[{"page":0,"shuiBoWenLiudongSpeed":[30,43,67]}]"#);
        assert!(SceneSpeed::of(DUSK_PARAM, &config).is_some());
        assert_eq!(SceneSpeed::of(RIVER_PARAM, &config), None);
    }

    #[test]
    fn one_speed_per_layer() {
        let speed = SceneSpeed::of(
            FIREFLY_PARAM,
            &info(r#"{"speed":{"speeds":[[60,0],[55,2],[75,1]],"range":[2,90]},"speedType":2}"#),
        )
        .unwrap();
        let speeds = |percent| {
            let data = decode(&speed.at(percent));
            [data[22], data[47], data[71]]
        };
        // Fixed, relative and set by the control, in that order
        assert_eq!(speeds(NORMAL_SPEED), [60, 55, 75]);
        assert_eq!(speeds(0), [60, 1, 2]);
        assert_eq!(speeds(75), [60, 61, 83]);
        assert_eq!(speeds(100), [60, 66, 90]);
    }

    #[test]
    fn no_control_without_a_choice() {
        for config in ["[]", r#"[{"page":0}]"#, r#"[{"page":0,"moveIn":[242]}]"#] {
            assert_eq!(SceneSpeed::of(RIVER_PARAM, &info(config)), None, "{config}");
        }
        assert_eq!(
            SceneSpeed::of(RIVER_PARAM, &json!({"supSpeed": false, "config": ""})),
            None
        );
        assert_eq!(SceneSpeed::of(RIVER_PARAM, &JsonValue::Null), None);
    }

    #[test]
    fn data_that_does_not_fit_is_refused_not_guessed() {
        let config = river();
        assert_eq!(SceneSpeed::of("not base64", &config), None);

        let mut padded = decode(RIVER_PARAM);
        padded.push(1);
        let padded = data_encoding::BASE64.encode(&padded);
        assert_eq!(SceneSpeed::of(&padded, &config), None);

        // A layer or brightness block that is not there
        for config in [
            r#"[{"page":99,"moveIn":[1,2]}]"#,
            r#"[{"page":0,"bright":[{"brightPage":"9","brightValue":[1,2]}]}]"#,
        ] {
            assert_eq!(SceneSpeed::of(RIVER_PARAM, &info(config)), None, "{config}");
        }

        // Every truncation of every kind of effect must be handled
        let layer_speeds = info(r#"{"speed":{"speeds":[[60,1]],"range":[2,90]}}"#);
        for param in [RIVER_PARAM, H16B0_FIRE_PARAM, DUSK_PARAM, FIREFLY_PARAM] {
            let data = decode(param);
            for len in 0..data.len() {
                let cut = data_encoding::BASE64.encode(&data[..len]);
                SceneSpeed::of(&cut, &config);
                SceneSpeed::of(&cut, &layer_speeds);
            }
        }
    }
}
