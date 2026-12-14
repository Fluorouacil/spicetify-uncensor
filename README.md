<p align="center">
  <img src="assets/icon.png" width="128" alt="spicetify-uncensor" />
</p>

<h1 align="center">spicetify-uncensor</h1>

[![CI](https://github.com/Fluorouacil/spicetify-uncensor/actions/workflows/ci.yml/badge.svg)](https://github.com/Fluorouacil/spicetify-uncensor/actions/workflows/ci.yml)
[![Release](https://github.com/Fluorouacil/spicetify-uncensor/actions/workflows/release.yml/badge.svg)](https://github.com/Fluorouacil/spicetify-uncensor/actions/workflows/release.yml)
[![GitHub Release](https://img.shields.io/github/v/release/Fluorouacil/spicetify-uncensor?include_prereleases&label=Download)](https://github.com/Fluorouacil/spicetify-uncensor/releases/latest)
[![Rust](https://img.shields.io/badge/backend-Rust%20%2F%20Axum-orange?logo=rust)](backend/)
[![TypeScript](https://img.shields.io/badge/extension-TypeScript%20%2B%20hls.js-blue?logo=typescript)](extension/)
[![Spicetify](https://img.shields.io/badge/Spicetify-v2%2B-1DB954?logo=spotify)](https://spicetify.app/)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS-lightgrey)](#установка-из-готового-релиза-рекомендуется)
[![License: MIT](https://img.shields.io/badge/License-MIT-brightgreen.svg)](LICENSE)

Плагин для **Spicetify** с лёгким локальным **Rust-бэкендом**, который на лету определяет зацензуренные треки в Spotify и бесшовно подменяет аудиопоток оригинальной версией с **SoundCloud** — без скачивания файлов на диск, без «плавающей» громкости и с точной синхронизацией ползунка громкости и перемотки.

---

## Возможности

- **Автоматическое определение цензуры** — загружает и кэширует базу треков из [FckCensorData](https://github.com/Hazzz895/FckCensorData) (фоновое обновление каждые 12 часов) плюс поддерживает собственный постоянный список треков (`custom_tracks.json`).
- **Стриминг в реальном времени без скачивания** — воспроизведение через `hls.js` (MSE) и локальный HTTP/HLS-прокси в RAM (`32 MiB` кольцевой кэш сегментов): перемотка назад работает мгновенно, без повторной загрузки и без ожидания переиндексации *Local Files*.
- **Умный поиск только по SoundCloud + обход DRM**:
  - отфильтровывает шифрованные DRM-транскодинги (`cbc-encrypted-hls`, `ctr-encrypted-hls`);
  - в основном запросе перебирает все воспроизводимые точные совпадения, а затем перезаливы с пометками `uncensored`, `без цензуры`, `оригинал`, `original`, `explicit`, `перезалив`, `reupload` и т. д.;
  - при необходимости запускает параллельный доп. поиск (`"uncensored"` и `"без цензуры"`), жёстко отсекая `Speed Up`, `Slowed`, `Reverb`, `Remix`, `Cover`, `Instrumental`, `Clean` и др.
- **Плавный старт и предзагрузка очереди** — удерживает старт Spotify до ~1.8 с для бесшовной подмены с нулевой секунды и заранее резолвит следующий трек из очереди (`Spicetify.Queue`).
- **Точная громкость без динамического компрессора**:
  - воспроизводит точную логарифмическую кривую громкости Spotify (**−60 dB**: `10^(-3 * (1 - v))`);
  - читает в реальном времени настройки нормализации из Spotify `SettingsAPI` (`Quiet −23 LUFS`, `Normal −14 LUFS`, `Loud −11 LUFS` или выкл.);
  - замеряет реальную интегральную громкость трека (выборка HLS-сегментов в памяти через `ffmpeg ebur128`) и применяет **один постоянный ReplayGain-коэффициент на весь трек** — громкость не «плавает» и совпадает со Spotify.
- **Синхронизация интерфейса плеера** — пока звучит подмена, громкость Spotify глушится программно, а ползунок громкости, колесо мыши, перетаскивание и иконка Mute в UI управляют громкостью подменённого потока.
- **Контекстное меню трека** — два пункта в меню любого трека:
  - `Заменить на оригинал (Uncensor)` — разовая подмена трека без проверки по базе цензуры;
  - `Всегда заменять на оригинал (Uncensor)` — добавление/удаление трека в постоянный список.
- **Минимальный вес и автозапуск** — бинарник собирается в release с `opt-level = "z"`, `lto = true`, `strip = true`, `panic = "abort"` и автоматически прописывается в автозагрузку ОС.

---

## Как это работает

```mermaid
flowchart LR
    SP["Spotify + Spicetify (uncensor.js)"] -->|"1. POST /check"| BE["Rust Backend (127.0.0.1:18492)"]
    BE -->|"База FckCensorData + custom_tracks.json"| BE
    SP -->|"2. POST /resolve"| SC["SoundCloud API v2"]
    SC -->|"Фильтр DRM + каскад точных и uncensored перезаливов"| BE
    BE -->|"3. Предзагрузка сегментов (RAM 32 MiB) + ebur128 LUFS"| HLS["HLS / Range Proxy (/hls/*, /proxy)"]
    HLS -->|"4. Поток + статический ReplayGain"| AUDIO["HTML5 Audio + hls.js (-60 dB кривая Spotify)"]
```

1. **Проверка трека (`songchange`)**: при переключении трека расширение отправляет `{ artist, title }` на `POST /check`. Если трек есть в базе FckCensorData или пользовательском списке, включается подмена.
2. **Бесшовный старт и резолв**: если трек не был предзагружен заранее через очередь, расширение ненадолго ставит Spotify на паузу в `0:00` (до `1.8 s`) и вызывает `POST /resolve`.
3. **Прямой SoundCloud API v2**: бэкенд держит актуальный `client_id` / `app_version` (прогревается при старте), ищет треки напрямую через `api-v2.soundcloud.com`, отбрасывает DRM-форматы и выбирает самый популярный подходящий оригинал или перезалив без цензуры.
4. **HLS-прокси и замер громкости**:
   - для HLS-потоков бэкенд переписывает `.m3u8` на локальный `/hls/seg/{id}`, кеширует сегменты в оперативной памяти (`32 MiB` FIFO) и заранее подгружает `init.mp4` и первый медиасегмент;
   - параллельно `LoudnessAnalyzer` пропускает `init.mp4` и 3 равномерно выбранных сегмента (`25%`, `50%`, `75%`) через `ffmpeg -af ebur128`, кеширует LUFS трека и передаёт его расширению.
5. **Воспроизведение и синхронизация**: громкость Spotify выставляется в `0`, `AudioEngine` применяет формулу `-60 dB` + `(targetLufs - trackLufs)` поверх `HTMLAudioElement` (`hls.js`), а `UncensorPlayer` синхронизирует Play/Pause, перемотку и полосу громкости в интерфейсе. При переключении обратно на незацензуренный трек громкость Spotify автоматически восстанавливается.

---

## Установка из готового релиза (рекомендуется)

Готовые сборки автоматически собираются и проверяются автотестами в GitHub Actions для **Windows**, **Linux** и **macOS** — **устанавливать Rust и Node.js не нужно**. Достаточно иметь установленный **Spotify** и **[Spicetify](https://spicetify.app/)**.

👉 **[Скачать последний релиз на GitHub Releases](https://github.com/Fluorouacil/spicetify-uncensor/releases/latest)**

### Windows (графический установщик `.exe` — самый простой способ)

1. Скачайте **`SpicetifyUncensor-Setup-windows-x64.exe`** со страницы [Releases](https://github.com/Fluorouacil/spicetify-uncensor/releases/latest).
2. Запустите установщик — на шаге задач выберите, нужен ли автозапуск (**«Запускать бэкенд автоматически при входе в Windows»**, можно снять галочку, если хотите запускать вручную через ярлык).
3. Мастер сам установит бэкенд с иконкой, при отсутствии скачает портативные `ffmpeg` / `yt-dlp`, подключит расширение в Spicetify и запустит сервер.
4. Перезапустите Spotify.

> Удалить программу позже можно стандартно через **Параметры Windows → Приложения → Установленные приложения** (установщик сам аккуратно удалит расширение из Spicetify, автозапуск и ярлык).

### Windows (портативный архив `.zip`)

1. Скачайте и распакуйте **`spicetify-uncensor-windows-x64.zip`**.
2. Откройте PowerShell в распакованной папке и выполните:
   ```powershell
   # С вопросом об автозапуске:
   powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1

   # Сразу без автозапуска:
   powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1 -NoAutostart
   ```

### Linux (`x64`)

1. Скачайте и распакуйте **`spicetify-uncensor-linux-x64.tar.gz`**:
   ```bash
   tar -xzf spicetify-uncensor-linux-x64.tar.gz && cd spicetify-uncensor
   chmod +x ./scripts/install.sh
   ./scripts/install.sh              # спросит про автозапуск (systemd --user)
   # или сразу без автозапуска:
   ./scripts/install.sh --no-autostart
   ```

### macOS (`Apple Silicon arm64` / `Intel x64`)

1. Скачайте **`spicetify-uncensor-macos-arm64.tar.gz`** (M1/M2/M3/M4) или **`spicetify-uncensor-macos-x64.tar.gz`** (Intel):
   ```bash
   tar -xzf spicetify-uncensor-macos-*.tar.gz && cd spicetify-uncensor
   chmod +x ./scripts/install.sh
   ./scripts/install.sh              # спросит про автозапуск (LaunchAgent)
   # или сразу без автозапуска:
   ./scripts/install.sh --no-autostart
   ```

---

## Быстрая установка из исходников

### Предварительные требования (только для сборки из кода)

- Установленный **Spotify** и **[Spicetify](https://spicetify.app/)** (`spicetify` в `PATH`).
- **Rust (`cargo`)** и **Node.js (`npm`)**.
- `ffmpeg` и `yt-dlp` — установщик проверит их наличие в системе и при отсутствии **сам скачает портативные версии** рядом с бэкендом (`yt-dlp` нужен для опционального эндпоинта `/download`, `ffmpeg` — для замера LUFS).

### Windows (PowerShell)

```powershell
# Стандартная установка (спросит, добавлять ли в автозапуск)
powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1

# Установка без добавления в автозапуск
powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1 -NoAutostart
```

**Управление автозапуском и удалением (Windows):**

```powershell
.\scripts\install.ps1 -DisableAutostart   # Отключить автозапуск (без удаления бэкенда)
.\scripts\install.ps1 -EnableAutostart    # Включить автозапуск и запустить бэкенд
.\scripts\install.ps1 -Uninstall          # Полное удаление плагина, ярлыка и автозапуска
```

> Скрипт сам определяет запуск от имени администратора (передаёт `--bypass-admin`), встраивает иконку и метаданные в `spicetify-uncensor.exe`, собирает и применяет расширение, создаёт ярлык **Spicetify Uncensor** в меню «Пуск» и прописывает прямой тихий автозапуск без окна консоли в `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` — после этого его можно включать и отключать даже напрямую через **Диспетчер задач → Автозагрузка** или **Параметры Windows → Приложения → Автозагрузка**.

### Linux / macOS

```bash
chmod +x ./scripts/install.sh && ./scripts/install.sh
```

Доступные флаги:
- `./scripts/install.sh --no-autostart` — установить без включения автозапуска
- `./scripts/install.sh --disable-autostart` — отключить автозапуск (`systemctl --user disable` / удаление `LaunchAgent`)
- `./scripts/install.sh --enable-autostart` — включить автозапуск обратно
- `./scripts/install.sh --uninstall` — полностью удалить бэкенд, сервис и расширение Spicetify

> На Linux автозапуск работает через `systemd --user` (`spicetify-uncensor.service`), на macOS — через `LaunchAgent` (`~/Library/LaunchAgents/com.spicetify.uncensor.plist`).

*(Опционально)* Если планируете пользоваться эндпоинтом `/download` для сохранения файлов на диск, добавьте в **Spotify → Настройки → Локальные файлы** папку:
- **Windows:** `%USERPROFILE%\Music\SpotifyUncensored`
- **Linux / macOS:** `~/Music/SpotifyUncensored`

После завершения установки **полностью перезапустите клиент Spotify**.

---

## Использование

- **Автоматически:** просто включайте музыку в Spotify — треки из базы FckCensorData будут подменяться автоматически.
- **Разовая подмена (ПКМ по треку → `Заменить на оригинал (Uncensor)`):** запускает поиск оригинала/перезалива на SoundCloud для любого выбранного трека, даже если его нет в базе.
- **Постоянный список (ПКМ по треку → `Всегда заменять на оригинал (Uncensor)`):** добавляет или удаляет трек в `custom_tracks.json` для автоматической подмены в будущем.
- **Тонкая подстройка громкости (опционально):** в DevTools Spotify можно задать индивидуальный сдвиг в дБ (`-12`…`+12`) через `localStorage`:
  ```js
  localStorage.setItem("spicetify-uncensor:gain-offset-db", "-1.5");
  ```

---

## Конфигурация

Бэкенд читает необязательный `config.json` рядом с исполняемым файлом и переменные окружения (приоритет у переменных окружения):

| Переменная окружения | Ключ `config.json` | По умолчанию | Описание |
| --- | --- | --- | --- |
| — | `host` | `127.0.0.1` | Адрес прослушивания HTTP-сервера |
| `UNCENSOR_PORT` | `port` | `18492` | Порт локального бэкенда |
| `UNCENSOR_OUTPUT_DIR` | `output_dir` | `~/Music/SpotifyUncensored` | Папка для сохранения треков через `/download` |
| `UNCENSOR_YTDLP_PATH` | `yt_dlp_path` | `yt-dlp` (или рядом с exe) | Путь к бинарнику `yt-dlp` |
| `UNCENSOR_FFMPEG_PATH` | `ffmpeg_path` | `ffmpeg` (или рядом с exe) | Путь к бинарнику `ffmpeg` |
| `UNCENSOR_AUDIO_FORMAT` | `audio_format` | `mp3` | Формат скачивания (`mp3` или `m4a`) |
| `UNCENSOR_DATA_URL` | `data_url` | URL `FckCensorData/README.md` | Источник таблицы зацензуренных треков |
| — | `refresh_interval_secs` | `43200` (12 ч) | Интервал фонового обновления базы |
| `UNCENSOR_TARGET_LUFS` | `target_lufs` | `-14.0` | Целевой LUFS для `/live` и `/download` |
| `UNCENSOR_CUSTOM_LIST_PATH` | `custom_list_path` | `custom_tracks.json` рядом с exe | Путь к пользовательскому списку треков |

---

## HTTP API бэкенда

| Метод и путь | Назначение |
| --- | --- |
| `GET /health` | Статус сервера и количество загруженных треков из базы |
| `POST /check` | Проверка `{ artist, title }` → `{ is_censored, is_custom, yandex_id, local_file_exists }` |
| `GET /custom`, `POST /custom`, `DELETE /custom` | Просмотр, добавление и удаление треков из постоянного списка |
| `POST /resolve` | Поиск воспроизводимого SoundCloud-потока + запуск предзагрузки и замера LUFS (`loudness_lufs`) |
| `GET /loudness` | Замер integrated LUFS HLS-стрима или локального файла (`?local=true`) через `ffmpeg ebur128` |
| `GET /hls/manifest`, `GET /hls/seg/{id}` | Проксирование `.m3u8` и кешируемых в RAM аудиосегментов |
| `GET /proxy` | Проксирование progressive-потоков с поддержкой `Range`-запросов |
| `GET /live` | Fallback-транскодирование в MP3 через `ffmpeg` с `loudnorm` (если `hls.js` недоступен) |
| `POST /download`, `GET /stream` | Скачивание трека в `output_dir` с ID3-тегами (`lofty`) и отдача локального файла с `Range` |

---

## Структура проекта

```text
SpicetifyUncensor/
├── .github/
│   └── workflows/
│       ├── ci.yml            # Проверки cargo check/test + tsc/esbuild на PR и main
│       └── release.yml       # Автосборка релизов (Windows EXE/ZIP, Linux, macOS)
├── assets/
│   ├── icon.png              # Иконка приложения (256x256, прозрачный squircle)
│   └── icon.ico              # Мультиразмерная иконка для Windows exe (16..256)
├── backend/
│   ├── build.rs              # Встраивание icon.ico и метаданных в Windows-бинарник
│   ├── Cargo.toml            # Профиль release (opt-level="z", LTO, strip)
│   └── src/
│       ├── main.rs           # Запуск Axum-сервера, CORS и Private-Network-заголовок
│       ├── config.rs         # Загрузка env и config.json
│       ├── database.rs       # Парсинг таблицы FckCensorData и фоновое обновление
│       ├── custom_list.rs    # Персистентный список пользовательских треков
│       ├── matcher.rs        # Нормализация строк, точный и uncensored-матчинг
│       ├── soundcloud.rs     # Прямой SoundCloud API v2 клиент и анти-DRM фильтр
│       ├── hls_proxy.rs      # HLS-прокси и 32 MiB RAM-кэш сегментов
│       ├── loudness.rs       # Выборочный анализ громкости (ffmpeg ebur128)
│       ├── streamer.rs       # Кеш резолвов и резервный /live ffmpeg-поток
│       ├── downloader.rs     # Скачивание через yt-dlp + прописывание тегов (lofty)
│       └── routes.rs         # HTTP-эндпоинты API
├── extension/
│   ├── package.json          # Скрипты сборки (esbuild, typescript, hls.js)
│   ├── tsconfig.json
│   └── src/
│       ├── app.tsx           # Точка входа, проверка /health, регистрация меню
│       ├── api.ts            # Типизированный HTTP-клиент к локальному бэкенду
│       ├── audioEngine.ts    # -60 dB кривая Spotify + статический ReplayGain
│       ├── player.ts         # Перехват Spicetify.Player, hls.js, hold и UI громкости
│       ├── contextMenu.ts    # Пункты контекстного меню треков
│       └── types.d.ts        # Объявления типов Spicetify API
├── scripts/
│   ├── install.ps1           # Установщик для Windows (с поддержкой пребилдов и автозапуска)
│   ├── install.sh            # Установщик для Linux / macOS
│   └── installer.iss         # Сценарий графического установщика Windows (Inno Setup)
├── LICENSE                   # Лицензия MIT
└── README.md
```

---

## Ручная сборка и тесты

### Бэкенд

```bash
cd backend
cargo test
cargo build --release
```

Готовый бинарник: `backend/target/release/spicetify-uncensor` (или `.exe` на Windows).

### Расширение Spicetify

```bash
cd extension
npm install
npm run typecheck
npm run build
```

Собранный файл `extension/dist/uncensor.js` скопируйте в папку `Extensions` Spicetify и активируйте:

```bash
spicetify config extensions uncensor.js
spicetify apply
```

---

## Ограничения

- Источником замены выступает **только SoundCloud** (без fallback на YouTube).
- Если правообладатель защитил трек на SoundCloud DRM-шифрованием (`cbc-encrypted-hls` / `ctr-encrypted-hls`), а перезаливов без DRM и без изменений скорости/тональности (`Speed Up`, `Slowed`, `Remix`, `Cover`) на SoundCloud нет, подмена не выполнится и воспроизведение останется на стороне Spotify.

---

## Лицензия

Проект распространяется под открытой лицензией **[MIT](LICENSE)** — код можно свободно использовать, изменять, распространять и включать в любые проекты (в том числе коммерческие) при сохранении уведомления о лицензии.
