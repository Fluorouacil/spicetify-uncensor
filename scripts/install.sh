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
FFMPEG_LOCAL="$INSTALL_DIR/ffmpeg"
LEGACY_YTDLP="$INSTALL_DIR/yt-dlp"

# Make common toolchain locations visible.
for d in "$HOME/.spicetify" "$HOME/.local/bin" "$HOME/.cargo/bin"; do
  if [ -d "$d" ]; then
    case ":$PATH:" in
      *":$d:"*) ;;
      *) PATH="$d:$PATH" ;;
    esac
  fi
done
export PATH

find_spicetify() {
  if command -v spicetify >/dev/null 2>&1; then
    command -v spicetify
    return 0
  fi
  for candidate in "$HOME/.spicetify/spicetify" "$HOME/.local/bin/spicetify"; do
    if [ -x "$candidate" ]; then
      echo "$candidate"
      return 0
    fi
  done
  return 1
}

run_as_root() {
  if [ "$(id -u)" -eq 0 ]; then
    "$@"
  elif command -v sudo >/dev/null 2>&1; then
    sudo "$@"
  else
    echo "Warning: root/sudo not available to run: $*" >&2
    return 1
  fi
}

install_sys_pkg() {
  if [ "$#" -eq 0 ]; then
    return 1
  fi
  if command -v brew >/dev/null 2>&1; then
    brew install "$@"
  elif command -v apt-get >/dev/null 2>&1; then
    run_as_root apt-get update && run_as_root apt-get install -y "$@"
  elif command -v dnf >/dev/null 2>&1; then
    run_as_root dnf install -y "$@"
  elif command -v pacman >/dev/null 2>&1; then
    run_as_root pacman -Sy --noconfirm "$@"
  elif command -v zypper >/dev/null 2>&1; then
    run_as_root zypper --non-interactive install "$@"
  elif command -v apk >/dev/null 2>&1; then
    run_as_root apk add --no-cache "$@"
  else
    return 1
  fi
}

download_file() {
  local url="$1"
  local dest="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 2 --connect-timeout 15 --max-time 300 "$url" -o "$dest"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$dest" --tries=2 --timeout=30 "$url"
  else
    return 1
  fi
}

test_ffmpeg_working() {
  local bin="$1"
  [ -n "$bin" ] && [ -x "$bin" ] && "$bin" -version >/dev/null 2>&1
}

find_working_ffmpeg() {
  if [ -e "$FFMPEG_LOCAL" ]; then
    if test_ffmpeg_working "$FFMPEG_LOCAL"; then
      echo "$FFMPEG_LOCAL"
      return 0
    fi
    echo "Warning: removing broken portable ffmpeg at '$FFMPEG_LOCAL'..." >&2
    rm -f "$FFMPEG_LOCAL"
  fi

  if command -v ffmpeg >/dev/null 2>&1; then
    local sys_ff
    sys_ff="$(command -v ffmpeg)"
    if test_ffmpeg_working "$sys_ff"; then
      echo "$sys_ff"
      return 0
    fi
  fi
  return 1
}

ensure_ffmpeg() {
  local existing
  if existing="$(find_working_ffmpeg)"; then
    echo "Dependency OK: ffmpeg ($existing)"
    return 0
  fi

  echo "ffmpeg not found. Installing ffmpeg..."
  local can_download=0
  if command -v curl >/dev/null 2>&1 || command -v wget >/dev/null 2>&1; then
    can_download=1
  fi

  local tmp_dir=""
  if [ "$can_download" -eq 1 ]; then
    if [ "$OS" = "Darwin" ]; then
      if command -v unzip >/dev/null 2>&1; then
        tmp_dir="$(mktemp -d)"
        if download_file "https://evermeet.cx/ffmpeg/getrelease/zip" "$tmp_dir/ffmpeg.zip" \
          && unzip -qo "$tmp_dir/ffmpeg.zip" -d "$tmp_dir" \
          && [ -f "$tmp_dir/ffmpeg" ]; then
          cp "$tmp_dir/ffmpeg" "${FFMPEG_LOCAL}.tmp"
          chmod +x "${FFMPEG_LOCAL}.tmp"
          if test_ffmpeg_working "${FFMPEG_LOCAL}.tmp"; then
            mv -f "${FFMPEG_LOCAL}.tmp" "$FFMPEG_LOCAL"
            rm -rf "$tmp_dir"
            echo "Portable ffmpeg installed: $FFMPEG_LOCAL"
            return 0
          fi
          rm -f "${FFMPEG_LOCAL}.tmp"
        fi
        rm -rf "$tmp_dir"
      fi
    else
      if command -v tar >/dev/null 2>&1 && (command -v xz >/dev/null 2>&1 || command -v unxz >/dev/null 2>&1); then
        local ff_url
        if [ "$ARCH" = "aarch64" ] || [ "$ARCH" = "arm64" ]; then
          ff_url="https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linuxarm64-gpl.tar.xz"
        else
          ff_url="https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz"
        fi
        tmp_dir="$(mktemp -d)"
        if download_file "$ff_url" "$tmp_dir/ffmpeg.tar.xz" \
          && tar -xJf "$tmp_dir/ffmpeg.tar.xz" -C "$tmp_dir"; then
          local ff_bin
          ff_bin="$(find "$tmp_dir" -type f -name ffmpeg | head -n 1 || true)"
          if [ -n "$ff_bin" ]; then
            cp "$ff_bin" "${FFMPEG_LOCAL}.tmp"
            chmod +x "${FFMPEG_LOCAL}.tmp"
            if test_ffmpeg_working "${FFMPEG_LOCAL}.tmp"; then
              mv -f "${FFMPEG_LOCAL}.tmp" "$FFMPEG_LOCAL"
              rm -rf "$tmp_dir"
              echo "Portable ffmpeg installed: $FFMPEG_LOCAL"
              return 0
            fi
            rm -f "${FFMPEG_LOCAL}.tmp"
          fi
        fi
        rm -rf "$tmp_dir"
      fi
    fi
  fi

  echo "Portable ffmpeg download unavailable or failed; trying system package manager..."
  if install_sys_pkg ffmpeg; then
    if existing="$(find_working_ffmpeg)"; then
      echo "ffmpeg installed via package manager: $existing"
      return 0
    fi
  fi

  echo "ERROR: Failed to install working ffmpeg. Please install ffmpeg manually and rerun $0." >&2
  exit 1
}

ensure_rust() {
  if command -v cargo >/dev/null 2>&1; then
    echo "Dependency OK: Rust (cargo)"
    return 0
  fi

  echo "Rust (cargo) not found and no prebuilt backend found. Installing rustup..."
  if ! command -v cc >/dev/null 2>&1 && ! command -v gcc >/dev/null 2>&1; then
    install_sys_pkg gcc || true
  fi

  local tmp_script
  tmp_script="$(mktemp)"
  if download_file "https://sh.rustup.rs" "$tmp_script"; then
    sh "$tmp_script" -y
  fi
  rm -f "$tmp_script"

  if [ -d "$HOME/.cargo/bin" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
  fi
  if ! command -v cargo >/dev/null 2>&1; then
    echo "ERROR: Failed to install Rust (cargo). Install it from https://rustup.rs/ and rerun $0." >&2
    exit 1
  fi
  echo "Rust (cargo) installed successfully."
}

ensure_node() {
  if command -v npm >/dev/null 2>&1; then
    echo "Dependency OK: Node.js (npm)"
    return 0
  fi

  echo "Node.js (npm) not found and no prebuilt extension found. Installing Node.js..."
  if [ "$OS" = "Darwin" ]; then
    install_sys_pkg node || true
  else
    install_sys_pkg nodejs npm || install_sys_pkg nodejs || true
  fi

  if ! command -v npm >/dev/null 2>&1; then
    echo "ERROR: Failed to install Node.js (npm). Install Node.js LTS and rerun $0." >&2
    exit 1
  fi
  echo "Node.js (npm) installed successfully."
}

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
  if SPICETIFY_BIN="$(find_spicetify)"; then
    SPICETIFY_USERDATA="$("$SPICETIFY_BIN" path userdata 2>/dev/null | head -n 1 || true)"
    [ -z "$SPICETIFY_USERDATA" ] && SPICETIFY_USERDATA="$HOME/.config/spicetify"
    rm -f "$SPICETIFY_USERDATA/Extensions/uncensor.js"
    "$SPICETIFY_BIN" config extensions uncensor.js- >/dev/null 2>&1 || true
    "$SPICETIFY_BIN" apply >/dev/null 2>&1 || true
  fi
  rm -rf "$INSTALL_DIR"
  echo "Spicetify Uncensor uninstalled. Music in '$MUSIC_DIR' was kept."
  exit 0
fi

# Spicetify is mandatory and must be installed by the user beforehand.
if ! SPICETIFY_BIN="$(find_spicetify)"; then
  echo "ERROR: Spicetify is not installed. Please install Spotify and Spicetify before running this installer: https://spicetify.app/docs/getting-started" >&2
  exit 1
fi

IS_UPDATE=0
if [ "$FORCE_UPDATE" -eq 1 ] || [ -x "$TARGET_BIN" ]; then
  IS_UPDATE=1
  echo "Existing Spicetify Uncensor installation detected at '$INSTALL_DIR'."
  echo "Updating in place (settings, track lists, overrides, and cache will be preserved)..."
else
  echo "Installing Spicetify Uncensor to '$INSTALL_DIR'..."
fi

EXT_BUILT="$EXTENSION_DIR/dist/uncensor.js"
EXT_PREBUILT="$DIST_DIR/uncensor.js"
NEED_BACKEND_BUILD=0
NEED_EXT_BUILD=0
if [ ! -f "$DIST_DIR/spicetify-uncensor" ] && [ -f "$BACKEND_DIR/Cargo.toml" ]; then
  NEED_BACKEND_BUILD=1
fi
if [ ! -f "$EXT_PREBUILT" ] && [ ! -f "$EXT_BUILT" ] && [ -f "$EXTENSION_DIR/package.json" ]; then
  NEED_EXT_BUILD=1
fi

echo "Checking dependencies..."
echo "  spicetify : OK ($SPICETIFY_BIN)"
if FF_STATUS="$(find_working_ffmpeg)"; then
  echo "  ffmpeg    : OK ($FF_STATUS)"
else
  echo "  ffmpeg    : missing (will install)"
fi
if [ "$NEED_BACKEND_BUILD" -eq 1 ]; then
  if command -v cargo >/dev/null 2>&1; then
    echo "  cargo     : OK"
  else
    echo "  cargo     : missing (will install)"
  fi
fi
if [ "$NEED_EXT_BUILD" -eq 1 ]; then
  if command -v npm >/dev/null 2>&1; then
    echo "  npm       : OK"
  else
    echo "  npm       : missing (will install)"
  fi
fi

mkdir -p "$INSTALL_DIR" "$MUSIC_DIR"

if [ -f "$LEGACY_YTDLP" ]; then
  echo "Removing legacy portable yt-dlp..."
  rm -f "$LEGACY_YTDLP"
fi

ensure_ffmpeg
if [ "$NEED_BACKEND_BUILD" -eq 1 ]; then
  ensure_rust
fi
if [ "$NEED_EXT_BUILD" -eq 1 ]; then
  ensure_node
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

SPICETIFY_USERDATA="$("$SPICETIFY_BIN" path userdata 2>/dev/null | head -n 1 || true)"
if [ -z "$SPICETIFY_USERDATA" ]; then
  SPICETIFY_USERDATA="$HOME/.config/spicetify"
fi
SPICETIFY_EXT_DIR="$SPICETIFY_USERDATA/Extensions"
mkdir -p "$SPICETIFY_EXT_DIR"
cp "$EXT_SRC" "$SPICETIFY_EXT_DIR/uncensor.js"

"$SPICETIFY_BIN" config extensions uncensor.js
"$SPICETIFY_BIN" apply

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
