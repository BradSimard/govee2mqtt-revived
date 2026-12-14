//! Experimental light entities for the separate lights of some lamps (see
//! `crate::lamp_parts`). They are added disabled.

use crate::ble::Base64HexBytes;
use crate::hass_mqtt::base::{Device, EntityConfig, Origin};
use crate::hass_mqtt::command_routes::{instantiate_route, LAMP_PART_COMMAND_ROUTE};
use crate::hass_mqtt::instance::EntityInstance;
use crate::hass_mqtt::light::LightConfig;
use crate::hass_mqtt::zone_light::ZoneLightCommand;
use crate::lamp_parts::{self, Part, PartCommand, PartState, MAX_KELVIN, MIN_KELVIN};
use crate::service::device::Device as ServiceDevice;
use crate::service::hass::{availability_topic, topic_safe_id, HassClient};
use crate::service::state::StateHandle;
use anyhow::Context;
use async_trait::async_trait;
use mosquitto_rs::router::{Params, Payload, State};
use serde_json::{json, Value};
use std::time::Duration;

/// How long a "switch this part off" waits, so that a "switch the lamp off"
/// sent at the same moment goes first
const PART_OFF_SETTLE: Duration = Duration::from_millis(500);

fn state_topic(device: &ServiceDevice, slug: &str) -> String {
    format!(
        "gv2mqtt/light/{id}/part/{slug}/state",
        id = topic_safe_id(device)
    )
}

#[derive(Clone)]
pub struct LampPartLight {
    light: LightConfig,
    device_id: String,
    part: &'static Part,
    state: StateHandle,
}

impl LampPartLight {
    pub fn for_device(
        device: &ServiceDevice,
        state: &StateHandle,
        part: &'static Part,
    ) -> anyhow::Result<Self> {
        let id = topic_safe_id(device);
        let slug = part.slug;
        let mut color_modes = vec![];
        if part.has_colour() {
            color_modes.push("rgb".to_string());
        }
        if part.has_white() {
            color_modes.push("color_temp".to_string());
        }
        Ok(Self {
            light: LightConfig {
                base: EntityConfig {
                    availability_topic: availability_topic(),
                    name: Some(format!("{} (experimental)", part.name)),
                    device_class: None,
                    origin: Origin::default(),
                    device: Device::for_device(device),
                    unique_id: format!("gv2mqtt-{id}-part-{slug}"),
                    entity_category: None,
                    icon: None,
                },
                schema: "json".to_string(),
                command_topic: instantiate_route(
                    LAMP_PART_COMMAND_ROUTE,
                    &[("id", &id), ("part", slug)],
                )?,
                state_topic: state_topic(device, slug),
                optimistic: false,
                supported_color_modes: color_modes,
                brightness: true,
                brightness_scale: 100,
                icon: None,
                effect: false,
                effect_list: vec![],
                color_temp_kelvin: true,
                min_kelvin: part.has_white().then_some(MIN_KELVIN),
                max_kelvin: part.has_white().then_some(MAX_KELVIN),
                payload_available: "online".to_string(),
                enabled_by_default: Some(false),
            },
            device_id: device.id.to_string(),
            part,
            state: state.clone(),
        })
    }
}

fn state_json(state: &PartState) -> Value {
    if !state.on {
        return json!({"state": "OFF"});
    }
    let mut value = json!({"state": "ON"});
    if let Some(brightness) = state.brightness {
        value["brightness"] = json!(brightness);
    }
    if let Some((r, g, b)) = state.rgb {
        value["color_mode"] = json!("rgb");
        value["color"] = json!({"r": r, "g": g, "b": b});
    } else if let Some(kelvin) = state.kelvin {
        value["color_mode"] = json!("color_temp");
        value["color_temp"] = json!(kelvin);
    }
    value
}

#[async_trait]
impl EntityInstance for LampPartLight {
    async fn publish_config(&self, state: &StateHandle, client: &HassClient) -> anyhow::Result<()> {
        self.light.publish(state, client).await
    }

    #[cfg(test)]
    fn unique_id(&self) -> &str {
        &self.light.base.unique_id
    }

    async fn notify_state(&self, client: &HassClient) -> anyhow::Result<()> {
        let Some(device) = self.state.device_by_id(&self.device_id).await else {
            return Ok(());
        };
        let part_state = if device.device_state().is_some_and(|s| !s.on) {
            PartState::default()
        } else {
            // Nothing is published while the state is unknown
            let Some(part_state) = device.lamp_part_state(self.part.slug) else {
                return Ok(());
            };
            part_state
        };
        client
            .publish_obj(&self.light.state_topic, &state_json(&part_state))
            .await
    }
}

#[derive(serde::Deserialize)]
pub struct IdAndPart {
    id: String,
    part: String,
}

/// Home Assistant is sending a command to one part of a lamp
pub async fn mqtt_lamp_part_command(
    Payload(payload): Payload<String>,
    Params(IdAndPart { id, part }): Params<IdAndPart>,
    State(state): State<StateHandle>,
) -> anyhow::Result<()> {
    let command: ZoneLightCommand = crate::platform_api::from_json(&payload)
        .with_context(|| format!("lamp part command for {id}"))?;
    let on = !command.state.eq_ignore_ascii_case("OFF");
    if !on {
        tokio::time::sleep(PART_OFF_SETTLE).await;
    }

    // Holds the device permit until this function returns
    let coordinator = state.resolve_device_for_control_without_poll(&id).await?;
    // Read again under the permit
    let device = state
        .device_by_id(&coordinator.id)
        .await
        .with_context(|| format!("device '{id}' not found"))?;
    let spec = lamp_parts::part(&device.sku, &part)
        .with_context(|| format!("{device} has no part named {part}"))?;
    let lan_dev = device
        .lan_device
        .clone()
        .with_context(|| format!("{device} is not reachable over LAN"))?;
    let lamp_off = device.device_state().is_some_and(|s| !s.on);

    // Switching off a room or group reaches the lamp and its parts. Acting on
    // the parts would leave them off when the lamp is next switched on.
    if !on && lamp_off {
        log::info!("Ignoring OFF for {device} {part}: the lamp is off");
        return Ok(());
    }
    log::info!("Command for {device} part {part}: {payload}");

    // A part can only light up while the lamp is on
    if on && lamp_off {
        state.device_power_on(&device, true).await?;
        // Some lamps drop what is sent right after they power on
        if let Some(settle) = device
            .resolve_quirk()
            .and_then(|quirk| quirk.power_on_colour_settle)
        {
            tokio::time::sleep(settle).await;
        }
    }

    let plan = lamp_parts::plan(
        &device.sku,
        spec,
        |slug| device.lamp_part_state(slug),
        PartCommand {
            on,
            brightness: command.brightness,
            rgb: command.color.map(|c| (c.r, c.g, c.b)),
            kelvin: command.color_temp,
        },
    );
    let frames: Vec<String> = plan
        .packets
        .into_iter()
        .flat_map(|packet| Base64HexBytes::with_bytes(packet).base64())
        .collect();
    if !frames.is_empty() {
        lan_dev.send_real(frames).await?;
    }

    {
        let mut canonical = state.device_mut(&device.sku, &device.id).await;
        for (slug, part_state) in plan.changes {
            canonical.set_lamp_part_state(slug, part_state);
        }
        if plan.changes_look {
            canonical.set_active_scene(None);
        }
    }
    if let Err(err) = state.notify_of_state_change(&device.id).await {
        log::warn!("Publishing the state of {device} after a part command: {err:#}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn part_lights_start_disabled_and_say_they_are_experimental() {
        let device = ServiceDevice::new("H60B0", "AA:BB:CC:DD:EE:FF:11:22");
        let state: StateHandle = Default::default();
        for part in lamp_parts::parts("H60B0") {
            let light = LampPartLight::for_device(&device, &state, part).unwrap();
            let config = serde_json::to_value(&light.light).unwrap();
            assert_eq!(config["enabled_by_default"], false, "{}", part.slug);
            assert_eq!(
                config["name"],
                format!("{} (experimental)", part.name).as_str()
            );
        }
    }

    #[test]
    fn state_shows_what_was_last_asked() {
        let off = PartState::default();
        assert_eq!(state_json(&off), json!({"state": "OFF"}));
        let on = PartState {
            on: true,
            brightness: Some(40),
            rgb: Some((1, 2, 3)),
            kelvin: None,
        };
        assert_eq!(
            state_json(&on),
            json!({"state": "ON", "brightness": 40, "color_mode": "rgb",
                   "color": {"r": 1, "g": 2, "b": 3}})
        );
    }
}
