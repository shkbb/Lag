<div align="center">

<img src="docs/media/lag.png" width="56" alt="">

# Lag

Instant replay for Windows 10 and 11. Linux and terminal versions are in beta. Free and open source.

**[Download for Windows](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Setup.exe)** · [Portable ZIP](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Portable.zip) · [Linux and terminal](https://github.com/shkbb/Lag/releases/latest) · [Website](https://shkbb.github.io/Lag/) · [Українською](#українською)

</div>

Lag records your game in the background and keeps the last 30 seconds to 15 minutes in memory. Press <kbd>Alt</kbd> + <kbd>F10</kbd> after a good moment and it is saved as a video file. Everything you don't save is dropped, so the drive doesn't fill up with footage.

![Lag library with six game captures](docs/media/dark.webp)

## Getting started

1. Run [the installer](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Setup.exe), or unpack the whole [portable ZIP](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Portable.zip) and open `Lag.exe`. The installed version updates itself. For the portable one, download a new ZIP.
2. In **Settings → Video**, pick a replay length and what to record. The presets there are already matched to your hardware.
3. Press **Start Recording** in the window or in the tray menu, and play.
4. Press <kbd>Alt</kbd> + <kbd>F10</kbd> to save a replay. It appears in the **Library**, where you can open it in the editor.

| Default hotkey | Action |
| --- | --- |
| <kbd>Alt</kbd> + <kbd>F10</kbd> | Save a replay |
| <kbd>Alt</kbd> + <kbd>F9</kbd> | Take a screenshot |
| <kbd>Alt</kbd> + <kbd>F8</kbd> | Pause or resume |
| <kbd>Alt</kbd> + <kbd>F7</kbd> | Start or stop recording |
| <kbd>Alt</kbd> + <kbd>F6</kbd> | Open the overlay, once it is turned on in **Settings → Overlay** |

All of them can be changed in Settings.

## What it can do

| Video presets and replay length | Several screens in one video |
| --- | --- |
| ![Choosing a video preset and a replay length](docs/media/presets.gif) | ![Trying different layouts for three screens](docs/media/screens.gif) |

**Video**

- Encodes on the graphics card with NVIDIA NVENC, AMD AMF or Intel Quick Sync, or on the processor with x264. Files are MP4, MKV or MOV.
- Records a game, one display, or several displays in one video. Choose a ready layout or drag and resize the screens yourself.
- Records in HDR (H.265 or AV1) when HDR is on in Windows. You can turn this off, and Lag remembers it.
- On a computer with two graphics cards, one can run the game while the other encodes.
- Time spent on pause is left out of the clip.

**Sound**

- Records all system sound or only the apps you choose.
- Can keep the microphone on its own track, so you can remove your voice later and leave the game sound.
- Has push-to-talk and RNNoise noise suppression.

**During the game**

![Overlay with buttons for recording, replays, screenshots and devices](docs/media/overlay.webp)

- The overlay is a strip of tiles over the game: record, save a replay, take a screenshot, change the microphone or the recording source. It is off by default, and it is not shown above games in exclusive fullscreen.
- The webcam and pressed keys can be added to the video. The performance monitor is visible only to you.

**After the game**

- The library sorts clips by game and date.
- The editor trims, joins, changes speed, adds text and crops to 9:16. Export to a video or a GIF.
- Clips stay in a folder on your computer and no account is needed. If you want, connect your own Google Drive and upload the clips you choose.

| Dark | Light |
| --- | --- |
| [![Library in the dark theme](docs/media/dark.webp)](docs/media/dark.webp) | [![Library in the light theme](docs/media/light.webp)](docs/media/light.webp) |

There is also a winter theme, available until 10 January 2027. You can [make your own theme](lag-rs/docs/themes/API.md). The interface is translated into 17 languages.

## Linux (beta)

Lag for Linux has the same library, player, editor and settings. **It is a beta:** it has been tested on a small number of computers, and we don't know yet how stable it is on others. If something breaks, please [open an issue](https://github.com/shkbb/Lag/issues).

Packages for x86-64 are on the [release page](https://github.com/shkbb/Lag/releases/latest):

| System | Package | Install with |
| --- | --- | --- |
| Debian 13, Ubuntu 24.04 or later | `lag_…_amd64.deb` | `sudo apt install ./lag_…_amd64.deb` |
| Fedora | `lag-….x86_64.rpm` | `sudo dnf install ./lag-….x86_64.rpm` |
| Arch | `lag-…-x86_64.pkg.tar.zst` | `sudo pacman -U lag-…-x86_64.pkg.tar.zst` |
| Any system with Flatpak | `lag-…-x86_64.flatpak` | `flatpak install ./lag-…-x86_64.flatpak` |
| Others | `lag-…-linux-x86_64.tar.zst` | unpack it |

It works on KDE, GNOME, Sway and X11 and encodes with VAAPI, NVENC or the processor. Differences from Windows:

- Recordings have standard colors, without HDR.
- The Flatpak version cannot see which game is running, so it records the display.
- There are no automatic updates yet.

## Lag CLI (beta)

Lag CLI is Lag in the terminal, for Windows and Linux. It has the same recorder, library and settings. **It is a beta too.**

![Lag CLI showing a library of clips](docs/media/cli.webp)

```bash
lag-cli                          # open the interface
lag-cli daemon                   # record without the interface; hotkeys work
lag-cli save                     # save a replay in the Lag that is running
lag-cli trim clip.mp4 0:10-0:45  # cut without re-encoding
lag-cli config                   # list the settings; "config NAME VALUE" changes one
lag-cli help                     # everything else
```

For Windows, download `lag-cli-win-x64.zip`. For Linux, take the package with `lag-cli` in its name. It has color themes, and [you can make your own](lag-rs/docs/themes/CLI.md).

## Statistics and telemetry

**Usage statistics** are for you: saved replays, recording time, the longest replay, the most recorded game. They stay on your computer.

**Anonymous telemetry** lets the developer see how many people use Lag. Lag sends each of these events once: first use (Windows or Linux, desktop or terminal), and 10, 100, 1000 and 10,000 saved replays. Names, identifiers, games, clips, settings and hardware data are not collected.

You can disable it in **Settings → General** or with `lag-cli config telemetry off`. Nothing is sent during the first ten minutes after Lag starts, so there is time to disable it before anything goes out. Details are in the [privacy policy](PRIVACY.md).

## Building from source

The app is a Cargo workspace in `lag-rs/`:

| Crate | Contents |
|---|---|
| `lag-app` | The Slint interface: window, tray, overlay, library, player, editor |
| `lag-cli` | Lag in the terminal |
| `lag-service` | Shared by both: recording, hotkeys, library, clouds, statistics |
| `lag-capture` | Screen capture, encoding and the replay buffer |
| `lag-audio` | Audio capture, mixing and RNNoise |
| `lag-player` | The libmpv player |
| `lag-core` | Settings, presets, languages |
| `lag-ffi` | Bindings to FFmpeg 7.1 and libmpv |

`InstantReplay/` holds the old C# version 1.x. It is kept for reference, and the build still takes files from it: FFmpeg (`InstantReplay/ffmpeg/`), the RNNoise model (`InstantReplay/rnnoise/`), sounds and the icon.

You need:

- Windows 10 1903 or later, x64.
- [Rust](https://rustup.rs/). `lag-rs/rust-toolchain.toml` selects `stable-x86_64-pc-windows-gnu`, and rustup installs it on the first build.
- [WinLibs](https://winlibs.com/) (MinGW-w64, UCRT) for its `dlltool`. The one from llvm-mingw produces import tables that crash the app at startup, so tell Rust which to use: `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS=-C dlltool=<WinLibs>/mingw64/bin/dlltool.exe`.
- A libmpv development build, for example `mpv-dev-x86_64` from [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases). Put `libmpv-2.dll`, `libmpv.dll.a` and `include/` into `lag-rs/vendor/mpv/`, or set `LAG_MPV_DIR` to the folder that has them.

FFmpeg and the RNNoise model are already in the repository. To use another FFmpeg 7.1, set `LAG_FFMPEG_DIR`.

```bash
git clone https://github.com/shkbb/Lag.git
cd Lag/lag-rs
cargo build --locked --release -p lag-app -p lag-update -p lag-cli
```

The app ends up in `lag-rs/target/release/Lag.exe`. The build script copies the FFmpeg and libmpv DLLs, `ffmpeg/` and `rnnoise/` next to it, so you can run it from there.

To make the installer and the ZIP files, install [Inno Setup 6](https://jrsoftware.org/isinfo.php) and run this in `lag-rs/`:

```powershell
powershell -ExecutionPolicy Bypass -File .\tools\package.ps1 -Version 3.0.0 -Installer -Portable -Cli
```

The files are written to `installer/Output/`. Building for Linux is described in [docs/LINUX.md](lag-rs/docs/LINUX.md).

---

## Українською

Lag записує гру у фоні й тримає в пам’яті останні 30 секунд – 15 хвилин. Натисніть <kbd>Alt</kbd> + <kbd>F10</kbd> після вдалого моменту, і він збережеться як відеофайл. Решта запису просто зникає й не займає місця на диску.

**[Завантажити для Windows](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Setup.exe)** · [Портативна версія](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Portable.zip) · [Linux і термінал](https://github.com/shkbb/Lag/releases/latest) · [Сайт](https://shkbb.github.io/Lag/uk.html)

### Як почати

1. Запустіть [інсталятор](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Setup.exe) або повністю розпакуйте [портативний ZIP](https://github.com/shkbb/Lag/releases/latest/download/Lag-win-Portable.zip) і відкрийте `Lag.exe`. Встановлена версія оновлюється сама. Для портативної треба завантажити новий ZIP.
2. У розділі **Налаштування → Відео** виберіть тривалість повтору й що записувати. Пресети там уже підібрані під ваш комп’ютер.
3. Натисніть **Почати запис** у вікні або в меню трея й грайте.
4. Натисніть <kbd>Alt</kbd> + <kbd>F10</kbd>, щоб зберегти повтор. Він з’явиться в **Бібліотеці**, звідки його можна відкрити в редакторі.

| Клавіші за замовчуванням | Дія |
| --- | --- |
| <kbd>Alt</kbd> + <kbd>F10</kbd> | Зберегти повтор |
| <kbd>Alt</kbd> + <kbd>F9</kbd> | Зробити знімок екрана |
| <kbd>Alt</kbd> + <kbd>F8</kbd> | Поставити на паузу або продовжити |
| <kbd>Alt</kbd> + <kbd>F7</kbd> | Почати або зупинити запис |
| <kbd>Alt</kbd> + <kbd>F6</kbd> | Відкрити оверлей, якщо його ввімкнено в розділі **Налаштування → Оверлей** |

Усі клавіші можна змінити в налаштуваннях.

### Що вміє Lag

**Відео**

- Кодує на відеокарті через NVIDIA NVENC, AMD AMF чи Intel Quick Sync або на процесорі через x264. Зберігає в MP4, MKV або MOV.
- Записує гру, один екран або кілька екранів в одне відео. Можна взяти готову розкладку або самому розставити екрани й змінити їхній розмір.
- Записує в HDR (H.265 або AV1), якщо HDR увімкнено у Windows. Це можна вимкнути, і Lag запам’ятає ваш вибір.
- Якщо в комп’ютері дві відеокарти, на одній може йти гра, а на іншій кодуватися запис.
- Час на паузі в кліп не потрапляє.

**Звук**

- Записує весь звук системи або лише вибрані програми.
- Може зберігати мікрофон на окремій доріжці. Тоді свій голос легко прибрати, а звук гри лишити.
- Має режим «Натисни і говори» та шумозаглушення RNNoise.

**Під час гри**

- Оверлей показує поверх гри панель із плитками: запис, збереження повтору, знімок екрана, вибір мікрофона та джерела запису. За замовчуванням він вимкнений. Поверх ігор в ексклюзивному повноекранному режимі він не показується.
- У відео можна додати вебкамеру й натиснуті клавіші. Статистику продуктивності бачите лише ви.

**Після гри**

- Бібліотека впорядковує кліпи за грою та датою.
- У редакторі можна обрізати й об’єднати кліпи, змінити швидкість, додати текст і кадрувати до 9:16. Результат зберігається як відео або GIF.
- Кліпи лежать у теці на вашому комп’ютері, акаунт не потрібен. За бажанням можна під’єднати власний Google Drive і завантажувати туди вибрані кліпи.

Є світла й темна теми, а до 10 січня 2027 року включно ще й зимова. Можна [зробити власну тему](lag-rs/docs/themes/API.md). Інтерфейс перекладено 17 мовами.

### Linux (бета)

У Lag для Linux ті самі бібліотека, програвач, редактор і налаштування. **Це бета-версія:** її перевірено на невеликій кількості комп’ютерів, і поки невідомо, наскільки стабільно вона працює на інших. Якщо щось зламалося, напишіть, будь ласка, в [Issues](https://github.com/shkbb/Lag/issues).

Пакети для x86-64 лежать на [сторінці випуску](https://github.com/shkbb/Lag/releases/latest):

| Система | Пакет | Як встановити |
| --- | --- | --- |
| Debian 13, Ubuntu 24.04 або новіша | `lag_…_amd64.deb` | `sudo apt install ./lag_…_amd64.deb` |
| Fedora | `lag-….x86_64.rpm` | `sudo dnf install ./lag-….x86_64.rpm` |
| Arch | `lag-…-x86_64.pkg.tar.zst` | `sudo pacman -U lag-…-x86_64.pkg.tar.zst` |
| Будь-яка система з Flatpak | `lag-…-x86_64.flatpak` | `flatpak install ./lag-…-x86_64.flatpak` |
| Інші | `lag-…-linux-x86_64.tar.zst` | розпакувати |

Lag працює в KDE, GNOME, Sway та X11 і кодує через VAAPI, NVENC або на процесорі. Відмінності від Windows:

- Записи мають звичайні кольори, без HDR.
- Версія Flatpak не бачить, яка гра запущена, тому записує екран.
- Автоматичних оновлень поки немає.

### Lag CLI (бета)

Lag CLI — це Lag у терміналі для Windows і Linux. Запис, бібліотека й налаштування ті самі. **Це теж бета-версія.**

```bash
lag-cli                          # відкрити інтерфейс
lag-cli daemon                   # записувати без інтерфейсу; гарячі клавіші працюють
lag-cli save                     # зберегти повтор у запущеному Lag
lag-cli trim clip.mp4 0:10-0:45  # обрізати без перекодування
lag-cli config                   # список налаштувань; "config НАЗВА ЗНАЧЕННЯ" змінює одне
lag-cli help                     # решта команд
```

Для Windows завантажте `lag-cli-win-x64.zip`, для Linux візьміть пакет, у назві якого є `lag-cli`. Є кілька тем, і [можна зробити власну](lag-rs/docs/themes/CLI.md).

### Статистика й телеметрія

**Статистика використання** призначена для вас: збережені повтори, час запису, найдовший повтор, гра, яку ви записували найчастіше. Вона зберігається лише на вашому комп’ютері.

**Анонімна телеметрія** показує розробнику, скільки людей користується Lag. Кожна подія надсилається один раз: перше використання (Windows або Linux, віконна або термінальна версія) та 10, 100, 1000 і 10 000 збережених повторів. Імена, ідентифікатори, ігри, кліпи, налаштування й дані про обладнання не збираються.

Вимкнути телеметрію можна в розділі **Налаштування → Загальні** або командою `lag-cli config telemetry off`. Перші десять хвилин після запуску Lag нічого не надсилає, тож її можна вимкнути ще до першого надсилання. Подробиці в [політиці конфіденційності](PRIVACY.md).

### Збірка з коду

Програма лежить у `lag-rs/`, це Cargo workspace:

| Крейт | Що всередині |
|---|---|
| `lag-app` | Інтерфейс на Slint: вікно, трей, оверлей, бібліотека, програвач, редактор |
| `lag-cli` | Lag у терміналі |
| `lag-service` | Спільне для обох: запис, гарячі клавіші, бібліотека, хмари, статистика |
| `lag-capture` | Захоплення екрана, кодування, буфер повтору |
| `lag-audio` | Захоплення звуку, змішування, RNNoise |
| `lag-player` | Програвач на libmpv |
| `lag-core` | Налаштування, пресети, мови |
| `lag-ffi` | Прив’язки до FFmpeg 7.1 і libmpv |

У `InstantReplay/` лежить стара C#-версія 1.x. Її залишено для довідки, і збірка досі бере звідти файли: FFmpeg (`InstantReplay/ffmpeg/`), модель RNNoise (`InstantReplay/rnnoise/`), звуки й іконку.

Потрібно:

- Windows 10 1903 або новіша, x64.
- [Rust](https://rustup.rs/). `lag-rs/rust-toolchain.toml` вибирає `stable-x86_64-pc-windows-gnu`, rustup поставить його під час першої збірки.
- [WinLibs](https://winlibs.com/) (MinGW-w64, UCRT) заради його `dlltool`. З `dlltool` від llvm-mingw програма падає на старті через зламані таблиці імпорту, тому вкажіть потрібний явно: `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS=-C dlltool=<WinLibs>/mingw64/bin/dlltool.exe`.
- Збірка libmpv для розробки, наприклад `mpv-dev-x86_64` з [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases). Покладіть `libmpv-2.dll`, `libmpv.dll.a` і `include/` у `lag-rs/vendor/mpv/` або вкажіть цю теку в `LAG_MPV_DIR`.

FFmpeg і модель RNNoise вже є в репозиторії. Інший FFmpeg 7.1 можна підставити через `LAG_FFMPEG_DIR`.

```bash
git clone https://github.com/shkbb/Lag.git
cd Lag/lag-rs
cargo build --locked --release -p lag-app -p lag-update -p lag-cli
```

Програма з’явиться в `lag-rs/target/release/Lag.exe`. Скрипт збірки кладе поруч DLL FFmpeg і libmpv, а також `ffmpeg/` і `rnnoise/`, тож запускати можна звідти.

Щоб зробити інсталятор і ZIP-архіви, встановіть [Inno Setup 6](https://jrsoftware.org/isinfo.php) і запустіть у `lag-rs/`:

```powershell
powershell -ExecutionPolicy Bypass -File .\tools\package.ps1 -Version 3.0.0 -Installer -Portable -Cli
```

Файли з’являться в `installer/Output/`. Збірку для Linux описано в [docs/LINUX.md](lag-rs/docs/LINUX.md).

## License / Ліцензія

[GNU General Public License v3.0](LICENSE)
