import { checkTracksBatch } from "../api";
import { PlayerStatusSnapshot, UncensorPlayer } from "../player";

const NOW_PLAYING_BADGE_ID = "uncensor-now-playing-badge";
const ROW_BADGE_CLASS = "uncensor-row-badge";

export class NowPlayingBadge {
  private player: UncensorPlayer;
  private onOpenSettings: () => void;
  private btn: HTMLButtonElement;
  private dot: HTMLSpanElement;
  private textNode: Text;
  private latestSnap: PlayerStatusSnapshot;
  private observer: MutationObserver | null = null;

  constructor(player: UncensorPlayer, onOpenSettings: () => void) {
    this.player = player;
    this.onOpenSettings = onOpenSettings;
    this.latestSnap = player.getStatusSnapshot();

    this.btn = document.createElement("button");
    this.btn.id = NOW_PLAYING_BADGE_ID;
    this.btn.type = "button";
    this.btn.className = "uncensor-np-badge";
    this.btn.hidden = true;

    this.dot = document.createElement("span");
    this.dot.className = "uncensor-np-dot";
    this.textNode = document.createTextNode("");
    this.btn.appendChild(this.dot);
    this.btn.appendChild(this.textNode);

    this.btn.addEventListener("click", () => {
      if (!this.latestSnap.backendOnline) {
        this.onOpenSettings();
        return;
      }
      if (this.latestSnap.isReplacing || this.latestSnap.isBypassed) {
        void this.player.toggleBypassCurrentTrack();
      } else {
        this.onOpenSettings();
      }
    });
  }

  init(): void {
    this.attachToWidget();
    this.observeNarrowRoot();

    this.player.subscribeStatus((snap) => {
      this.latestSnap = snap;
      this.render(snap);
    });
  }

  private observeNarrowRoot(): void {
    this.observer?.disconnect();
    const root = document.querySelector('[data-testid="now-playing-bar"], footer') ?? document.body;
    const isNarrow = root !== document.body;
    this.observer = new MutationObserver(() => {
      if (!document.getElementById(NOW_PLAYING_BADGE_ID)) {
        this.attachToWidget();
      }
      if (!isNarrow && document.querySelector('[data-testid="now-playing-bar"], footer')) {
        this.observeNarrowRoot();
      }
    });
    this.observer.observe(root, { childList: true, subtree: true });
  }

  private attachToWidget(): void {
    const widget = document.querySelector('[data-testid="now-playing-widget"]');
    if (!widget) return;
    if (!widget.contains(this.btn)) {
      widget.appendChild(this.btn);
    }
    this.render(this.latestSnap);
  }

  private render(snap: PlayerStatusSnapshot): void {
    if (!document.body.contains(this.btn)) {
      this.attachToWidget();
    }

    if (!snap.backendOnline) {
      this.btn.hidden = false;
      this.btn.dataset.state = "offline";
      this.textNode.textContent = "UNCENSOR OFFLINE";
      this.btn.title = "Локальный бэкенд недоступен. Нажмите, чтобы открыть настройки.";
      return;
    }

    if (!snap.enabled || snap.isRemoteDevice) {
      this.btn.hidden = true;
      return;
    }

    if (snap.isReplacing) {
      this.btn.hidden = false;
      this.btn.dataset.state = "active";
      this.textNode.textContent = snap.isOverride ? "UNCENSORED ★" : "UNCENSORED";
      const parts = [
        `SoundCloud: ${snap.matchedTitle ?? snap.currentTrack?.title ?? "—"}`,
        snap.lufs !== null ? `Громкость: ${snap.lufs.toFixed(1)} LUFS` : "Громкость: замер...",
        snap.cached ? "Источник: RAM/диск кэш" : `Источник: ${snap.source ?? "stream"}`,
        "Клик: переключиться на версию Spotify (A/B)",
      ];
      this.btn.title = parts.join("\n");
      return;
    }

    if (snap.isBypassed) {
      this.btn.hidden = false;
      this.btn.dataset.state = "bypassed";
      this.textNode.textContent = "ORIGINAL (OFF)";
      this.btn.title = "Воспроизводится версия Spotify. Нажмите, чтобы вернуть оригинал (Uncensor).";
      return;
    }

    this.btn.hidden = true;
  }
}

const MAX_BADGE_CACHE_ENTRIES = 2000;

export class PlaylistBadges {
  private player: UncensorPlayer;
  private cache = new Map<string, boolean>();
  private observer: MutationObserver | null = null;
  private scanTimer: number | null = null;
  private scanning = false;

  constructor(player: UncensorPlayer) {
    this.player = player;
  }

  init(): void {
    this.observeMainView();

    this.player.subscribeListsChanged(() => {
      this.cache.clear();
      document.querySelectorAll(`.${ROW_BADGE_CLASS}`).forEach((el) => el.remove());
      this.scheduleScan(100);
    });

    this.scheduleScan(500);
  }

  private observeMainView(): void {
    this.observer?.disconnect();
    const root = document.querySelector("main, .Root__main-view") ?? document.body;
    const isNarrow = root !== document.body;
    this.observer = new MutationObserver((mutations) => {
      if (!isNarrow && document.querySelector("main, .Root__main-view")) {
        this.observeMainView();
        this.scheduleScan(200);
        return;
      }
      const hasNonBadgeMutation = mutations.some((m) => {
        for (const n of Array.from(m.addedNodes)) {
          if (!(n instanceof Element) || !n.classList.contains(ROW_BADGE_CLASS)) {
            return true;
          }
        }
        for (const n of Array.from(m.removedNodes)) {
          if (!(n instanceof Element) || !n.classList.contains(ROW_BADGE_CLASS)) {
            return true;
          }
        }
        return false;
      });
      if (hasNonBadgeMutation) {
        this.scheduleScan(250);
      }
    });
    this.observer.observe(root, { childList: true, subtree: true });
  }

  private scheduleScan(delayMs: number): void {
    if (this.scanTimer !== null) {
      clearTimeout(this.scanTimer);
    }
    this.scanTimer = window.setTimeout(() => {
      this.scanTimer = null;
      void this.scanRows();
    }, delayMs);
  }

  private async scanRows(): Promise<void> {
    if (this.scanning) return;
    if (!this.player.getStatusSnapshot().backendOnline) return;
    if (!this.player.getShowPlaylistBadges() || !this.player.isEnabled()) {
      document.querySelectorAll(`.${ROW_BADGE_CLASS}`).forEach((el) => el.remove());
      return;
    }

    const rows = Array.from(document.querySelectorAll<HTMLElement>('[data-testid="tracklist-row"]'));
    if (rows.length === 0) return;

    this.scanning = true;
    try {
      const pendingKeys = new Map<string, { artist: string; title: string }>();
      const rowBindings: Array<{ row: HTMLElement; key: string; titleEl: HTMLElement }> = [];

      for (const row of rows) {
        const extracted = extractRowTrack(row);
        if (!extracted) continue;
        const key = `${extracted.artist.toLowerCase()}\0${extracted.title.toLowerCase()}`;
        rowBindings.push({ row, key, titleEl: extracted.titleEl });
        if (!this.cache.has(key) && !pendingKeys.has(key)) {
          pendingKeys.set(key, { artist: extracted.artist, title: extracted.title });
        }
      }

      if (pendingKeys.size > 0) {
        const items = Array.from(pendingKeys.entries()).map(([key, val]) => ({
          id: key,
          artist: val.artist,
          title: val.title,
        }));

        for (let i = 0; i < items.length; i += 100) {
          const chunk = items.slice(i, i + 100);
          const results = await checkTracksBatch(chunk);
          for (const res of results) {
            if (this.cache.size >= MAX_BADGE_CACHE_ENTRIES) {
              const oldest = this.cache.keys().next().value;
              if (oldest !== undefined) {
                this.cache.delete(oldest);
              }
            }
            this.cache.set(res.id, res.is_censored);
          }
        }
      }

      for (const { key, titleEl } of rowBindings) {
        const isCensored = this.cache.get(key) === true;
        const existing = titleEl.parentElement?.querySelector(`.${ROW_BADGE_CLASS}`);
        if (isCensored && !existing) {
          const badge = document.createElement("span");
          badge.className = ROW_BADGE_CLASS;
          badge.textContent = "U";
          badge.title = "Трек есть в базе цензуры — будет заменён на оригинал (Uncensor)";
          titleEl.insertAdjacentElement("afterend", badge);
        } else if (!isCensored && existing) {
          existing.remove();
        }
      }
    } finally {
      this.scanning = false;
    }
  }
}

function extractRowTrack(
  row: HTMLElement
): { artist: string; title: string; titleEl: HTMLElement } | null {
  const titleEl = row.querySelector<HTMLElement>(
    'a[href*="/track/"] div, a[data-testid="internal-track-link"] div, [data-testid="tracklist-row-title"]'
  );
  const title = titleEl?.textContent?.trim();
  if (!title || !titleEl) return null;

  const artistLinks = Array.from(row.querySelectorAll<HTMLElement>('a[href*="/artist/"]'));
  const artist = artistLinks
    .map((el) => el.textContent?.trim())
    .filter((s): s is string => Boolean(s))
    .join(", ");

  if (!artist) return null;
  return { artist, title, titleEl };
}
