# DualSense audio and haptics

[Nightjar docs](index.md) › [Controllers](index.md#controllers) · [Controls](controls.md#dualsense-and-usb) · [Settings](settings.md)

Nightjar implements the DualSense waveform extension that [Vibepollo](https://github.com/Nonary/Vibepollo) and Rubylight hosts send. A USB-connected DualSense or DualSense Edge can receive the game's distinct left/right actuator samples alongside input, adaptive triggers and lights. On hosts that support it (Rubylight), controller speaker, headset and microphone audio are carried too. Vibepollo releases that send the controller speaker carry [that sound](#hosts-that-send-nonarys-speaker-format), without the headset's stream sound and the microphone. Older releases and Vibepollo's waveform-only extension do not provide these additional audio paths.

## Which settings do I need?

Ordinary vibration needs none, as long as **Settings → Controller → Vibration** isn't **Off**. **Off** also stops the DualSense haptics described here. **Controller test** on the same page shows whether your controller vibrates. The settings below are for games with their own DualSense haptics, and for games that send no vibration at all.

### Games with their own DualSense haptics

| Controller | Android | Windows, Linux and macOS |
| --- | --- | --- |
| DualSense or DualSense Edge, by USB | **USB DualSense driver** and **USB DualSense audio and haptics** | **USB DualSense audio and haptics** |
| DualSense or DualSense Edge, by Bluetooth | **Waveform-to-rumble fallback**, felt as ordinary vibration | **USB DualSense audio and haptics** |
| Razer Kishi Ultra, in HID mode | **Emulated controller → PlayStation**. Allow Nightjar's USB access when it asks, before the stream | Ordinary vibration only |
| Razer Kishi Ultra, in Xbox mode | **Always use the USB driver**, **Emulated controller → PlayStation** and **Waveform-to-rumble fallback**, felt as ordinary vibration | Ordinary vibration only |
| GameSir G8+ MFi and other controllers with ordinary vibration | **Emulated controller → PlayStation** and **Waveform-to-rumble fallback**, felt as ordinary vibration | Ordinary vibration only |

- **Where they are:** **Waveform-to-rumble fallback** is under **Settings → Audio**, the others under **Settings → Controller**. Open **More settings** at the end of the page (**More … settings** on Windows, Linux and macOS).
- **On the PC:** Rubylight needs **Steam Deck and DualSense USB audio and haptics** from its installer. **Virtual controller type** can stay on **Automatic**.
- **Why PlayStation:** a game sends these haptics only to a DualSense. On **Automatic**, the PC gives you one if yours is a PlayStation controller or has motion sensors or a touchpad. Most others become an Xbox controller. With **PlayStation**, games may show PlayStation buttons.
- **Does it work?** On Android, **Waveform haptics** in the Control Center shows whether a DualSense or a Razer Kishi connected by USB is ready, and plays a test pulse. No game is needed.
- **Razer Kishi Ultra in HID mode:** ordinary game vibration needs only that USB access.
- Start a new stream after changing any of these settings.
- iPhone, iPad and Apple TV get ordinary vibration only.

### Games that send no vibration

Nightjar or Rubylight can make vibration from the game's sound. Use one of these two, not both:

| What you want to feel it on | Setting |
| --- | --- |
| The phone or tablet itself, or a controller with ordinary vibration | Nightjar's **Settings → Audio → Audio-to-haptics**. Choose where with **Audio-to-haptics output** on Android and **Haptics output** on iPhone and iPad |
| A DualSense set up as above | Rubylight's **Settings → Sound & controls → Controllers → Host audio-to-haptics** |

With **Waveform-to-rumble fallback** on, a controller with ordinary vibration plays **Host audio-to-haptics**, too. While it does, Nightjar's own **Audio-to-haptics** stays silent on that controller.

## Setup

1. Enable **Settings → Controller → USB DualSense driver** and **USB DualSense audio and haptics** on Android. Both are off by default. Nightjar for Windows, Linux and macOS has one switch, **Settings → Controller → USB DualSense audio and haptics** (off by default); the Android permission steps below do not apply there.
2. Connect the controller by USB, grant Android's USB access request and start a new stream. Reconnect the controller and stream after changing the option.
3. Enable DualSense haptics on the host. On a Windows Rubylight host, select the bundled **USB audio and haptics support** installer component and set **Virtual controller type** (**Settings → Sound & controls → Controllers** in its console) to **Automatic** or **DualSense (USB/IP, waveform haptics)**. See [host setup](https://github.com/RamazanKara/Rubylight/blob/main/docs/dualsense-haptics.md). For waveform-only support with Vibepollo, follow [its host instructions](https://github.com/Nonary/Vibepollo/blob/8b3ea1c4a41c383752475ffa551168a16b024d48/docs/windows-dualsense-haptics.md).
4. Enable native DualSense support in a compatible game. Steam Input translation can prevent the game from seeing the native controller and its audio endpoint.
5. For controller microphone input, enable microphone streaming and grant Android's recording permission. Select the virtual DualSense microphone in the host game or voice application. The controller mute button and the Control Center's **Microphone** share one mute setting; host mute commands and Android's global microphone mute also stop USB capture.

Plugging a headset into the controller sends normal stream sound to it, mixed with any controller-specific audio. Android's media volume controls normal stream sound. Surround streams are mixed to stereo for the headset. Unplugging the headset returns normal sound to Android's usual output. With multiple controllers, the lowest numbered connected headset receives normal stream sound.

Preparing a controller before launch does not change the microphone source. The ordinary Android microphone continues until the host accepts controller capture and the USB microphone opens. If that capture fails or the last controller disconnects, the ordinary microphone can resume only while recording remains authorized and unmuted. Host mute, the stream mute setting, Android's microphone mute and revoked input access prevent this fallback from starting capture. Disconnecting a host-muted controller keeps the fallback muted until you unmute it in the Control Center.

For gyro aiming and radial menus, enable controller motion in Nightjar and configure the game's Steam Input layout on the host. Steam provides [gyro behavior](https://partner.steamgames.com/doc/features/steam_controller/input_source_modes) and [radial menus](https://partner.steamgames.com/doc/features/steam_controller/radial_menus) using the motion and touchpad input Nightjar forwards. Native DualSense effects and Steam Input translation may require different per-game settings.

The Android log reports `DualSense USB waveform backend ready` only after a silent USB audio transfer succeeds. Some older Android TV devices lack the kernel command that reports USB speed. On those devices Nightjar checks that silent transfers run at the expected 1 ms per packet before enabling playback. The controller microphone stays unavailable.

If output fails to open or stops during the stream, Nightjar keeps ordinary controller feedback. **Waveform haptics** in the Control Center shows **Could not open USB haptics interface**. Reconnect the controller to retry.

## Bluetooth on Windows, Linux and macOS

Nightjar for Windows, Linux and macOS also plays the controller speaker and waveform haptics on a DualSense or DualSense Edge connected by Bluetooth, with the same **USB DualSense audio and haptics** switch. It sends Sony's Bluetooth audio reports (one every 10.67 ms, the speaker as a 160 kb/s Opus packet and the haptics at 3 kHz) through its own non-exclusive HID connection to the controller, while SDL keeps its input, rumble, lights and triggers. On macOS, the worker thread warms up the Bluetooth link with calibration feature report `0x05` so the controller enters enhanced report mode before probing, and falls back to Sony Bluetooth HID enumeration if macOS GameController owns the pad. A silent report at stream start checks that the controller takes them; if it does not, the controller keeps ordinary rumble. Reports go only while the host sends sound or haptics, and speaker sound alone leaves ordinary rumble working. Over Bluetooth there is no headset routing and no controller microphone.

## Hosts that send Nonary's speaker format

With a host that sends a PlayStation controller's speaker in Nonary's format (message `0x5602`, as Vibepollo does) and offers neither Rubylight's controller speaker (`0x5533`) nor Foundation Sunshine's touchpad packets, Nightjar for Windows, Linux, macOS and Android asks for it (connection feature `0x08`) while the switch is on. Android plays it over USB only, needs **USB DualSense driver** on too, and silences it whenever the stream's sound is silent: with **Where the sound plays** on **The PC**, muted or at 0% in the Control Center, in the background with that mute on, or during a call. Other volumes in the Control Center leave the controller speaker as loud as it is. Before each arrival of a DualSense that plays sound it sends a 20-byte binding (input packet `0x55000009`) with a fresh owner and capability `0x4000`, and plays only the blocks of that owner, in order. A DualSense that joins a player the PC already has a controller for, such as the on-screen one, keeps that controller and gets no speaker sound until all of that player's controllers have been disconnected, or until the next stream. Another controller that joins the DualSense's player ends its speaker sound in the same way. A Steam Controller's `0x4000` is left alone, and Rubylight hosts keep `0x5533`.

## Troubleshooting missing feedback

After reproducing the problem, use **Settings → App → Report a problem** without closing the app. Include the phone and Android version, controller model, USB connection, exact host version and game. On Vibepollo, also check that the optional **DualSense USB audio and haptics** installer component is installed and the host presents a DualSense to the game. A client setting alone cannot enable the host's audio endpoint or a game's native effects.

The report includes USB HID readiness, the waveform initialization stage, queued controller capabilities and the first received waveform/adaptive-trigger packet in the report. These distinguish USB setup failures from feedback that never arrives from the host. A successful queue result confirms local submission, not that the game produced effects.

A pending USB controller's input waits for its type and capabilities to be queued; rejected startup announcements are retried. Opening the Control Center or unplugging that controller does not bypass this ordering. Buttons already held by an existing controller or on-screen controls can still release while the new controller's announcement is pending.

## Limitations

- **USB only on Android.** Android without root lets no app send Sony's Bluetooth audio reports to a controller, so there the speaker and waveform haptics need USB; Nightjar does not work around this. This option does not convert the samples into phone vibration or ordinary rumble.
- **Additional audio needs a host that supports it (Rubylight; [the speaker alone](#hosts-that-send-nonarys-speaker-format) on Vibepollo).** With a waveform-only host, use another audio device for sound and microphone input. Disable this option and reconnect the controller to restore Android's normal USB audio ownership.
- **Host and game support are required.** Advertising the extension does not generate effects on a host or in a game that does not send waveform samples.
- **Device compatibility.** The USB backend checks the controller's descriptors and transfer support. Unsupported USB configurations retain ordinary feedback. Automated checks cover packets and sample handling; physical sound, haptics and headset switching still need validation on the target devices.

## Reconnects

Interrupted streams use the [bounded, resume-only recovery policy](recovery-and-quality.md). Returning to an established game after screen lock uses the same policy and a fresh decoder; a stopped or replaced host application is never launched again automatically. Hosts that support it (currently Rubylight) retain controller identities and audio endpoints across reconnects, neutralize held controls, and prepare ready USB controllers before launching a game. A controller connected after launch may still require restarting games that only detect devices at startup.

## Protocol and implementation

The encrypted control packet is `0x5601`; connection feature `ML_FF_HAPTICS_PCM` is `0x04` and is offered only while this option is on, because it moves a Vibepollo host's control loop to a 5 ms period; per-controller capability `LI_CCAP_HAPTICS_PCM` is `0x8000`. The version-1 payload has a 12-byte little-endian header followed by 1–240 frames of 48 kHz stereo S16LE actuator PCM. Invalid version, format, controller, reserved fields and lengths are rejected before the Java callback.

Each ready controller owns separate bounded queues for actuator PCM and audible sound. The worker copies actuators to channels 3/4 and sound to channels 1/2 of four-channel USB audio, drops duplicate/out-of-order and stale samples, and discards queued samples across sequence gaps. At most 20 ms of each PCM stream waits in software and 8 ms is submitted to USB. Microphone capture uses its own USB connection so it cannot consume playback completions. Capture is registered with Android's app-operation tracking and stops on mute, permission loss or teardown. HID output keeps waveform mode enabled during adaptive-trigger, audio and light changes; sustained host silence returns control to ordinary rumble.

The Rubylight host's separately advertised encrypted control types are `0x5533` (speaker PCM), `0x5534` (microphone PCM), and `0x5535` (audio state). PCM uses the same bounded 12-byte header and 48 kHz stereo S16LE format. Audio state operation 1 is an eight-byte client capability/mute report; operation 3 acknowledges the host microphone policy. Their flags are playback=1, capture=2, headphones=4, muted=8. Operation 2 is a twelve-byte host HID audio-control update: version, operation, controller index, two valid-field masks, headphone/speaker/microphone volume, routing, microphone LED and mute flags. Audio controls are reliable; PCM is not retransmitted. This extension does not change Nonary's waveform protocol.

The protocol definition retains the GPL-3.0-or-later notice from [Nonary/moonlight-common-c](https://github.com/Nonary/moonlight-common-c/blob/4ea115e8d23d1ca055a2aa8ddcfb601b705b3323/src/ControllerHaptics.h). USB format validation follows the [physical DualSense descriptors published by nondebug](https://github.com/nondebug/dualsense/blob/main/lsusb-descriptor-info.txt). Existing HID reports retain their SDL attribution.
