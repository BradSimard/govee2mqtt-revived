# Frequently Asked Questions

## Where is the "Govee to MQTT" device?

When Govee2MQTT starts, it creates a special device called **"Govee to MQTT"**
in Home Assistant (under the MQTT integration in Settings → Devices & Services).
This is the bridge itself — not one of your Govee devices. It contains:

- A **"Purge Caches"** button — forces Govee2MQTT to re-fetch device data from Govee's servers. Use this after adding new Tap-to-Run shortcuts or if devices seem stale. It keeps your Govee account sign-in, so it does not ask for a new two-step verification code.
- A **"Version"** sensor — shows which version of Govee2MQTT is running.
- **Tap-to-Run** scenes — if you've set up shortcuts in the Govee Home app, they appear here as Scene entities.

## What is MQTT?

MQTT is a messaging protocol — think of it as a shared mailbox that
Govee2MQTT and Home Assistant both use to communicate. You need an MQTT
"broker" (server) running for this to work. The easiest option is the
[Mosquitto app](https://www.home-assistant.io/integrations/mqtt/) for
Home Assistant.

## Why can't I turn off a Segment?

Govee's API only supports setting brightness and color for segments — not
power state. However, Home Assistant assumes every light entity has a power
toggle, so one appears in the UI even though it has no effect.

This is a Home Assistant limitation and cannot be removed from the light
entity UI.

## Why is my control over a Segment limited?

Govee2MQTT passes your control requests directly to the Govee device.
What happens after that depends on the device's firmware. Some devices are
more flexible than others — for example, some cannot set segment brightness
to 0, while others tie segment brightness to the main light's brightness.

Govee2MQTT has no way to override this device-specific behavior.

## How do I enable Video Effects for a Light?

Govee's API does not expose video effects directly. To make them available
in Home Assistant:

1. Open the **Govee Home** app and create a **Tap-to-Run** shortcut or a
   saved **Snapshot** that activates the desired video effect.
2. In Home Assistant, go to the **"Govee to MQTT"** device in the MQTT
   integration and click **"Purge Caches"**.

After purging:
* **Tap-to-Run** shortcuts appear as Scene entities in Home Assistant.
* **Snapshots** appear in the Effects list on the device itself.

## My devices appear greyed out / unavailable in Home Assistant

If this happens after Home Assistant restarts, and restarting the add-on clears
it, the bridge is probably not hearing Home Assistant come back. In the MQTT
integration's options, the birth message topic should be `homeassistant/status`
(or your discovery prefix followed by `/status`), with the payload `online`.
`hass/status` is also accepted, from the fourth pre-release.
When the bridge hears it, the add-on log says
`Home Assistant status changed: online`.

If that line never appears and you run your own MQTT broker with access rules,
check that the bridge's broker user may **read** `homeassistant/status` (or your
discovery prefix followed by `/status`). Write access to `homeassistant/#` is
not enough, and a broker such as Mosquitto drops the subscription without an
error ([wez#572](https://github.com/wez/govee2mqtt/issues/572)).

Otherwise this usually means Home Assistant had trouble registering the device entity
via MQTT. To troubleshoot:

1. Check the **Home Assistant logs** for entries mentioning `gv2mqtt` or
   `mqtt` — these often explain the root cause.
2. Try deleting the affected device(s) from the MQTT integration, then
   clicking **"Purge Caches"** on the "Govee to MQTT" device.

If the issue persists, please [file an issue](https://github.com/fleshinachair/govee2mqtt-revived/issues)
with the relevant log entries.

<img src="https://github.com/wez/govee2mqtt/assets/117777/565d8580-f068-4ec3-8c16-11d2808688bf" width="50%">

## Is my device supported?

See [Supported Devices](SKUS.md) for the full list.

## Can you add support for device HXXXX?

Govee2MQTT supports any device that Govee exposes through its APIs — there
is very little device-specific code in the bridge itself. If your device has
Wi-Fi and a Govee API, it should work automatically.

If it doesn't, [file an issue](https://github.com/fleshinachair/govee2mqtt-revived/issues) with
your device SKU and we can investigate whether a quirks entry is needed.
See [Supported Devices](SKUS.md) for more details.

## Can I control the separate lights of my lamp? (experimental)

For three models only, on the LAN API:

| Model | Parts |
|---|---|
| H60B0 | Ripple Light, Side Light, Lower Light |
| H16B0 | Bar, Upper Ring, Lower Ring |
| H7025 | Bulb 1 to Bulb 15 |

Each is a light called "... (experimental)", which starts **disabled**: enable
it on the device's page in Home Assistant. Nothing is sent to your lamp unless
you use one.

* The lamp does not report its parts, so what is shown is what was last asked
  for. A change made to the whole lamp, or in the Govee app, is not reflected.
* An H7025 bulb has no off switch: "off" dims it to 1%, and it stays dim until
  you switch that bulb on again.
* The H60B0 does not light all three of its lights at once. Switching on the
  Lower Light as the third switches the Ripple Light off, and switching on
  either of the others switches the Lower Light off. Setting a white for the
  whole lamp lights the Lower Light alone.
* On the H16B0, the top section of the Bar takes the colour of the Upper Ring
  while the lamp's own Gradient setting is on, so the Bar covers its whole
  length only with Gradient off. The Govee app does the same. The **Gradient
  Toggle** switch of the lamp sets it; the lamp does not report the setting
  over the LAN, so the switch shows as unknown until you use it.

The packets were worked out by kaisengit on their own lamps. Other models are
not offered, as a wrong packet can leave a lamp dark; if you have one and would
test it, open an issue.

## How do I change the speed of an effect?

Lights have an **Effect Speed** control, from 0% to 100%. 50% is the effect as
Govee made it.

* Pick an effect first. The control shows as unknown when the light is off, is
  showing a colour, or is playing an effect that has no speed. Many effects
  have none, and music modes do not.
* Changing the speed starts the effect again.
* Picking an effect puts the speed back to 50%.
* 0% and 100% go further than the Govee app does.

The control needs the LAN API, or else an AWS IoT connection (a Govee account
login). Govee's official API cannot set a speed, so the bridge sends the effect
itself. A light has no control if none of its effects has a speed.

## How do the Scene Next / Previous buttons work?

This fork adds **"Scene Next"** and **"Scene Previous"** buttons to
compatible light devices in Home Assistant. These are currently shown for
lights that support **RGB** or **color temperature** control. They let you cycle through all
available scenes for a device without opening the Govee app or picking
from a long list.

A **"Scene Info"** sensor reports the currently active scene. Its state is the
scene name (`None` when no scene is active); its attributes include `category`,
`index`/`total`, and `next_scene`/`prev_scene`, plus render-ready extras for
dashboards: `has_active_scene`, `thumbnail`, `hint`, and `is_on`.

The bridge tracks the scene it last applied: it keeps that scene through the
scene's own color animation and clears it when the light is turned off or set to
a solid color/temperature.

A scene picked in the Govee app shows up too, for a light that reports its scene
to Govee's cloud. This needs the Govee account login (`GOVEE_EMAIL` and
`GOVEE_PASSWORD`), and the app must have reached the light through the cloud:
with the phone's Bluetooth on, the app talks to a nearby light directly and
nothing is reported. A scene started through Govee's cloud API by something
other than the bridge, such as a voice assistant or another integration, is not
named either. It has been confirmed on the H2800 only. On a light that
does not report its scene, or reports it differently, a scene set from the app
stays unknown until the light is next changed through the bridge.

These buttons are not in the original `wez/govee2mqtt`; see the
[release notes](../RELEASE_NOTES.md).

## The device MAC addresses in the logs don't match my network MACs

Govee device IDs are **not** network MAC addresses. They are internal
identifiers that may include parts of the BLE MAC but are longer than a
standard MAC address. This is expected behavior.

## "This device should be available via the LAN API, but didn't respond to probing yet"

See [LAN API Troubleshooting](LAN.md) for common causes and solutions.

## "devices not belong you" error in logs

This error comes from Govee's Platform API when it encounters BLE-only
devices with no Wi-Fi support. Please [file an issue](https://github.com/fleshinachair/govee2mqtt-revived/issues)
with your device SKU so we can add it to the quirks database.

## Why are there so many updates?

On purpose. This fork exists to get fixes to people quickly, so each fix is
released as soon as it is ready and tested, not held back for a larger release.

You do not have to keep up:

* **Home Assistant add-on:** an update is installed only when you press Update
  on the add-on's page, unless you have switched on that page's automatic
  update. Leave it off if you would rather not be offered each build.
* **Container:** use a fixed image tag, such as `standalone-2026.12.17.1327`,
  instead of `latest`, and change it when it suits you.
* [What changed](../RELEASE_NOTES.md) lists everything in between, newest
  first, so you can see what you skipped.
