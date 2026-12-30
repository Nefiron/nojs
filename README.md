# Nojs

A small tray app that plays noise against tinnitus, with control over which ear
gets the most of it. Written in Rust, for Linux desktops with PipeWire.

    ./install.sh               # build and install into ~/.local
    ./install.sh --uninstall

Open **Nojs** from your applications. Closing the window leaves it in the tray.

| Tray icon    |                                              |
| ------------ | -------------------------------------------- |
| Click        | Menu: play, dominant side, noise, volume     |
| Middle-click | Play / pause                                 |
| Scroll       | Volume                                       |
| Double-click | Open the controls                            |

Nojs also appears among the desktop's media players, such as GNOME's notification
panel. Previous / next switch between the noises.

## Packages

`packaging/aur` holds the Arch package. Remove a copy installed with `install.sh`
before installing it, because the copy in `~/.local` would be used instead.

## Desktops

| Desktop | Tray icon | Media keys |
| --- | --- | --- |
| GNOME | Needs the *AppIndicator and KStatusNotifierItem Support* extension | Go to your browser or music player first, then the noise |
| Cinnamon | Built in | Same as GNOME |
| KDE Plasma | Built in | Plasma chooses the player |
| Others | Needs a panel with StatusNotifierItem support | Depends on the desktop |

If media keys pause the noise instead of your music, turn off *Show in media
controls* in the window, or run `nojs media off`. The controls window needs
libadwaita 1.7 or newer; the tray and command line do not.

The dominant ear always stays at full level; moving the slider only turns the
other one down.

## Command line

`nojs toggle`, `nojs side -50`, `nojs volume 30`, `nojs noise pink`; see
`nojs --help`. Bind `nojs toggle` to a key in your desktop's keyboard settings
for a global shortcut.

## Layout

- `src/main.rs`: background player, D-Bus service, command line
- `src/noise.rs`: noise generation and balance
- `src/audio.rs`: PipeWire output, suspended while paused
- `src/tray.rs`: tray icon and menu
- `src/mpris.rs`: media player interface for the GNOME panel and media keys
- `src/window.rs`: the controls, a separate program so GTK is only loaded while open

Settings are in `~/.config/nojs/settings`. It always starts paused.

## Licence

MIT, see [LICENSE](LICENSE).
