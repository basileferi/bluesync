<div align="center">

<img src="data/icons/hicolor/scalable/apps/io.github.basileferi.Bluesync.svg" width="128" alt="Bluesync icon">

# Bluesync

**Play audio on several Bluetooth speakers at the same time.**

[![CI](https://github.com/basileferi/bluesync/actions/workflows/ci.yml/badge.svg)](https://github.com/basileferi/bluesync/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Latest release](https://img.shields.io/github/v/release/basileferi/bluesync?include_prereleases)](https://github.com/basileferi/bluesync/releases)

<img src="data/screenshots/main.png" width="420" alt="Bluesync playing on a group of two speakers">

</div>

## Download

| Platform | Download | Notes |
| --- | --- | --- |
| **Linux** | [![AppImage](https://img.shields.io/badge/Download-AppImage-1a5fb4?style=for-the-badge&logo=linux&logoColor=white)](https://github.com/basileferi/bluesync/releases/latest/download/Bluesync-x86_64.AppImage) | Runs on any distribution, nothing to install |
| **Linux** | [![Flatpak](https://img.shields.io/badge/Download-Flatpak-1a5fb4?style=for-the-badge&logo=flatpak&logoColor=white)](https://github.com/basileferi/bluesync/releases/latest/download/Bluesync-x86_64.flatpak) | Integrates with your software center |
| **macOS** | [![DMG](https://img.shields.io/badge/Download-DMG-1a5fb4?style=for-the-badge&logo=apple&logoColor=white)](https://github.com/basileferi/bluesync/releases/latest/download/Bluesync-macOS-arm64.dmg) | Preview · Apple Silicon · macOS 15 or later |
| **Windows** | ![Coming soon](https://img.shields.io/badge/Coming_soon-grey?style=for-the-badge&logo=windows&logoColor=white) | |

All files are also on the [releases page](https://github.com/basileferi/bluesync/releases).
See [Installation](#installation) for how to run them.

Linux can already send sound to several outputs at once, but setting it up
means typing `pactl load-module module-combine-sink …` in a terminal and doing
it again after every reboot. Bluesync turns that into a switch.

## Features

- **Find and pair speakers** without opening the system settings
- **Groups**: combine two or more outputs into one with a single switch:
  Bluetooth speakers and headphones, wired headphones, USB sound cards, HDMI…
- **Change a group on the fly**: tick or untick its outputs while it plays
- **Per-app output**: send one app to your headphones and everything else to
  the speakers, for example a voice chat in the headset and music on the
  speaker. Bluesync remembers the choice and applies it every time the app
  plays
- **Volume control** for the whole group and for each output
- **Sync fix**: delay any speaker by a few milliseconds to remove echo between
  speakers of different brands (in *Advanced Options*)
- **Saved groups** are restored when you open Bluesync, and keep playing after
  you close the window
- Native GNOME design that adapts to small screens, dark style and accent
  colors, and also fits in on KDE Plasma and other desktops
- Available in English and French, with a language setting in **Preferences**

## Installation

### AppImage

Download
[`Bluesync-x86_64.AppImage`](https://github.com/basileferi/bluesync/releases/latest/download/Bluesync-x86_64.AppImage),
make it executable and run it:

```sh
chmod +x Bluesync-x86_64.AppImage
./Bluesync-x86_64.AppImage
```

Most file managers can also do this: open the file's properties and allow it
to run as a program. The AppImage contains everything Bluesync needs, so it
works on old and new distributions alike. To add it to your applications
menu, use a tool such as [Gear Lever](https://flathub.org/apps/it.mijorus.gearlever).

### Flatpak

Download
[`Bluesync-x86_64.flatpak`](https://github.com/basileferi/bluesync/releases/latest/download/Bluesync-x86_64.flatpak),
then install it with your software center or from a terminal:

```sh
flatpak install --user Bluesync-x86_64.flatpak
```

Flatpak downloads the GNOME runtime from Flathub automatically if you do not
have it yet. Bluesync then appears in your applications menu, or you can start
it with:

```sh
flatpak run io.github.basileferi.Bluesync
```

A Flathub release is planned.

### macOS (preview)

Requires a Mac with Apple Silicon (M1 or later) and **macOS 15 Sequoia or
later**. The Mac version is new: please report what works and what does not.

1. Download
   [`Bluesync-macOS-arm64.dmg`](https://github.com/basileferi/bluesync/releases/latest/download/Bluesync-macOS-arm64.dmg),
   open it and drag **Bluesync** into **Applications**.
2. Open Bluesync. Since it is not notarized by Apple, macOS blocks it the
   first time: open **System Settings › Privacy & Security**, scroll down and
   click **Open Anyway**. Or, in Terminal:

   ```sh
   xattr -dr com.apple.quarantine /Applications/Bluesync.app
   ```

3. Allow Bluetooth access when macOS asks.

On macOS, pair new speakers in **System Settings › Bluetooth** (the Bluetooth
button in Bluesync opens it). Bluesync then lists them, connects them and
groups them. Choosing the output of each application is not available on
macOS.

### Build from source

Requirements: Rust 1.85 or later, Meson 1.0 or later, GTK 4.16 or later,
libadwaita 1.6 or later, and the PulseAudio client libraries (used to talk to
PipeWire). These versions ship with Fedora 41, Debian 13, Ubuntu 25.04 and
newer; on older systems, use the AppImage or the Flatpak.

<details>
<summary>Installing the build dependencies</summary>

**Fedora**

```sh
sudo dnf install cargo meson gtk4-devel libadwaita-devel pulseaudio-libs-devel \
    gettext desktop-file-utils appstream
```

**Debian / Ubuntu**

```sh
sudo apt install cargo meson libgtk-4-dev libadwaita-1-dev libpulse-dev \
    gettext desktop-file-utils appstream
```

**Arch Linux**

```sh
sudo pacman -S rust meson gtk4 libadwaita libpulse gettext desktop-file-utils appstream
```

On immutable systems (Fedora Silverblue, Bazzite, …) run these commands inside
a [Toolbx](https://containertoolbx.org/) or
[Distrobox](https://distrobox.it/) container.

</details>

```sh
git clone https://github.com/basileferi/bluesync.git
cd bluesync
meson setup _build --prefix=/usr/local
meson compile -C _build
sudo meson install -C _build
```

To build the Flatpak yourself:

```sh
flatpak run org.flatpak.Builder --user --install --force-clean \
    --install-deps-from=flathub _flatpak build-aux/io.github.basileferi.Bluesync.json
```

To build the AppImage yourself (with [Podman](https://podman.io/) or Docker):

```sh
podman run --rm -v "$PWD":/src:Z -w /src docker.io/library/archlinux:latest \
    sh build-aux/appimage.sh
```

The AppImage is written to `dist/`.

## Usage

1. Turn on your speakers. If they are new, put them in pairing mode.
2. Open Bluesync and click the search button in the top-left corner. Your
   speakers appear under **Nearby Devices**. Click **Pair** on each one.
3. Click **New Group**, pick the speakers you want, and give the group a name.
4. That's it: the group becomes your default output and everything you play
   comes out of all the speakers.

Use the switch next to a group to turn it on and off, and the boxes next to
its outputs to add or remove one while it plays. If one speaker sounds
slightly behind the other, open **Advanced Options** and raise the delay of the
speaker that plays **too early** until the echo disappears.

To send an app somewhere else than the rest, pick its output under
**Applications** while it plays sound. Bluesync remembers it: the app stays in
the list, and goes back to that output every time it plays or when the output
comes back. Pick **Default Output**, or click the clear button, to forget it.

If another output becomes the default, for example after picking one in the
system's sound settings, the group shows a **Use as Output** button to take
the sound back. The trash button next to the switch deletes a group.

**Preferences** (<kbd>Ctrl</kbd>+<kbd>,</kbd>) has the language, **Erase All
Data** to start again from scratch, and **Uninstall Bluesync**, which stops
and deletes your groups and settings before removing the app (for the
Flatpak, it opens your software center to finish).

Built-in speakers and the headphone jack of a laptop are usually the same
output: only one of them plays at a time, so they cannot be grouped together.
Bluesync shows an info button on such outputs.

## How it works

```
┌──────────────┐    D-Bus     ┌──────────────┐
│    BlueZ     │◄────────────►│              │
│ (bluetoothd) │ pair/connect │              │
└──────────────┘              │              │
                              │   Bluesync   │
┌──────────────┐  PulseAudio  │              │
│   PipeWire   │◄────────────►│              │
│ (pipewire-   │   protocol   │              │
│    pulse)    │              └──────────────┘
└──────┬───────┘
       │  combined output "Living Room"
       ├──────► Speaker A
       └──────► Speaker B
```

- **Bluetooth**: Bluesync talks to BlueZ, the Linux Bluetooth service, over
  D-Bus to scan, pair, trust and connect devices. It is the same interface
  your desktop's Bluetooth settings use, so devices paired in Bluesync also
  show up there.
- **Audio**: each group is a PipeWire *combined output*
  (`module-combine-sink`, built on `libpipewire-module-combine-stream`). It
  lives inside the sound server, which is why music keeps playing after you
  close the window. Bluesync rebuilds saved groups when it starts.
- **Sync**: latency compensation is turned on for every group, so PipeWire
  delays faster speakers to match slower ones. The per-speaker delay adjusts
  this with the device's standard *latency offset*, the same setting
  `pavucontrol` shows.
- **Storage**: groups are saved in `~/.config/bluesync/groups.json` (or
  `~/.var/app/io.github.basileferi.Bluesync/config/bluesync/` for Flatpak).

## Troubleshooting

<details>
<summary><b>The group does not appear in the system's sound settings (KDE Plasma)</b></summary>

Bluesync 1.2.0 and later show groups as regular outputs. With older versions,
KDE Plasma hides them unless **Show virtual devices** is checked in the audio
volume applet's settings. If sound plays only on one speaker, check that the
group is the output in use: Bluesync shows **Use as Output** on the group
otherwise.

</details>

<details>
<summary><b>The sound stutters when two Bluetooth speakers play</b></summary>

Two audio streams use a lot of Bluetooth bandwidth, and some adapters
(especially older or combined Wi-Fi/Bluetooth chips) cannot keep up. Try:

- Moving the speakers closer to the computer
- Stopping any device scan (Bluesync stops its own scans after 30 seconds)
- Disconnecting other Bluetooth devices you are not using
- Using a USB Bluetooth 5.x adapter

</details>

<details>
<summary><b>One speaker plays slightly after the other</b></summary>

Each speaker model adds its own delay. Open **Advanced Options** in the group
and raise the delay of the speaker that plays **first**, by steps of 10–20 ms,
until both sound together.

</details>

<details>
<summary><b>A speaker does not show up</b></summary>

Only audio devices are listed. Make sure the speaker is in pairing mode
(usually a long press on the Bluetooth button) and start a new search. If it
was paired with another computer or phone before, turn Bluetooth off on that
device.

</details>

<details>
<summary><b>"Bluetooth is turned off" does not go away</b></summary>

Bluesync tries to lift the software block (rfkill) when you click
**Turn On**. If your laptop has a hardware Bluetooth or airplane-mode switch,
it must be switched on by hand.

</details>

<details>
<summary><b>Getting debug logs</b></summary>

```sh
BLUESYNC_LOG=bluesync=debug bluesync
# or, for the AppImage:
BLUESYNC_LOG=bluesync=debug ./Bluesync-x86_64.AppImage
# or, for the Flatpak:
flatpak run --env=BLUESYNC_LOG=bluesync=debug io.github.basileferi.Bluesync
# or, on macOS:
BLUESYNC_LOG=bluesync=debug /Applications/Bluesync.app/Contents/MacOS/bluesync
```

Without a terminal, **About Bluesync › Troubleshooting › Debug Information**
shows the same recent log lines, ready to copy into a bug report.

`pactl list short sinks` shows every output, including the groups Bluesync
creates (`bluesync_…`).

</details>

## Roadmap

- Publish on Flathub
- macOS: pair new speakers from the app
- Automatic sync calibration with the microphone
- Remember volumes per group
- Windows support (needs a virtual audio driver; not started)

## Contributing

Bug reports, translations and pull requests are welcome. See
[CONTRIBUTING.md](CONTRIBUTING.md) to get started, and please follow the
[Code of Conduct](CODE_OF_CONDUCT.md).

## License

Bluesync is released under the [Apache License 2.0](LICENSE).
