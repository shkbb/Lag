<div align="center">

<img src="docs/media/lag.png" width="56" alt="">

# Lag

Instant replay for Windows 10 and 11 · Free and open source

**[Download for Windows](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Setup.exe)** · [Portable ZIP](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Portable.zip) · [Website](https://shkbb.github.io/Lag/) · [Українською](#українською)

</div>

Start recording before a match. When the round ends, press <kbd>Alt</kbd> + <kbd>F10</kbd> to save what just happened. Lag keeps the last 30 seconds to 15 minutes in memory, so you can play all evening without filling a drive with footage.

![Lag in dark mode, showing a local library of six game captures](docs/media/dark.webp)

## Your first replay

1. Install [Lag for Windows x64](https://github.com/shkbb/Lag/releases/latest), or extract the entire portable ZIP and open `Lag.exe`. The installed version checks for updates on launch. Update portable copies manually.
2. Under **Settings → Video**, choose a replay length and a game window or display. Choose **Audio** to record a particular app or your system sound.
3. Select **Start Recording** in Lag or its tray menu. Press <kbd>Alt</kbd> + <kbd>F10</kbd> to save a replay. You can change this shortcut in Settings.
4. Open **Library**, find the clip by game or date and open it in the editor. Trim it, join it with another clip or crop to 9:16. Export as a video or GIF.

## Recording and audio

| Choose how far to rewind | Keep your mic on a separate track |
| --- | --- |
| ![Selecting video presets and replay length](docs/media/presets.gif) | ![Finding and switching on separate audio tracks](docs/media/audio.gif) |

- Lag checks for NVIDIA NVENC, AMD AMF and Intel Quick Sync. If hardware encoding is unavailable, it can use x264 on the CPU. Record to MP4, MKV or MOV.
- Pause while you take a break. The saved clip skips the time you spent paused.
- Choose push-to-talk or RNNoise noise suppression. The webcam and key display are optional. The live performance monitor stays out of the recording.
- Save to a local folder without an account. You can also connect your own Google Drive and upload selected clips. [Privacy](PRIVACY.md)

## Themes

| Light | GTA VI |
| --- | --- |
| [![Library in the light theme](docs/media/light.webp)](docs/media/light.webp) | [![Library in the GTA VI theme](docs/media/neon.webp)](docs/media/neon.webp) |

Choose a theme in Settings or follow the Windows appearance. [How to build a theme](lag-rs/docs/themes/API.md)

## Українською

Перед матчем увімкни запис у вікні Lag або через меню в треї. Після вдалого моменту натисни <kbd>Alt</kbd> + <kbd>F10</kbd>. Lag збереже останню частину гри у файл. Тривалість повтору можна вибрати від 30 секунд до 15 хвилин.

**[Завантажити інсталятор](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Setup.exe)** · [Портативна версія](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Portable.zip) · [Сайт українською](https://shkbb.github.io/Lag/uk.html)

### Перший запуск

1. Для Windows 10 або 11 x64 запусти інсталятор. Він налаштує автоматичні оновлення. Портативну версію розпакуй повністю й відкрий `Lag.exe`. Для її оновлення завантаж свіжий архів.
2. У налаштуваннях відео вибери тривалість повтору та джерело запису. Можна захопити гру або весь екран. Lag підтримує NVIDIA NVENC, AMD AMF, Intel Quick Sync та програмне кодування x264.
3. Вибери, які програми записувати зі звуком. Мікрофон можна зберегти на окремій доріжці, увімкнути за кнопкою або застосувати шумозаглушення RNNoise.
4. Натисни **Почати запис**. Збережи повтор гарячою клавішею або кнопкою **Зберегти повтор**. Час на паузі не потрапить у кліп.
5. Відкрий кліп у бібліотеці. У редакторі можна вирізати зайве, додати текст, змінити швидкість, підігнати кадр під 9:16 чи об’єднати кілька кліпів. Результат можна експортувати у відео або GIF.

Для локального запису акаунт не потрібен. За бажанням можна під’єднати Google Drive і завантажувати вибрані кліпи у власне сховище. [Приватність](PRIVACY.md)

## Building from source

The app lives in `lag-rs/`, a Cargo workspace:

| Crate | Contents |
|---|---|
| `lag-app` | The Slint interface, tray, hotkeys, library, player and editor pages |
| `lag-capture` | Screen capture, encoding and the replay buffer |
| `lag-audio` | Audio capture, mixing and RNNoise |
| `lag-player` | The libmpv player |
| `lag-core` | Settings, presets, languages |
| `lag-ffi` | Bindings to FFmpeg 7.1 and libmpv |

`InstantReplay/` holds the C# 1.x app. It is kept for reference and because it carries runtime files that 2.0 still uses: FFmpeg (`InstantReplay/ffmpeg/`), the RNNoise model (`InstantReplay/rnnoise/`), sounds and the icon.

You need:

- Windows 10 1903 or later, x64.
- [Rust](https://rustup.rs/). `lag-rs/rust-toolchain.toml` selects `stable-x86_64-pc-windows-gnu`, and rustup installs it on the first build.
- [WinLibs](https://winlibs.com/) (MinGW-w64, UCRT) for its `dlltool`. `lag-rs/.cargo/config.toml` points at the maintainer's copy, so change that path to yours. The `dlltool` from llvm-mingw produces import tables that crash the app at startup.
- A libmpv development build, for example `mpv-dev-x86_64` from [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases). Put `libmpv-2.dll`, `libmpv.dll.a` and `include/` into `lag-rs/vendor/mpv/`, or set `LAG_MPV_DIR` to the folder that has them.

FFmpeg and the RNNoise model are already in the repository. `LAG_FFMPEG_DIR` points the build at a different FFmpeg 7.1.

Build:

```bash
git clone https://github.com/shkbb/Lag.git
cd Lag/lag-rs
cargo build --locked --release -p lag-app -p lag-update
```

The app ends up in `lag-rs/target/release/Lag.exe`. The build script copies the FFmpeg and libmpv DLLs, `ffmpeg/` and `rnnoise/` next to it, so you can run it from there.

To make the installer and the portable zip, install [Inno Setup 6](https://jrsoftware.org/isinfo.php) and run:

```powershell
powershell -ExecutionPolicy Bypass -File .\tools\package.ps1 -Version 2.2.4 -Installer -Portable
```

It checks that every runtime file is in place, strips debug info from the shipped `Lag.exe`, and writes `Lag-win-Setup.exe` and `Lag-win-Portable.zip` to `installer/Output/`.


### Збірка з коду

Програма лежить у `lag-rs/`, це Cargo workspace:

| Крейт | Що всередині |
|---|---|
| `lag-app` | Інтерфейс на Slint, трей, гарячі клавіші, сторінки бібліотеки, програвача й редактора |
| `lag-capture` | Захоплення екрана, кодування, буфер повтору |
| `lag-audio` | Захоплення звуку, змішування, RNNoise |
| `lag-player` | Програвач на libmpv |
| `lag-core` | Налаштування, пресети, мови |
| `lag-ffi` | Прив'язки до FFmpeg 7.1 і libmpv |

У `InstantReplay/` лежить C#-версія 1.x. Її залишено для довідки, а ще тому, що там файли, які 2.0 досі використовує: FFmpeg (`InstantReplay/ffmpeg/`), модель RNNoise (`InstantReplay/rnnoise/`), звуки й іконка.

Потрібно:

- Windows 10 1903 або новіша, x64.
- [Rust](https://rustup.rs/). `lag-rs/rust-toolchain.toml` вибирає `stable-x86_64-pc-windows-gnu`, rustup поставить його під час першої збірки.
- [WinLibs](https://winlibs.com/) (MinGW-w64, UCRT) заради його `dlltool`. У `lag-rs/.cargo/config.toml` прописано шлях на ПК автора, змініть його на свій. `dlltool` з llvm-mingw дає таблиці імпорту, через які програма падає на старті.
- Збірка libmpv для розробки, наприклад `mpv-dev-x86_64` з [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases). Покладіть `libmpv-2.dll`, `libmpv.dll.a` і `include/` у `lag-rs/vendor/mpv/` або вкажіть цю папку в `LAG_MPV_DIR`.

FFmpeg і модель RNNoise вже є в репозиторії. Через `LAG_FFMPEG_DIR` можна підставити інший FFmpeg 7.1.

Збірка:

```bash
git clone https://github.com/shkbb/Lag.git
cd Lag/lag-rs
cargo build --locked --release -p lag-app -p lag-update
```

Програма з'явиться в `lag-rs/target/release/Lag.exe`. Скрипт збірки кладе поруч DLL FFmpeg і libmpv, а також `ffmpeg/` і `rnnoise/`, тож запускати можна звідти.

Щоб зробити інсталятор і портативний zip, встановіть [Inno Setup 6](https://jrsoftware.org/isinfo.php) і запустіть:

```powershell
powershell -ExecutionPolicy Bypass -File .\tools\package.ps1 -Version 2.2.4 -Installer -Portable
```

Скрипт перевіряє, що всі потрібні файли на місці, прибирає налагоджувальну інформацію з `Lag.exe` для релізу і кладе `Lag-win-Setup.exe` та `Lag-win-Portable.zip` в `installer/Output/`.


## License / Ліцензія

[GNU General Public License v3.0](LICENSE)
