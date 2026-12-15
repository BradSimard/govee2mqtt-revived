use crate::ble::{Base64HexBytes, SegmentRgbLayout, SetSceneCode};
use crate::lan_api::{Client, DiscoOptions};
use crate::service::quirks::{resolve_quirk, LocalSegmentProtocol};
use crate::undoc_api::GoveeUndocumentedApi;
use anyhow::Context;
use clap_num::maybe_hex;
use std::collections::BTreeMap;
use std::net::IpAddr;
use uncased::Uncased;

#[derive(clap::Parser, Debug)]
pub struct LanControlCommand {
    #[arg(long)]
    pub ip: IpAddr,

    #[command(subcommand)]
    cmd: SubCommand,
}

#[derive(clap::Parser, Debug)]
enum SubCommand {
    On,
    Off,
    Brightness {
        percent: u8,
    },
    Temperature {
        kelvin: u32,
    },
    Color {
        color: csscolorparser::Color,
    },
    /// Set RGB color of a single 0-based segment via local ptReal (H6061/H6066/H2800/H706)
    SegmentRgb {
        segment: u32,
        color: csscolorparser::Color,
    },
    /// Set brightness (0..100) of a single 0-based segment via local ptReal (H6061/H6066/H2800/H706)
    SegmentBrightness {
        segment: u32,
        percent: u8,
    },
    /// Send a BLE-encoded govee packet
    /// eg: `0x33 1 0` is power off, `0x33 1 1` is power on.
    /// More usefully: you can send scene or music mode commands
    /// this way.
    Command {
        #[arg(value_parser=maybe_hex::<u8>)]
        data: Vec<u8>,
    },
    Scene {
        /// List available scenes
        #[arg(long)]
        list: bool,

        /// Name of a scene to activate
        #[arg(required_unless_present = "list")]
        scene: Option<String>,
    },
}

impl LanControlCommand {
    pub async fn run(&self, _args: &crate::Args) -> anyhow::Result<()> {
        let (client, _scan) = Client::new(DiscoOptions::default()).await?;

        let device = client.scan_ip(self.ip).await?;

        match &self.cmd {
            SubCommand::On => {
                device.send_turn(true).await?;
            }
            SubCommand::Off => {
                device.send_turn(false).await?;
            }
            SubCommand::Brightness { percent } => {
                device.send_brightness(*percent).await?;
            }
            SubCommand::Temperature { kelvin } => {
                device.send_color_temperature_kelvin(*kelvin).await?;
            }
            SubCommand::Color { color } => {
                let [r, g, b, _a] = color.to_rgba8();
                device
                    .send_color_rgb(crate::lan_api::DeviceColor { r, g, b })
                    .await?;
            }
            SubCommand::SegmentRgb { segment, color } => {
                let [r, g, b, _a] = color.to_rgba8();
                let rgb = crate::lan_api::DeviceColor { r, g, b };
                match resolve_quirk(&device.sku).and_then(|q| q.local_segment_protocol) {
                    Some(LocalSegmentProtocol::GroupMaskPtReal) => {
                        device.send_groups_rgb(&[*segment], rgb).await?;
                    }
                    Some(LocalSegmentProtocol::RgbicPtReal) => {
                        device
                            .send_segment_rgb(SegmentRgbLayout::Rgbic, *segment, rgb)
                            .await?;
                    }
                    Some(LocalSegmentProtocol::HexaPtReal) | None => {
                        device
                            .send_segment_rgb(SegmentRgbLayout::Hexa, *segment, rgb)
                            .await?;
                    }
                }
            }
            SubCommand::SegmentBrightness { segment, percent } => {
                match resolve_quirk(&device.sku).and_then(|q| q.local_segment_protocol) {
                    Some(LocalSegmentProtocol::GroupMaskPtReal) => {
                        device.send_groups_brightness(&[*segment], *percent).await?;
                    }
                    Some(LocalSegmentProtocol::HexaPtReal | LocalSegmentProtocol::RgbicPtReal)
                    | None => {
                        device.send_segment_brightness(*segment, *percent).await?;
                    }
                }
            }
            SubCommand::Scene { list, scene } => {
                let mut scene_code_by_name = BTreeMap::new();
                for category in GoveeUndocumentedApi::get_scenes_for_device(&device.sku).await? {
                    for scene in category.scenes {
                        for effect in scene.light_effects {
                            if effect.scene_code != 0 {
                                scene_code_by_name.insert(
                                    Uncased::new(scene.scene_name),
                                    SetSceneCode::new(
                                        effect.scene_code,
                                        effect.scence_param,
                                        device.sku.clone(),
                                        Some(effect.scene_type),
                                    ),
                                );
                                break;
                            }
                        }
                    }
                }
                if *list {
                    for name in scene_code_by_name.keys() {
                        println!("{name}");
                    }
                } else {
                    let scene =
                        Uncased::new(scene.clone().context("specify a scene name or --list")?);
                    if let Some(code) = scene_code_by_name.get(&scene) {
                        let encoded =
                            Base64HexBytes::encode_for_sku("Generic:Light", code)?.base64();
                        println!("Computed {encoded:?}");
                        device.send_real(encoded).await?;
                    } else {
                        anyhow::bail!("scene {scene} not found");
                    }
                }
            }
            SubCommand::Command { data } => {
                let encoded = Base64HexBytes::with_bytes(data.to_vec()).base64();
                println!("encoded: {encoded:?}");
                device.send_real(encoded).await?;
            }
        }

        Ok(())
    }
}
