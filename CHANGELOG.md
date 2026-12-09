# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.2.0] - 2026-12-10

### Added

- Bluesync remembers the output chosen for each application: the app stays
  listed when silent and goes back to that output every time it plays
- Preferences: Erase All Data, and Uninstall Bluesync, which also removes the
  AppImage or the macOS app, or opens the software center for the Flatpak
- A Use as Output button on a running group when another output became the
  default

### Changed

- The button to delete a group is now a trash icon next to its switch

### Fixed

- Groups were missing from KDE Plasma's sound settings, which hides virtual
  outputs by default; they now show up like any other output

## [1.1.0] - 2026-12-09

### Added

- Add or remove outputs of a group while it plays
- Choose the output of each application, for example a voice chat in the
  headset and everything else on a speaker
- Icons and labels for each kind of output: Bluetooth, USB, HDMI, headphones,
  speakers
- An explanation on outputs that share a sound card with another one, such as
  built-in speakers and the headphone jack
- Preferences dialog with a choice of interface language
- Debug information in the About dialog, to copy into bug reports
- macOS version (preview) for Apple Silicon Macs with macOS 15 or later,
  as a disk image: groups, volumes and delays work as on Linux; pair new
  speakers in System Settings, and Bluesync connects and groups them. The
  interface follows the macOS language settings

### Changed

- Groups can hold any output, not only Bluetooth speakers, and the interface
  says so
- Restarting a group (after a rename or a change of outputs) mutes its sound
  meanwhile instead of playing it on another output for a moment
- A group restarts by itself when one of its outputs gets a new name, so it
  keeps playing on it

## [1.0.0] - 2026-12-09

### Added

- Scan for, pair, connect and forget Bluetooth audio devices
- Turn on Bluetooth from the app, including lifting a software block
- Speaker groups built on PipeWire combined outputs, saved between sessions
- Group and per-speaker volume
- Per-speaker delay to keep speakers of different models in sync
- Options to make a group the default output and to start it automatically
- English and French translations
- Portable AppImage and Flatpak bundle, attached to each release

[Unreleased]: https://github.com/basileferi/bluesync/compare/v1.2.0...HEAD
[1.2.0]: https://github.com/basileferi/bluesync/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/basileferi/bluesync/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/basileferi/bluesync/releases/tag/v1.0.0
