//! The night light of a fan that only IoT describes (`iot_fan_speeds`), as a
//! Home Assistant light with brightness. Its frames are in
//! [`crate::iot_fan`].

use crate::hass_mqtt::base::{Device, EntityConfig, Origin};
use crate::hass_mqtt::command_routes::{instantiate_route, FAN_NIGHT_LIGHT_COMMAND_ROUTE};
use crate::hass_mqtt::instance::EntityInstance;
use crate::hass_mqtt::light::LightConfig;
use crate::iot_fan::{IotFanState, DEFAULT_NIGHT_LIGHT_BRIGHTNESS};
use crate::service::device::Device as ServiceDevice;
use crate::service::hass::{availability_topic, topic_safe_id, HassClient, IdParameter};
use crate::service::state::StateHandle;
use anyhow::{bail, Context};
use async_trait::async_trait;
use mosquitto_rs::router::{Params, Payload, State};
use serde_json::{json, Value};

/// The JSON payload Home Assistant sends to the night light.
#[derive(serde::Deserialize, Debug)]
pub struct NightLightCommand {
    pub state: String,
    pub brightness: Option<u8>,
}

/// What to send for a command: on or off, and the brightness. Turning it on
/// or off keeps the brightness the fan reported.
pub fn plan_night_light(
    command: &NightLightCommand,
    fan: &IotFanState,
) -> anyhow::Result<(bool, u8)> {
    let current = fan
        .night_light_brightness
        .filter(|b| *b > 0)
        .unwrap_or(DEFAULT_NIGHT_LIGHT_BRIGHTNESS);
    match command.state.as_str() {
        "OFF" => Ok((false, current)),
        "ON" => Ok((
            true,
            command
                .brightness
                .map(|b| b.clamp(1, 100))
                .unwrap_or(current),
        )),
        other => bail!("unsupported night light state {other:?}"),
    }
}

/// `None` until the fan has reported its night light
pub fn night_light_state_json(fan: &IotFanState) -> Option<Value> {
    let on = fan.night_light?;
    if !on {
        return Some(json!({"state": "OFF"}));
    }
    let mut value = json!({"state": "ON", "color_mode": "brightness"});
    if let Some(brightness) = fan.night_light_brightness {
        value["brightness"] = json!(brightness);
    }
    Some(value)
}

fn state_topic(device: &ServiceDevice) -> String {
    format!(
        "gv2mqtt/light/{id}/night-light/state",
        id = topic_safe_id(device)
    )
}

#[derive(Clone)]
pub struct FanNightLight {
    light: LightConfig,
    device_id: String,
    state: StateHandle,
}

impl FanNightLight {
    pub fn for_device(device: &ServiceDevice, state: &StateHandle) -> anyhow::Result<Self> {
        let id = topic_safe_id(device);
        Ok(Self {
            light: LightConfig {
                base: EntityConfig {
                    availability_topic: availability_topic(),
                    // As for the night light of an appliance the Platform
                    // API describes
                    name: Some("Night Light".to_string()),
                    device_class: None,
                    origin: Origin::default(),
                    device: Device::for_device(device),
                    unique_id: format!("gv2mqtt-{id}-night-light"),
                    entity_category: None,
                    icon: None,
                },
                schema: "json".to_string(),
                command_topic: instantiate_route(FAN_NIGHT_LIGHT_COMMAND_ROUTE, &[("id", &id)])?,
                state_topic: state_topic(device),
                optimistic: false,
                supported_color_modes: vec!["brightness".to_string()],
                brightness: true,
                brightness_scale: 100,
                icon: Some("mdi:lightbulb-night".to_string()),
                effect: false,
                effect_list: vec![],
                color_temp_kelvin: false,
                min_kelvin: None,
                max_kelvin: None,
                payload_available: "online".to_string(),
                enabled_by_default: None,
            },
            device_id: device.id.to_string(),
            state: state.clone(),
        })
    }
}

#[async_trait]
impl EntityInstance for FanNightLight {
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
        // Nothing is published while the state is unknown
        let Some(value) = night_light_state_json(&device.iot_fan) else {
            return Ok(());
        };
        client.publish_obj(&self.light.state_topic, &value).await
    }
}

/// Home Assistant is sending a command to the night light
pub async fn mqtt_fan_night_light_command(
    Payload(payload): Payload<String>,
    Params(IdParameter { id }): Params<IdParameter>,
    State(state): State<StateHandle>,
) -> anyhow::Result<()> {
    let device = state.resolve_device_for_control(&id).await?;
    if !device.is_iot_only_fan() {
        bail!("{device} has no IoT night light");
    }
    let command: NightLightCommand = crate::platform_api::from_json(&payload)
        .with_context(|| format!("night light command for {device}"))?;
    log::info!("Night light command for {device}: {payload}");
    let (on, brightness) = plan_night_light(&command, &device.iot_fan)?;
    state.iot_fan_set_night_light(&device, on, brightness).await
}

#[cfg(test)]
mod test {
    use super::*;

    fn command(state: &str, brightness: Option<u8>) -> NightLightCommand {
        NightLightCommand {
            state: state.to_string(),
            brightness,
        }
    }

    fn fan(on: Option<bool>, brightness: Option<u8>) -> IotFanState {
        IotFanState {
            night_light: on,
            night_light_brightness: brightness,
            ..Default::default()
        }
    }

    #[test]
    fn plans_commands() {
        let dim = fan(Some(true), Some(1));
        assert_eq!(
            plan_night_light(&command("ON", Some(50)), &dim).unwrap(),
            (true, 50)
        );
        // On or off alone keeps the reported brightness
        assert_eq!(
            plan_night_light(&command("ON", None), &dim).unwrap(),
            (true, 1)
        );
        assert_eq!(
            plan_night_light(&command("OFF", None), &dim).unwrap(),
            (false, 1)
        );
        // Out of range from Home Assistant
        assert_eq!(
            plan_night_light(&command("ON", Some(0)), &dim).unwrap(),
            (true, 1)
        );
        assert_eq!(
            plan_night_light(&command("ON", Some(255)), &dim).unwrap(),
            (true, 100)
        );
        // Not reported yet
        assert_eq!(
            plan_night_light(&command("ON", None), &fan(None, None)).unwrap(),
            (true, DEFAULT_NIGHT_LIGHT_BRIGHTNESS)
        );
        assert!(plan_night_light(&command("TOGGLE", None), &dim).is_err());
    }

    #[test]
    fn reports_state() {
        assert_eq!(night_light_state_json(&fan(None, None)), None);
        assert_eq!(
            night_light_state_json(&fan(Some(false), Some(100))),
            Some(json!({"state": "OFF"}))
        );
        assert_eq!(
            night_light_state_json(&fan(Some(true), Some(1))),
            Some(json!({"state": "ON", "color_mode": "brightness", "brightness": 1}))
        );
    }

    #[test]
    fn config() {
        let device = ServiceDevice::new("H7105", "AA:BB:CC:DD:EE:FF:11:22");
        let light =
            FanNightLight::for_device(&device, &crate::service::state::StateHandle::default())
                .unwrap();
        let json = serde_json::to_value(&light.light).unwrap();
        assert_eq!(
            json["command_topic"],
            "gv2mqtt/light/AABBCCDDEEFF1122/night-light/command"
        );
        assert_eq!(
            json["state_topic"],
            "gv2mqtt/light/AABBCCDDEEFF1122/night-light/state"
        );
        assert_eq!(json["supported_color_modes"], json!(["brightness"]));
        assert_eq!(json["brightness_scale"], 100);
        assert_eq!(json["name"], "Night Light");
    }
}
