# Lag on Linux: the map

Goal: one Lag for Windows and Linux, the same features, released together. The port goes in small steps; after each
one Windows works as before and `tools/linux-check.sh` passes. The app runs on Linux and records a desktop and a game on a
real laptop. Since 3.0.0 its packages are on GitHub as a beta: few people have played with it for an evening yet.

    bash lag-rs/tools/linux-check.sh                          # builds and tests everything (from Windows: in WSL)
    LAG_FFMPEG_DIR="$(bash lag-rs/tools/ffmpeg-linux.sh)" cargo build -p lag-app
    bash lag-rs/tools/release-linux.sh <out>                  # the packages for everybody, built inside Debian 12
    bash lag-rs/tools/package-flatpak.sh <out>                # and the Flatpak, from the archive in <out>
    bash lag-rs/tools/package-linux.sh <out>                  # the same from a build for this system only
    bash lag-rs/tools/linux-window.sh <Lag> <script> <out>    # a real window in a KDE nobody sees

## How the code is split

* Shared logic stays in one file. Only what touches the system goes into a pair next to it (`hardware/windows.rs` +
  `hardware/linux.rs`), chosen with `cfg` and always called `os`. A third file is a way of the same system
  (`hotkeys/x11.rs`, `surface/wayland.rs`).
* The same tests run on both sides (`transport_tests.rs`: WinHTTP and libcurl against one scripted server).
* The `windows` crates are dependencies of Windows only, the X11, Wayland and D-Bus ones of Linux only.
* A system library that only one feature needs is looked up at run time (`lag_ffi::library!`): without it that
  feature is off and Lag still starts.
* Tests never play a sound, open a window or touch the keyring of whoever runs them. What needs a card or a desktop
  skips itself where there is none.

## Where it stands

| Part | How | Seen working |
|---|---|---|
| Settings, hardware, log | XDG folders, `/sys` + EDID, `/proc`, `pw-dump` | everywhere |
| Clouds | libcurl, libsecret, `xdg-open` | tests |
| Player, editor, previews | the system's libmpv, its render API drawn into Lag's window | tests, KDE |
| FFmpeg | Lag's own 7.1.5 (`tools/ffmpeg-linux.sh`) | everywhere |
| Sound | PulseAudio's protocol, which PipeWire speaks too (`pulse.rs`) | tests, virtual machine |
| Picture | ScreenCast portal + PipeWire (`linux/portal.rs`, `linux/screen.rs`); an X11 session without a portal is asked itself (`linux/x11.rs`) | KDE, GNOME, Sway, openbox |
| Colours, scaling, overlays of the recording | OpenGL ES (`linux/convert.rs`, `overlay/linux.rs`) | Intel, a card through WSL, software |
| Encoders | VAAPI, NVENC, otherwise x264 | VAAPI on Intel and x264: whole recordings; NVENC and AMD: nobody yet |
| Camera in the recording | Video4Linux (`overlay/webcam/linux.rs`) | the kernel's virtual camera |
| Keys in the recording | X server's raw keys (`linux/keys.rs`) | openbox |
| Window, frame, tray, one instance | winit, StatusNotifierItem, D-Bus | KDE, GNOME, Sway, openbox |
| Lag in the terminal (`crates/lag-cli`) | `lag-service` without a window; no libmpv, no toolkit | KDE: recording, replay, screenshot, hotkeys, `daemon` |
| Strip, notifications, statistics over the game | layer-shell, else an X11 window (`shell/surface.rs`) | KDE, GNOME, Sway, openbox; statistics over a game on GNOME |
| Hotkeys | GlobalShortcuts portal, else (or while it is silent) the X server's raw keys | KDE, GNOME 50 and 51, openbox |
| Screenshot | Screenshot portal, else the X server | all four |
| Package | `tools/package-linux.sh`: `/usr/lib/lag` with its own FFmpeg and libmpv's relatives, `/usr/bin/lag` | Arch, Debian 13, Ubuntu 24.04 and 26.04, Fedora 45 |
| Updater | not yet, see "Decisions" | |

"KDE, GNOME, Sway, openbox" were tried in a virtual machine (Arch, December 2026) without a real card.

One build for all (`release-linux.sh`) was tried in virtual machines with those systems' own kernels, libraries and
desktops: the window, the permission, recording, saving a replay, a screenshot. The picture is drawn and encoded by
the processor there, so they say nothing about speed or a card's driver:

| System | Kernel | Desktop | glibc | Hotkeys |
|---|---|---|---|---|
| Debian 13 | 6.12 | KDE 6.3 | 2.41 | portal |
| Ubuntu 24.04 | 6.8 | GNOME 46 | 2.39 | no portal for them yet: X11 programs, or a key of the desktop |
| Ubuntu 26.04 | 7.0 | GNOME 50 | 2.43 | portal |
| Fedora 45 | 7.2 | GNOME 51 | 2.44 | portal |

The packages, each installed on a clean system without a desktop, all libraries found, and removed again:

| File | For | Installed with |
|---|---|---|
| `lag_<version>_amd64.deb` | Debian 13, Ubuntu 24.04 (so 26.04) | `sudo apt install ./lag_...deb` |
| `lag-<version>-1.x86_64.rpm` | Fedora 45; openSUSE untried. Not signed | `sudo dnf install ./lag-...rpm` |
| `lag-<version>-1-x86_64.pkg.tar.zst` | Arch | `sudo pacman -U` |
| `aur/lag-bin`, `aur/lag-cli-bin` | the same two names in the AUR | after a release on GitHub that has the archive: its address and sum are inside |
| `lag-<version>-x86_64.flatpak` | everything with Flatpak | `flatpak install` |
| `lag-<version>-linux-x86_64.tar.zst` | anything else; names no dependencies, the lists are in `package-linux.sh` | |

Without `libxkbcommon-x11` Lag does not start in an X11 session (the log names it); without `pw-dump` its lists of
microphones and outputs are empty.

**The Flatpak** was tried on Fedora 45 with GNOME 51 (virtual machine): the window, the permission for the screen,
recording, a replay, a screenshot, the player, deleting a clip, the hotkeys, starting with the system, `flatpak run io.github.shkbb.Lag --do save`.
What a sandbox changes:

* It sees none of the other processes, so it does not know which game runs: it records the screen, and clips carry
  no name of a game. Where that matters the other packages are better.
* A folder that the sandbox was not given can be written to, but only in memory: the file is gone with Lag. So Lag
  takes the user's folder only when it is on a disk, else `~/.var/app/io.github.shkbb.Lag/data/` (`user_folder`).
* Each start is a sandbox of its own; they share only `$XDG_RUNTIME_DIR/app/<id>`: Lag's lock and socket live there.
* The trash (themes) and starting with the system go through portals.
* Untried: a real card, the tray, the clouds' keyring, a camera.

Desktops on the laptop's real card (Intel), each in a session nobody saw, 2560x1600 at 60 through VAAPI:

| Desktop | Screen | Frames a second | Exactly on time |
|---|---|---|---|
| GNOME 50 | 60 Hz | 59.9 | 99.8 % |
| Plasma 6.7 | 60 Hz | 59.6 | 99.4 % |
| Hyprland | 120 Hz | 30 to 51 | the portal's limit, see below |

A laptop, December 2026: Arch, GNOME 50 on Wayland, Intel Iris Xe (i5-11320H), a screen of 2560x1600 at 120 Hz.
Lag recorded the whole screen at its full size, 60 frames a second, H.264 through VAAPI without a copy in memory:

| | without recording | recording |
|---|---|---|
| BADLAND (Steam), frames a second | 62.1 | 62.1 |
| its longest frames (99 %) | 27.5 ms | 28.5 ms |
| the whole processor | 10.8 % | 18.4 % |
| Lag alone, of the whole processor / memory | 0.1 % / 370 MB | 1.6 % / 399 MB |
| Lag on the card: drawing / encoder | 0 / 0 | 41 % / 37 % at 390 of 1250 MHz |

Of the recording's frames 97.5 % are exactly 16.67 ms apart, the others twice that; of a desktop in motion 98.6 %.

## Not tried yet

* A demanding game: frame pacing while it needs the whole card, its sound alone, the strip over it.
* AMD. Everything about it follows Mesa's documentation and Intel's behaviour.
* A real camera, a turned screen, two graphics cards, several screens on a real desk.

## What a desktop allows

* **Recording asks.** The first recording opens the desktop's own question; the answer is kept. A refusal stops the
  recording and says so, a desktop that gives no picture is asked again every 15 seconds.
* **The portal wants to know who asks.** Lag puts `io.github.shkbb.Lag.desktop` into the user's applications and
  registers under that name; KDE and GNOME give hotkeys to nobody else.
* **No HDR.** KWin and Mutter turn an HDR screen into sRGB before a program gets the picture, and the portal has no way
  to ask for more. Recordings have the right ordinary colours; the setting is not shown on Linux.
* **GNOME keeps Alt+F6, F7, F8 and F10 for itself**, so of Lag's usual keys only Alt+F9 works there. Its tray needs
  the AppIndicator extension. It has no layer-shell: overlays go through Xwayland.
* **Sway has no portal for hotkeys.** Keys pressed in X11 programs, which most games are, still work; for the rest a
  key of the desktop can run `Lag --do save` (`record`, `strip`, ...).
* **Wayland tells no program what is pressed in another one.** The keys in the recording and the hotkeys without a
  portal come from X11 programs only.
* **X11 without a compositor** (KDE switches it off for games) has no transparency: overlays are cut to their shape
  and the dimming behind the strip is off.

* **Every desktop counts frames its own way** (`linux/stream.rs`, `every_nth` and `twice`). GNOME drops a frame that
  comes a microsecond early: Lag asks for every second (third, …) frame of a fast screen, and on one of 60 Hz for no
  limit at all (46 frames a second became 60). KDE rounds a limit to whole milliseconds: no limit there either, unless
  the screen gives twice as many as are recorded.
* **Hyprland's portal gives 30 to 50 frames a second** of a screen of 60 or 120 Hz, to every program (GStreamer got
  30 and 45): it waits after each picture. It names layouts of three parts and hands over one, and after a third
  question it gives frames in memory only: Lag leaves those layouts out from the start.
* **PipeWire 1.0** (Ubuntu 24.04) now and then agrees on a stream and hands over empty buffers: Lag asks again.
* **libva 2.20** (Ubuntu 24.04) falls over when it is given a window drawn by the processor: Lag's player does not ask
  it for a card then.
* **A portal can stay silent**: GNOME's never answers about hotkeys if a part of its settings did not start. After ten
  seconds Lag listens to the X server meanwhile.
* **mpv before 0.38** does not know all of Lag's options; one it refuses is left out.
* **KDE's portal saves its own copy of a screenshot** in the pictures folder, and without that folder it answers
  "refused": Lag makes one for the moment.
* **The question about screenshots stands above everything.** If Lag is killed before it is answered, the portal
  (xdg-desktop-portal) waits for the answer and serves nobody else.

## For tests

* `LAG_AO=null`: the player makes no sound. `PULSE_SERVER=none PIPEWIRE_REMOTE=none`: Lag finds no sound server.
* `LAG_OVERLAY=x11`: overlays through X11 where layer-shell would do.
* A desktop started by a systemd unit with `PAMName=login` gets the right `wake_alarm`, and then GNOME writes empty
  screenshots (bwrap refuses): start it through `setpriv --ambient-caps -all --inh-caps -all`.
* `modprobe vivid n_devs=1 node_types=0x1`: a camera that shows a test picture.
* Sway in a virtual machine: `WLR_RENDERER=pixman`, otherwise its portal finds no card and falls over.

## Steps left

1. AMD, and a game that needs the whole card.
2. The updater, a release together with Windows.
3. GNOME: other keys by default, or a word about the taken ones (the owner's choice).

## Decisions

Made:

* Signed-in accounts live in the desktop's keyring. Without a keyring they are kept in memory until Lag is closed
  and never written to the disk in plain text.
* HTTP goes through the system's libcurl: its certificates and proxy settings, nothing to update with Lag.
* FFmpeg is Lag's own 7.1.5 on both systems, from the same commit: one tested version everywhere, whatever the
  distribution carries. The bindings are one file; the size and every field offset of its 69 structures (748
  fields) were compared with what clang sees in the Linux headers, no difference.
* The X server is never asked to give a key to Lag alone: the desktop or the game may need it too.

* **Where the packages live** (the owner, December 2026): every file on GitHub's releases, the Flatpak too, and
  `lag-bin` and `lag-cli-bin` in the AUR, after the release their archives are in. Not Flathub. On 23 December 2026
  the AUR took no new accounts, so until it does the README and the release notes name only the files on GitHub.
* Lag in the terminal (`lag-cli`) is a package of its own next to `lag`; either works without the other. Portals know it
  as `io.github.shkbb.LagCli`, so its package has a `.desktop` file: without one KDE and GNOME give it no hotkeys.
  With both installed it uses the name of `lag`: KDE gives a key to one program only.

## Known differences to handle

* A keyring call blocks while the desktop asks for its password: never on the window's thread.
* libmpv refuses to start unless `LC_NUMERIC` is "C": a toolkit that calls `setlocale` must put it back.
* mpv chooses the sound output itself (PipeWire, PulseAudio, ALSA); on Windows Lag names WASAPI.
