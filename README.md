# sn6140-ctl

A lightweight, native Linux desktop GUI utility in Rust dedicated exclusively to controlling the sample rate and bit depth of the **Senary/Conexant SN6140** HDA audio codec on PipeWire + WirePlumber 0.5+.

<p align="center">
  <img src="assets/screenshot.png" alt="SN6140 Audio Controller" width="460" />
</p>

## Features

- **Strict SN6140 Hardware Scope**: Automatically scans `/proc/asound/card*/codec#*` for `SN6140` and resolves its matching PipeWire analog stereo sink (`pw-dump` with `pactl` fallback). Displays a clear error banner and disables controls if the SN6140 codec is not present.
- **Sample Rate Control (`48 kHz` | `96 kHz` | `192 kHz`)**: Updates PipeWire runtime metadata (`clock.force-rate`) and automatically sets `clock.force-quantum` (`1024` for `96/192 kHz` to prevent DSP crackling with EasyEffects, `0` for `48 kHz`).
- **Bit Depth Control (`16-bit` | `24-bit`)**: Maps `24-bit` to `S32LE` (`snd_hda_intel` 24-in-32 PCM container) and `16-bit` to `S16LE` via WirePlumber 0.5+ SPA-JSON rules.
- **Staged Apply & Password Confirmation**: Selecting options stages changes without interrupting playback. Clicking **Apply** opens a password modal validated via `sudo -S -k -v`, persists both user (`~/.config/...`) and system-wide (`/etc/...`) PipeWire/WirePlumber drop-in configs, restarts `wireplumber`, and automatically refreshes EasyEffects if running.
- **Live Hardware Telemetry**: Polls `/proc/asound/card<N>/pcm*p/sub0/hw_params` every 500 ms to show real ALSA hardware negotiation state alongside the active PipeWire graph rate.
- **Native Wayland UI**: Compact KDE Breeze Dark interface (`eframe` / `egui` with native Wayland + X11 fallback).

## Quick Installation

Clone the repository and run the cross-distro installer (supports Arch-based `pacman`, Debian/Ubuntu `apt-get`, Fedora/RHEL `dnf`, and openSUSE `zypper`):

```bash
git clone https://github.com/ItzNeyruu/SN6140-linux-controller.git
cd SN6140-linux-controller
./install.sh
```

The installer automatically installs required runtime/build dependencies, compiles `sn6140-ctl` (or uses a prebuilt binary if present), installs `/usr/local/bin/sn6140-ctl`, and creates a desktop launcher at `/usr/local/share/applications/sn6140-ctl.desktop`.

## Prebuilt Release Packages

Download prebuilt binaries and packages from the [GitHub Releases](https://github.com/ItzNeyruu/SN6140-linux-controller/releases) page:

- **Universal Tarball (`sn6140-ctl-linux-x86_64.tar.gz`)**: Extract and run `./install.sh` to install the prebuilt binary without compiling.
- **Debian / Ubuntu (`.deb`)**: `sudo apt install ./sn6140-ctl_*.deb`
- **Fedora / openSUSE / RHEL (`.rpm`)**: `sudo dnf install ./sn6140-ctl-*.rpm` (or `sudo zypper install ./sn6140-ctl-*.rpm`)

## Uninstallation

```bash
./install.sh --uninstall
```

## License

[MIT](LICENSE)
