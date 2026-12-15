#!/usr/bin/env bash
set -euo pipefail

AUTOSTART_MODE="ask"
ACTION="install"
FORCE_UPDATE=0

for arg in "$@"; do
  case "$arg" in
    --no-autostart)
      AUTOSTART_MODE="off"
      ;;
    --enable-autostart)
      if [ "$ACTION" = "install" ]; then
        ACTION="enable-autostart"
      fi
      AUTOSTART_MODE="on"
      ;;
    --disable-autostart)
      ACTION="disable-autostart"
      ;;
    --update)
      FORCE_UPDATE=1
      ;;
    --uninstall)
      ACTION="uninstall"
      ;;
    -h|--help)
      echo "Usage: $0 [--update | --no-autostart | --enable-autostart | --disable-autostart | --uninstall]"
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 1
      ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BACKEND_DIR="$REPO_ROOT/backend"
EXTENSION_DIR="$REPO_ROOT/extension"
DIST_DIR="$REPO_ROOT/dist"
ASSETS_DIR="$REPO_ROOT/assets"
MUSIC_DIR="$HOME/Music/SpotifyUncensored"

OS="$(uname -s)"
ARCH="$(uname -m)"

if [ "$OS" = "Darwin" ]; then
  INSTALL_DIR="$HOME/Library/Application Support/spicetify-uncensor"
  PLIST="$HOME/Library/LaunchAgents/com.spicetify.uncensor.plist"
else
  INSTALL_DIR="$HOME/.local/share/spicetify-uncensor"
  SERVICE_DIR="$HOME/.config/systemd/user"
  SERVICE_FILE="$SERVICE_DIR/spicetify-uncensor.service"
fi
TARGET_BIN="$INSTALL_DIR/spicetify-uncensor"

enable_autostart() {
  if [ "$OS" = "Darwin" ]; then
    mkdir -p "$(dirname "$PLIST")"
    cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.spicetify.uncensor</string>
  <key>ProgramArguments</key>
  <array>
    <string>$TARGET_BIN</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
</dict>
</plist>
EOF
    launchctl unload "$PLIST" >/dev/null 2>&1 || true
    launchctl load "$PLIST"
  else
    mkdir -p "$SERVICE_DIR"
    cat > "$SERVICE_FILE" <<EOF
[Unit]
Description=Spicetify Uncensor Backend
After=network-online.target

[Service]
ExecStart=$TARGET_BIN
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
EOF
    systemctl --user daemon-reload
    systemctl --user enable --now spicetify-uncensor.service
  fi
}

disable_autostart() {
  if [ "$OS" = "Darwin" ]; then
    if [ -f "$PLIST" ]; then
      launchctl unload "$PLIST" >/dev/null 2>&1 || true
      rm -f "$PLIST"
    fi
  else
    if command -v systemctl >/dev/null 2>&1; then
      systemctl --user disable spicetify-uncensor.service >/dev/null 2>&1 || true
    fi
  fi
}

stop_backend() {
  local port="18492"
  if [ -f "$INSTALL_DIR/config.json" ]; then
    local parsed_port
    parsed_port="$(sed -n 's/.*"port"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' "$INSTALL_DIR/config.json" | head -n 1 || true)"
    if [ -n "$parsed_port" ]; then
      port="$parsed_port"
    fi
  fi

  if command -v curl >/dev/null 2>&1; then
    curl -fsS -X POST --max-time 2 "http://127.0.0.1:${port}/shutdown" >/dev/null 2>&1 || true
  elif command -v wget >/dev/null 2>&1; then
    wget -qO- --timeout=2 --post-data="" "http://127.0.0.1:${port}/shutdown" >/dev/null 2>&1 || true
  fi

  if [ "$OS" = "Linux" ] && command -v systemctl >/dev/null 2>&1; then
    systemctl --user stop spicetify-uncensor.service >/dev/null 2>&1 || true
  fi
  pkill -f "$TARGET_BIN" >/dev/null 2>&1 || true
}

is_autostart_enabled() {
  if [ "$OS" = "Darwin" ]; then
    [ -f "$PLIST" ]
  else
    command -v systemctl >/dev/null 2>&1 && systemctl --user is-enabled spicetify-uncensor.service >/dev/null 2>&1
  fi
}

if [ "$ACTION" = "disable-autostart" ]; then
  disable_autostart
  echo "Autostart disabled. Binary kept at '$TARGET_BIN'."
  exit 0
fi

if [ "$ACTION" = "enable-autostart" ]; then
  if [ ! -x "$TARGET_BIN" ]; then
    echo "Backend is not installed at '$TARGET_BIN'. Run $0 without flags first." >&2
    exit 1
  fi
  enable_autostart
  echo "Autostart enabled."
  exit 0
fi

if [ "$ACTION" = "uninstall" ]; then
  stop_backend
  disable_autostart
  if [ "$OS" = "Linux" ]; then
    rm -f "${SERVICE_FILE:-}"
    rm -f "$HOME/.local/share/icons/hicolor/256x256/apps/spicetify-uncensor.png"
    command -v systemctl >/dev/null 2>&1 && systemctl --user daemon-reload >/dev/null 2>&1 || true
  fi
  pkill -f "$TARGET_BIN" >/dev/null 2>&1 || true
  if command -v spicetify >/dev/null 2>&1; then
    SPICETIFY_USERDATA="$(spicetify path userdata 2>/dev/null | head -n 1 || true)"
    [ -z "$SPICETIFY_USERDATA" ] && SPICETIFY_USERDATA="$HOME/.config/spicetify"
    rm -f "$SPICETIFY_USERDATA/Extensions/uncensor.js"
    spicetify config extensions uncensor.js- >/dev/null 2>&1 || true
    spicetify apply >/dev/null 2>&1 || true
  fi
  rm -rf "$INSTALL_DIR"
  echo "Spicetify Uncensor uninstalled. Music in '$MUSIC_DIR' was kept."
  exit 0
fi

IS_UPDATE=0
if [ "$FORCE_UPDATE" -eq 1 ] || [ -x "$TARGET_BIN" ]; then
  IS_UPDATE=1
  echo "Existing Spicetify Uncensor installation detected at '$INSTALL_DIR'."
  echo "Updating in place (settings, track lists, overrides, and cache will be preserved)..."
else
  echo "Installing Spicetify Uncensor to '$INSTALL_DIR'..."
fi

mkdir -p "$INSTALL_DIR" "$MUSIC_DIR"

if ! command -v spicetify >/dev/null 2>&1; then
  echo "spicetify not found in PATH. Install Spicetify first: https://spicetify.app/docs/getting-started" >&2
  exit 1
fi

download_file() {
  local url="$1"
  local dest="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$url" -o "$dest"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$dest" "$url"
  else
    echo "Neither curl nor wget is installed" >&2
    exit 1
  fi
}

if ! command -v yt-dlp >/dev/null 2>&1 && [ ! -x "$INSTALL_DIR/yt-dlp" ]; then
  echo "Downloading portable yt-dlp..."
  if [ "$OS" = "Darwin" ]; then
    download_file "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos" "$INSTALL_DIR/yt-dlp"
  elif [ "$ARCH" = "aarch64" ] || [ "$ARCH" = "arm64" ]; then
    download_file "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64" "$INSTALL_DIR/yt-dlp"
  else
    download_file "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux" "$INSTALL_DIR/yt-dlp"
  fi
  chmod +x "$INSTALL_DIR/yt-dlp"
fi

if ! command -v ffmpeg >/dev/null 2>&1 && [ ! -x "$INSTALL_DIR/ffmpeg" ]; then
  echo "Downloading portable ffmpeg..."
  TMP_DIR="$(mktemp -d)"
  if [ "$OS" = "Darwin" ]; then
    if command -v brew >/dev/null 2>&1; then
      brew install ffmpeg
    else
      download_file "https://evermeet.cx/ffmpeg/getrelease/zip" "$TMP_DIR/ffmpeg.zip"
      unzip -qo "$TMP_DIR/ffmpeg.zip" -d "$TMP_DIR"
      mv "$TMP_DIR/ffmpeg" "$INSTALL_DIR/ffmpeg"
      chmod +x "$INSTALL_DIR/ffmpeg"
    fi
  else
    if [ "$ARCH" = "aarch64" ] || [ "$ARCH" = "arm64" ]; then
      FF_URL="https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linuxarm64-gpl.tar.xz"
    else
      FF_URL="https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz"
    fi
    download_file "$FF_URL" "$TMP_DIR/ffmpeg.tar.xz"
    tar -xJf "$TMP_DIR/ffmpeg.tar.xz" -C "$TMP_DIR"
    FF_BIN="$(find "$TMP_DIR" -type f -name ffmpeg | head -n 1)"
    cp "$FF_BIN" "$INSTALL_DIR/ffmpeg"
    chmod +x "$INSTALL_DIR/ffmpeg"
  fi
  rm -rf "$TMP_DIR"
fi

stop_backend

if [ -f "$BACKEND_DIR/Cargo.toml" ] && command -v cargo >/dev/null 2>&1; then
  echo "Building Rust backend (release)..."
  (cd "$BACKEND_DIR" && cargo build --release)
  cp "$BACKEND_DIR/target/release/spicetify-uncensor" "$TARGET_BIN"
elif [ -f "$DIST_DIR/spicetify-uncensor" ]; then
  echo "Using prebuilt backend binary from dist/..."
  cp "$DIST_DIR/spicetify-uncensor" "$TARGET_BIN"
else
  echo "cargo not found (or backend source absent) and no prebuilt binary at $DIST_DIR/spicetify-uncensor" >&2
  exit 1
fi
chmod +x "$TARGET_BIN"

if [ "$OS" = "Linux" ] && [ -f "$ASSETS_DIR/icon.png" ]; then
  ICON_DIR="$HOME/.local/share/icons/hicolor/256x256/apps"
  mkdir -p "$ICON_DIR"
  cp "$ASSETS_DIR/icon.png" "$ICON_DIR/spicetify-uncensor.png"
fi

EXT_BUILT="$EXTENSION_DIR/dist/uncensor.js"
EXT_PREBUILT="$DIST_DIR/uncensor.js"

if command -v npm >/dev/null 2>&1 && [ -f "$EXTENSION_DIR/package.json" ]; then
  echo "Building Spicetify extension..."
  (
    cd "$EXTENSION_DIR"
    [ -d node_modules ] || npm install
    npm run build
  )
  EXT_SRC="$EXT_BUILT"
elif [ -f "$EXT_PREBUILT" ]; then
  EXT_SRC="$EXT_PREBUILT"
elif [ -f "$EXT_BUILT" ]; then
  EXT_SRC="$EXT_BUILT"
else
  echo "npm not found and no prebuilt uncensor.js available" >&2
  exit 1
fi

SPICETIFY_USERDATA="$(spicetify path userdata 2>/dev/null | head -n 1 || true)"
if [ -z "$SPICETIFY_USERDATA" ]; then
  SPICETIFY_USERDATA="$HOME/.config/spicetify"
fi
SPICETIFY_EXT_DIR="$SPICETIFY_USERDATA/Extensions"
mkdir -p "$SPICETIFY_EXT_DIR"
cp "$EXT_SRC" "$SPICETIFY_EXT_DIR/uncensor.js"

spicetify config extensions uncensor.js
spicetify apply

if [ "$AUTOSTART_MODE" = "ask" ]; then
  if [ "$IS_UPDATE" -eq 1 ]; then
    if is_autostart_enabled; then
      AUTOSTART_MODE="on"
    else
      AUTOSTART_MODE="off"
    fi
  elif [ -t 0 ]; then
    read -r -p "Enable backend autostart on login? [Y/n]: " ans
    case "${ans:-y}" in
      [Nn]*) AUTOSTART_MODE="off" ;;
      *) AUTOSTART_MODE="on" ;;
    esac
  else
    AUTOSTART_MODE="on"
  fi
fi

if [ "$AUTOSTART_MODE" = "on" ]; then
  enable_autostart
else
  disable_autostart
  nohup "$TARGET_BIN" >/dev/null 2>&1 &
fi

echo ""
if [ "$IS_UPDATE" -eq 1 ]; then
  echo "Spicetify Uncensor updated!"
else
  echo "Spicetify Uncensor installed!"
fi
echo "  Backend dir : $INSTALL_DIR"
echo "  Extension   : $SPICETIFY_EXT_DIR/uncensor.js"
echo "  Autostart   : $([ "$AUTOSTART_MODE" = "on" ] && echo "Enabled ($0 --disable-autostart to disable)" || echo "Disabled ($0 --enable-autostart to enable)")"
echo "  Local Files : $MUSIC_DIR"
echo "Add '$MUSIC_DIR' in Spotify -> Settings -> Local Files if using /download."
