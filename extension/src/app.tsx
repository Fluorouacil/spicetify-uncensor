import { checkForUpdate, checkHealth } from "./api";
import { registerContextMenu } from "./contextMenu";
import { UncensorPlayer } from "./player";
import { NowPlayingBadge, PlaylistBadges } from "./ui/badge";
import { openSettingsModal } from "./ui/modals";
import { injectUiStyles } from "./ui/styles";

const STORAGE_UPDATE_CHECKED_AT = "spicetify-uncensor:last-update-check";
const UPDATE_CHECK_INTERVAL_MS = 24 * 60 * 60 * 1000;

const ICON_TOPBAR = `<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zm0 1.5a5.5 5.5 0 1 1 0 11 5.5 5.5 0 0 1 0-11zM6 5v6l5-3-5-3z"/></svg>`;

function waitForSpicetify(): Promise<void> {
  return new Promise((resolve) => {
    const check = () => {
      if (
        typeof Spicetify !== "undefined" &&
        Spicetify.Player &&
        Spicetify.ContextMenu?.Item &&
        typeof Spicetify.URI?.fromString === "function" &&
        Spicetify.URI?.Type?.TRACK &&
        Spicetify.CosmosAsync
      ) {
        resolve();
        return;
      }
      setTimeout(check, 200);
    };
    check();
  });
}

async function maybeNotifyUpdate(): Promise<void> {
  try {
    const lastRaw = localStorage.getItem(STORAGE_UPDATE_CHECKED_AT);
    const lastMs = lastRaw ? Number.parseInt(lastRaw, 10) : 0;
    if (Number.isFinite(lastMs) && Date.now() - lastMs < UPDATE_CHECK_INTERVAL_MS) {
      return;
    }
    localStorage.setItem(STORAGE_UPDATE_CHECKED_AT, String(Date.now()));
  } catch {
    // ignore storage errors
  }

  const info = await checkForUpdate();
  if (info?.update_available && info.latest_version) {
    Spicetify.showNotification(
      `Spicetify Uncensor: доступна новая версия v${info.latest_version} (подробнее в настройках)`,
      false,
      8000
    );
  }
}

async function main(): Promise<void> {
  await waitForSpicetify();
  injectUiStyles();

  const health = await checkHealth();
  if (!health) {
    Spicetify.showNotification(
      "Spicetify Uncensor: локальный бэкенд недоступен (127.0.0.1:18492)",
      true
    );
  }

  const player = new UncensorPlayer();
  player.init();

  const npBadge = new NowPlayingBadge(player, () => openSettingsModal(player));
  npBadge.init();

  const listBadges = new PlaylistBadges(player);
  listBadges.init();

  registerContextMenu(player);

  if (typeof Spicetify.Topbar?.Button === "function") {
    const topBtn = new Spicetify.Topbar.Button(
      "Spicetify Uncensor",
      ICON_TOPBAR,
      () => openSettingsModal(player),
      false,
      true
    );
    topBtn.register();
  }

  if (health) {
    void maybeNotifyUpdate();
  }
}

void main();
