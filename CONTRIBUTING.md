# Contributing to Bluesync

Thanks for your interest in Bluesync! This guide explains how to set up a
development environment and what to check before opening a pull request.

## Reporting bugs

Open an [issue](https://github.com/basileferi/bluesync/issues/new/choose) and
include your distribution, how you installed Bluesync, the speaker models, and
debug logs (`BLUESYNC_LOG=bluesync=debug bluesync`).

## Development setup

Install the build dependencies listed in the [README](README.md#build-from-source),
then:

```sh
cargo run
```

`cargo run` is enough for day-to-day work. Translations, the desktop file and
the icons are only installed by Meson:

```sh
meson setup _build -Dprofile=debug
meson compile -C _build
meson test -C _build
```

On immutable systems (Fedora Silverblue, Bazzite, …), develop inside a
container:

```sh
distrobox create -n bluesync-dev -i registry.fedoraproject.org/fedora-toolbox:45
distrobox enter bluesync-dev
sudo dnf install cargo meson gtk4-devel libadwaita-devel pulseaudio-libs-devel \
    gettext desktop-file-utils appstream
```

If Bluetooth shows as unavailable inside the container, the system bus socket
may be missing:

```sh
sudo mkdir -p /run/dbus
sudo ln -sf /run/host/run/dbus/system_bus_socket /run/dbus/system_bus_socket
```

## Project layout

| Path | Contents |
| --- | --- |
| `src/bluetooth.rs` | BlueZ client: device list, scan, pair, connect |
| `src/audio.rs` | Sound server client: outputs, volumes, combined outputs |
| `src/store.rs` | Saved groups and window state |
| `src/window.rs` | Main window and the logic that keeps everything in sync |
| `src/widgets/` | Device rows, group cards and the new group dialog |
| `data/` | Desktop file, AppStream metainfo, icons, screenshots |
| `po/` | Translations |
| `build-aux/` | Flatpak manifest, AppImage script and build helpers |

## Before opening a pull request

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

- Keep pull requests focused on one change.
- Follow the [GNOME Human Interface Guidelines](https://developer.gnome.org/hig/)
  for anything visible: header capitalization for titles and buttons,
  sentence capitalization for descriptions.
- Wrap every user-visible string in `gettext`, `gettext_f`, `ngettext` or
  `ngettext_f`, and add new source files to `po/POTFILES.in`.
- Add a screenshot to pull requests that change the interface.

### Commit messages

Write the subject in the imperative mood, under 72 characters, with an
optional scope:

```
window: stop scanning before pairing
```

Explain *why* in the body when it is not obvious.

## Translations

Translations live in `po/`. To add a language:

```sh
meson setup _build   # once
meson compile -C _build bluesync-pot
cd po && msginit --locale=de --input=bluesync.pot --output=de.po
```

Then add the language code to `po/LINGUAS`, translate `de.po` with an editor
such as [Gtranslator](https://flathub.org/apps/org.gnome.Gtranslator) or
Poedit, and open a pull request.

To update existing translations after strings change:

```sh
meson compile -C _build bluesync-pot bluesync-update-po
```

Placeholders written `{}` must be kept in the translation. To test a
translation without installing it:

```sh
meson compile -C _build
BLUESYNC_LOCALEDIR=_build/po LANGUAGE=de cargo run
```

## Releasing

1. Update the version in `Cargo.toml` and `meson.build`, and add a `<release>`
   entry to `data/io.github.basileferi.Bluesync.metainfo.xml.in` and
   `CHANGELOG.md`.
2. Commit, then tag: `git tag -a v1.1.0 -m "Bluesync 1.1.0"` and push the tag.
3. The release workflow builds `Bluesync-x86_64.AppImage` and
   `Bluesync-x86_64.flatpak` and attaches them to a GitHub release. Tags must
   start with `v`, or the workflow does not run.
