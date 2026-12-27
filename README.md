<p align="center">
  <img src="assets/icon.png" width="128" alt="Spicetify Uncensor — плагин для прослушивания треков без цензуры в Spotify через SoundCloud" />
</p>

<h1 align="center">spicetify-uncensor</h1>

<p align="center"><strong>Убрать цензуру в Spotify на лету · Live uncensored Spotify tracks via SoundCloud</strong></p>

<p align="center">
  <a href="#возможности">Возможности</a> ·
  <a href="#как-это-работает">Как это работает</a> ·
  <a href="#установка-из-готового-релиза-рекомендуется">Установка</a> ·
  <a href="#использование">Использование</a> ·
  <a href="#частые-вопросы-faq">FAQ</a> ·
  <a href="#english-overview">English</a>
</p>

[![Website](https://img.shields.io/badge/Website-GitHub%20Pages-1DB954?logo=githubpages)](https://fluorouacil.github.io/spicetify-uncensor/)
[![CI](https://github.com/Fluorouacil/spicetify-uncensor/actions/workflows/ci.yml/badge.svg)](https://github.com/Fluorouacil/spicetify-uncensor/actions/workflows/ci.yml)
[![Release](https://github.com/Fluorouacil/spicetify-uncensor/actions/workflows/release.yml/badge.svg)](https://github.com/Fluorouacil/spicetify-uncensor/actions/workflows/release.yml)
[![GitHub Release](https://img.shields.io/github/v/release/Fluorouacil/spicetify-uncensor?include_prereleases&label=Download)](https://github.com/Fluorouacil/spicetify-uncensor/releases/latest)
[![Rust](https://img.shields.io/badge/backend-Rust%20%2F%20Axum-orange?logo=rust)](backend/)
[![TypeScript](https://img.shields.io/badge/extension-TypeScript%20%2B%20MSE-blue?logo=typescript)](extension/)
[![Spicetify](https://img.shields.io/badge/Spicetify-v2%2B-1DB954?logo=spotify)](https://spicetify.app/)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey)](#установка-из-готового-релиза-рекомендуется)
[![License: MIT](https://img.shields.io/badge/License-MIT-brightgreen.svg)](LICENSE)

Плагин для **Spicetify** с лёгким локальным **Rust-бэкендом** для Windows и Linux, который позволяет **убрать цензуру в Spotify** на лету: автоматически определяет зацензуренные треки и бесшовно включает оригинальные версии с **SoundCloud** без скачивания файлов на диск — с умным LRU-кэшем в RAM и на диске, точной нормализацией громкости, кроссфейдом и удобным интерфейсом прямо внутри клиента Spotify.

> 🌐 **[Страница проекта и документация → fluorouacil.github.io/spicetify-uncensor](https://fluorouacil.github.io/spicetify-uncensor/)**

---

## Возможности

- **Автоматическое определение цензуры и офлайн-кэш базы** — загружает и кэширует базу треков из [FckCensorData](https://github.com/Hazzz895/FckCensorData) с `ETag`-проверкой и сохранением на диск (`fckcensor_cache.html`), индексирует треки за `O(1)` по названию, а также поддерживает постоянные списки (`custom_tracks.json`), **исключения** (`excluded_tracks.json`) и **ручные привязки URL** (`track_overrides.json`).
- **Стриминг в реальном времени + RAM и диск-LRU кэш** — воспроизведение через нативный **MediaSource (`audio/mpeg`)** с предбуферизацией в RAM (`128 MiB` LRU) и опциональным персистентным дисковым кэшем (`512 MiB` LRU по умолчанию): перемотка и повторное прослушивание после перезапуска ПК срабатывают мгновенно с нулевой задержкой и поддержкой `HTTP 206 Range`.
- **Умный поиск по SoundCloud с фильтром длительности, транслитом и обходом DRM**:
  - отфильтровывает шифрованные DRM-транскодинги (`cbc-encrypted-hls`, `ctr-encrypted-hls`);
  - сверяет длительность кандидатов со Spotify (`duration_ms`), отсекая 30-секундные сниппеты и обрезанные перезаливы;
  - поддерживает фонетическую транслитерацию кириллица ↔ латиница (`тёмный принц` ↔ `temnyy prints`);
  - каскадно перебирает точные совпадения и перезаливы с пометками `uncensored`, `без цензуры`, `оригинал`, `original`, `explicit`, `reupload` и др., жёстко отсекая `Speed Up`, `Slowed`, `Reverb`, `Remix`, `Cover`, `Instrumental`, `Clean`.
- **Интерфейс внутри Spotify**:
  - **Индикатор `UNCENSORED` в плеере** — показывает статус подмены, найденный трек на SoundCloud и измеренный LUFS; клик мгновенно переключает **Оригинал ↔ Spotify (A/B)**;
  - **Метки `[U]` в плейлистах** — через пакетный `POST /check/batch` подсвечивают треки, которые будут заменены;
  - **Окно настроек** (кнопка в верхней панели или контекстное меню) — глобальный тумблер, слайдер сдвига громкости (`-12`…`+12 dB`), адрес бэкенда, управление всеми списками с поиском, статистика кэша и просмотр логов;
  - **Выбор версии на SoundCloud** — поиск топ-кандидатов с **предпрослушиванием прямо в окне** и возможностью привязать свою ссылку `soundcloud.com/...`.
- **Плавный старт, очередь, кроссфейд и Spotify Connect**:
  - предзагрузка следующего трека очереди и прогрев последующих треков;
  - поддержка **Crossfade** и **Gapless** из настроек Spotify (`SettingsAPI`) через дуал-дек движок;
  - автоматическая пауза подмены при воспроизведении на удалённом устройстве через **Spotify Connect** (`ConnectAPI`).
- **Точная громкость с бустом через Web Audio**:
  - воспроизводит точную логарифмическую кривую громкости Spotify (**−60 dB**: `10^(-3 * (1 - v))`);
  - читает настройки нормализации Spotify (`Quiet −23 LUFS`, `Normal −14 LUFS`, `Loud −11 LUFS` или выкл.);
  - замеряет реальную интегральную громкость треков (и HLS, и progressive MP3, и кэш) через `ffmpeg ebur128` и применяет постоянный статический коэффициент через Web Audio `GainNode` + защитный лимитер `DynamicsCompressorNode`, позволяя честно усиливать даже тихие треки выше `1.0` без клиппинга.
- **Системный трей (Windows), ротация логов и автопроверка обновлений** — бинарник на Windows работает без консольного окна, пишет ротируемый лог (`uncensor.log` до `2 MiB`), добавляет иконку в системный трей (обновление базы, очистка кэша, открытие логов/папки, выход) и проверяет свежие релизы на GitHub.

---

## Как это работает

```mermaid
flowchart LR
    SP["Spotify + Spicetify (uncensor.js)"] -->|"1. POST /check & /check/batch"| BE["Rust Backend (127.0.0.1:18492)"]
    BE -->|"FckCensorData (O(1) + disk) + custom / excluded / overrides"| BE
    SP -->|"2. POST /resolve (с duration_ms)"| SC["SoundCloud API v2"]
    SC -->|"Фильтр DRM, длительность, транслит"| BE
    BE -->|"3. TrackCache (RAM 128 MiB + Disk 512 MiB) + ebur128 LUFS"| CACHE["/audio (206 Range / stream)"]
    CACHE -->|"4. MSE / HTML5 Audio + Web Audio GainNode (-60 dB)"| AUDIO["Воспроизведение в Spotify + Crossfade"]
```

1. **Проверка трека (`songchange`)**: при переключении трека (если воспроизведение идёт локально на этом ПК) расширение отправляет `{ artist, title }` на `POST /check`. Если трек в базе FckCensorData или `custom_tracks.json` и не находится в `excluded_tracks.json`, включается подмена.
2. **Бесшовный старт и резолв**: если трек не был предзагружен заранее через очередь, расширение ненадолго удерживает старт Spotify (до `1.8 s`) и вызывает `POST /resolve` с `duration_ms` из Spotify. Если для трека задана привязка в `track_overrides.json`, используется именно она.
3. **Прямой SoundCloud API v2**: бэкенд держит актуальный `client_id` / `app_version`, ищет треки через `api-v2.soundcloud.com`, отбрасывает DRM и неподходящие по длительности/варианту записи, и выбирает лучший оригинал или перезалив без цензуры.
4. **Кэш, транскодирование и замер громкости**:
   - `TrackCache` сохраняет аудиопоток в RAM (`128 MiB` LRU) и на диск (`512 MiB` LRU), при необходимости транскодируя AAC fMP4 HLS в seekable MP3 192 kbps через `ffmpeg`;
   - `LoudnessAnalyzer` замеряет интегральный LUFS (по HLS-сегментам или буферизованным байтам через `ffmpeg ebur128`) и кэширует значение вместе с треком на диске.
5. **Воспроизведение и синхронизация**: громкость Spotify глушится, `AudioEngine` применяет `-60 dB` кривую Spotify + статический ReplayGain + пользовательский сдвиг (через Web Audio `GainNode` с лимитером), а `UncensorPlayer` синхронизирует Play/Pause, перемотку, Crossfade/Gapless и UI полосы громкости.

---

## Установка из готового релиза (рекомендуется)

Готовые сборки автоматически собираются и проверяются автотестами в GitHub Actions для **Windows** и **Linux** — **устанавливать Rust и Node.js не нужно**. Достаточно иметь установленный **Spotify** и **[Spicetify](https://spicetify.app/)**.

👉 **[Скачать последний релиз на GitHub Releases](https://github.com/Fluorouacil/spicetify-uncensor/releases/latest)**

### Windows (графический установщик `.exe` — самый простой способ)

1. Скачайте **`SpicetifyUncensor-Setup-windows-x64.exe`** со страницы [Releases](https://github.com/Fluorouacil/spicetify-uncensor/releases/latest).
2. Запустите установщик — на шаге задач выберите, нужен ли автозапуск (**«Запускать бэкенд автоматически при входе в Windows»**).
3. Мастер проверит наличие **Spicetify** (если не установлен — покажет ошибку), установит бэкенд с иконкой, при отсутствии сам скачает и настроит `ffmpeg` и Visual C++ Runtime, подключит расширение в Spicetify и запустит сервер.
4. Перезапустите Spotify.

> Повторный запуск установщика (`.exe`, `install.ps1` или `install.sh`) автоматически определяет уже установленную копию и **обновляет её на месте** — заменяет бинарник бэкенда и расширение Spicetify, сохраняя настройки, списки треков, ручные привязки, режим автозапуска и кэш аудио.
>
> Удалить программу позже можно через **Параметры Windows → Приложения → Установленные приложения** (установщик удалит расширение из Spicetify, кэш, автозапуск и ярлык).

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

---

## Быстрая установка из исходников

### Предварительные требования (только для сборки из кода)

- Установленный **Spotify** и **[Spicetify](https://spicetify.app/)** (установщик проверит его наличие и выдаст ошибку, если Spicetify не установлен).
- **Rust (`cargo`)**, **Node.js (`npm`)** и **`ffmpeg`** — установщик проверит все зависимости и при отсутствии **сам установит недостающие** (включая портативный `ffmpeg` рядом с бэкендом, который нужен для замера LUFS, предпрослушивания, транскодирования AAC и `/download`).

### Windows (PowerShell)

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1
```

Доступные флаги: `-NoAutostart`, `-DisableAutostart`, `-EnableAutostart`, `-Uninstall`.

### Linux

```bash
chmod +x ./scripts/install.sh && ./scripts/install.sh
```

Доступные флаги: `--no-autostart`, `--disable-autostart`, `--enable-autostart`, `--uninstall`.

---

## Использование

- **Автоматически:** просто включайте музыку в Spotify — треки из базы FckCensorData будут подменяться автоматически.
- **Бейдж `UNCENSORED` в нижней панели:** клик мгновенно переключает воспроизведение между версией с SoundCloud и оригинальной версией Spotify (A/B тест).
- **Кнопка настроек в верхней панели (или ПКМ по треку → `Uncensor` → `Настройки Uncensor...`):**
  - включение/отключение плагина и меток `[U]` в плейлистах;
  - точная подстройка сдвига громкости (`-12`…`+12 dB`);
  - настройка и проверка **HTTP / HTTPS / SOCKS5 прокси** (`socks5://...`, `http://...`) прямо из интерфейса Spotify без перезапуска бэкенда;
  - просмотр и редактирование списков постоянной замены, исключений и привязок;
  - обновление базы, очистка RAM/диск-кэша и просмотр логов бэкенда.
- **Контекстное меню трека (`Uncensor ▸`):**
  - `Заменить сейчас (разово)` — подмена без внесения в список;
  - `Всегда заменять / убрать из списка` — управление `custom_tracks.json`;
  - `Не заменять (исключить / вернуть)` — управление `excluded_tracks.json`;
  - `Выбрать версию на SoundCloud...` — выбор из найденных кандидатов с предпрослушиванием или вставка своей ссылки SoundCloud;
  - `Скачать локально (/download)` — сохранение файла с тегами и обложкой в `Music/SpotifyUncensored`.

---

## Конфигурация

Бэкенд читает необязательный `config.json` рядом с исполняемым файлом и переменные окружения (приоритет у переменных окружения):

| Переменная окружения | Ключ `config.json` | По умолчанию | Описание |
| --- | --- | --- | --- |
| — | `host` | `127.0.0.1` | Адрес прослушивания HTTP-сервера |
| `UNCENSOR_PORT` | `port` | `18492` | Порт локального бэкенда |
| `UNCENSOR_OUTPUT_DIR` | `output_dir` | `~/Music/SpotifyUncensored` | Папка для сохранения треков через `/download` |
| `UNCENSOR_FFMPEG_PATH` | `ffmpeg_path` | `ffmpeg` (или рядом с exe) | Путь к бинарнику `ffmpeg` |
| `UNCENSOR_AUDIO_FORMAT` | `audio_format` | `mp3` | Формат скачивания (`mp3` или `m4a`) |
| `UNCENSOR_DATA_URL` | `data_url` | URL `FckCensorData/README.md` | Источник таблицы зацензуренных треков |
| — | `refresh_interval_secs` | `43200` (12 ч) | Интервал фонового обновления базы |
| `UNCENSOR_CUSTOM_LIST_PATH` | `custom_list_path` | `custom_tracks.json` рядом с exe | Путь к списку постоянной замены |
| `UNCENSOR_EXCLUDED_LIST_PATH` | `excluded_list_path` | `excluded_tracks.json` рядом с exe | Путь к списку исключений |
| `UNCENSOR_OVERRIDES_PATH` | `overrides_path` | `track_overrides.json` рядом с exe | Путь к привязкам URL SoundCloud |
| — | `db_cache_path` | `fckcensor_cache.html` рядом с exe | Локальный офлайн-кэш базы FckCensorData |
| `UNCENSOR_DISK_CACHE` | `disk_cache_enabled` | `true` | Включение персистентного дискового LRU-кэша |
| `UNCENSOR_DISK_CACHE_DIR` | `disk_cache_dir` | `cache` рядом с exe | Папка дискового кэша аудио |
| `UNCENSOR_DISK_CACHE_MAX_MB` | `disk_cache_max_mb` | `512` | Лимит дискового кэша в МБ (0 = выкл.) |
| `UNCENSOR_LOG_PATH` | `log_path` | `uncensor.log` рядом с exe | Путь к ротируемому файлу логов |
| `UNCENSOR_TRAY` | `tray_enabled` | `true` | Иконка в системном трее Windows |
| `UNCENSOR_PROXY` | `proxy` | нет | Исходящий HTTP / HTTPS / SOCKS5 прокси (`socks5://127.0.0.1:1080`, `http://user:pass@host:port`); переопределяется через UI в `proxy_settings.json` |

---

## HTTP API бэкенда

| Метод и путь | Назначение |
| --- | --- |
| `GET /health` | Статус, версия, размер базы FckCensorData, статистика RAM/диск-кэша и списков |
| `POST /check`, `POST /check/batch` | Проверка одного или пачки треков (до 200 шт.) с учётом базы, custom, excluded и overrides |
| `GET/POST/DELETE /custom` | Просмотр, добавление и удаление треков из постоянного списка |
| `GET/POST/DELETE /excluded` | Просмотр, добавление и удаление исключений |
| `GET/POST/DELETE /overrides` | Просмотр, установка и удаление ручных ссылок SoundCloud |
| `POST /resolve` | Поиск SoundCloud-потока с учётом `duration_ms` и привязок + запуск кэширования и замера LUFS |
| `POST /candidates`, `GET /candidates/preview` | Поиск топ-кандидатов на SoundCloud и 25-сек. аудио-предпрослушивание |
| `GET /audio`, `GET /audio/status` | Отдача аудиопотока из RAM/диск-кэша (стриминг или `HTTP 206 Range`) и статус буферизации |
| `GET /loudness` | Замер integrated LUFS HLS-стрима, кэшированных байтов или локального файла через `ffmpeg ebur128` |
| `GET /hls/manifest`, `GET /hls/seg/{id}` | Проксирование `.m3u8` и кешируемых в RAM аудиосегментов |
| `GET /proxy`, `GET /live` | Range-проксирование progressive-потоков и резервное транскодирование в MP3 |
| `POST /download`, `GET /stream` | Скачивание трека в `output_dir` с ID3-тегами (`lofty`) и отдача локального файла с `Range` |
| `POST /db/refresh`, `POST /cache/clear` | Принудительное обновление базы и полная очистка RAM/диск-кэша |
| `GET/POST /settings/proxy`, `POST /settings/proxy/test` | Получение, сохранение и проверка HTTP / HTTPS / SOCKS5 прокси на лету |
| `GET /logs`, `GET /update`, `POST /shutdown` | Хвост ротируемых логов, проверка обновлений на GitHub и корректное завершение сервера |

---

## Структура проекта

```text
SpicetifyUncensor/
├── .github/
│   └── workflows/
│       ├── ci.yml            # Проверки cargo check/test + tsc/esbuild на PR и main
│       └── release.yml       # Автосборка релизов (Windows EXE/ZIP, Linux tar.gz)
├── assets/
│   ├── icon.png              # Иконка приложения (256x256, прозрачный squircle)
│   └── icon.ico              # Мультиразмерная иконка для Windows exe (16..256)
├── backend/
│   ├── build.rs              # Встраивание icon.ico и метаданных в Windows-бинарник
│   ├── Cargo.toml            # Профиль release (opt-level="z", LTO, strip)
│   └── src/
│       ├── main.rs           # Запуск Axum-сервера, трея, CORS и Private-Network-заголовок
│       ├── config.rs         # Загрузка env и config.json
│       ├── logging.rs        # Ротируемый логгер (2 MiB) + чтение хвоста логов
│       ├── database.rs       # O(1) индекс FckCensorData, ETag и офлайн-кэш на диске
│       ├── custom_list.rs    # Персистентный список пользовательских треков
│       ├── overrides.rs      # Списки исключений и ручных SoundCloud-привязок
│       ├── proxy.rs          # Менеджер HTTP/SOCKS5 прокси (proxy_settings.json) и проверка связи
│       ├── matcher.rs        # Нормализация, фонетическая транслитерация и анти-вариант фильтр
│       ├── soundcloud.rs     # Прямой SoundCloud API v2 клиент, фильтр длительности и анти-DRM
│       ├── hls_proxy.rs      # HLS-прокси и 32 MiB RAM-кэш сегментов
│       ├── track_cache.rs    # RAM (128 MiB) + Disk (512 MiB) LRU-кэш и фоновый MP3-транскод
│       ├── loudness.rs       # Выборочный/байтовый анализ громкости (ffmpeg ebur128)
│       ├── streamer.rs       # Кеш резолвов, предпрослушивание и резервный /live поток
│       ├── downloader.rs     # Сохранение через Streamer/TrackCache + ffmpeg + теги (lofty)
│       ├── tray.rs           # Нативный системный трей Windows
│       └── routes.rs         # HTTP-эндпоинты API
├── extension/
│   ├── package.json          # Скрипты сборки (esbuild, typescript)
│   ├── tsconfig.json
│   └── src/
│       ├── app.tsx           # Точка входа, кнопка в Topbar, автопроверка обновлений
│       ├── api.ts            # Типизированный HTTP-клиент к локальному бэкенду
│       ├── audioEngine.ts    # -60 dB кривая Spotify + Web Audio GainNode/Limiter + ReplayGain
│       ├── player.ts         # Перехват Spicetify.Player, MSE, Crossfade, ConnectAPI и A/B
│       ├── contextMenu.ts    # Подменю Uncensor в контекстном меню треков
│       ├── types.d.ts        # Объявления типов Spicetify API
│       └── ui/
│           ├── styles.ts     # Стили UI и нативных <dialog> модалок
│           ├── badge.ts      # Бейдж UNCENSORED в плеере и метки [U] в плейлистах
│           └── modals.ts     # Окно настроек и выбор версии на SoundCloud
├── scripts/
│   ├── install.ps1           # Установщик для Windows (с поддержкой пребилдов и автозапуска)
│   ├── install.sh            # Установщик для Linux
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

## Частые вопросы (FAQ)

- **Как убрать цензуру в Spotify на Windows и Linux?**
  Установите Spotify и [Spicetify](https://spicetify.app/), скачайте готовый установщик `SpicetifyUncensor-Setup-windows-x64.exe` (для Windows) или `spicetify-uncensor-linux-x64.tar.gz` со страницы [Releases](https://github.com/Fluorouacil/spicetify-uncensor/releases/latest) и запустите установку. После перезапуска Spotify треки из базы FckCensorData будут автоматически подменяться оригиналами с SoundCloud.
- **Работает ли плагин через HTTP или SOCKS5 прокси без VPN на всю систему?**
  Да. В окне настроек Uncensor прямо внутри Spotify можно указать `http://`, `https://` или `socks5://` прокси и проверить его работу кнопкой теста — настройки применяются к SoundCloud API, обновлению базы и `ffmpeg` на лету без перезапуска бэкенда.
- **Безопасно ли это для аккаунта Spotify?**
  Расширение работает локально через официальный API Spicetify, не модифицирует учётную запись и не передаёт ваши данные третьим лицам — подмена аудиопотока происходит только в локальном клиенте.
- **Что делать, если нужный трек не заменился или выбрался не тот перезалив?**
  Нажмите ПКМ по треку → `Uncensor` → `Выбрать версию на SoundCloud...`, прослушайте кандидатов прямо в окне или вставьте свою ссылку `soundcloud.com/...` — привязка сохранится в `track_overrides.json`.
- **Как добавить свой трек в замену или исключить трек из подмены?**
  Используйте пункты контекстного меню `Всегда заменять` (`custom_tracks.json`) и `Не заменять (исключить)` (`excluded_tracks.json`) либо управляйте списками через окно настроек Uncensor.
- **Нужно ли скачивать треки на диск и где хранится кэш?**
  Нет, поток воспроизводится на лету через MediaSource (`audio/mpeg`) и RAM-кэш (`128 MiB` LRU). Дополнительно работает персистентный дисковый кэш (`512 MiB` LRU в папке `cache` рядом с программой) для мгновенной перемотки и повторного запуска; его можно отключить или очистить в настройках.

---

## Ограничения

- Источником замены выступает **только SoundCloud** (без fallback на YouTube).
- Если правообладатель защитил трек на SoundCloud DRM-шифрованием (`cbc-encrypted-hls` / `ctr-encrypted-hls`), а перезаливов без DRM и без изменений скорости/тональности (`Speed Up`, `Slowed`, `Remix`, `Cover`) на SoundCloud нет, подмена не выполнится и воспроизведение останется на стороне Spotify (при желании можно вручную указать любую ссылку SoundCloud через окно выбора версии).

---

## English Overview

**spicetify-uncensor** is an open-source [Spicetify](https://spicetify.app/) extension with a lightweight local **Rust / Axum** backend that detects censored tracks in Spotify and seamlessly replaces the audio stream with original uncensored versions from **SoundCloud** in real time.

- **Zero-download streaming & caching:** Plays via native `MediaSource (audio/mpeg)` with a 128 MiB RAM + 512 MiB disk LRU cache and instant `HTTP 206 Range` seeking.
- **Accurate Spotify loudness & transitions:** Mirrors Spotify's `-60 dB` logarithmic volume curve, respects `Quiet / Normal / Loud` normalization via `ffmpeg ebur128` LUFS analysis, supports dual-deck Crossfade & Gapless transitions, and pauses automatically on Spotify Connect remote devices.
- **Smart SoundCloud matching & controls:** Filters DRM transcodings, checks `duration_ms`, performs Cyrillic/Latin transliteration, includes an in-Spotify `UNCENSORED` A/B toggle badge, playlist `[U]` tags, interactive SoundCloud version picker with audio preview, and built-in HTTP/HTTPS/SOCKS5 proxy settings.
- **Quick download & docs:** [Project Page](https://fluorouacil.github.io/spicetify-uncensor/) · [Latest Releases (Windows & Linux)](https://github.com/Fluorouacil/spicetify-uncensor/releases/latest)

---

## Лицензия

Проект распространяется под открытой лицензией **[MIT](LICENSE)** — код можно свободно использовать, изменять, распространять и включать в любые проекты (в том числе коммерческие) при сохранении уведомления о лицензии.
