import {
  addCustomTrack,
  addExcludedTrack,
  checkHealth,
  checkTrack,
  checkTracksBatch,
  downloadTrack,
  fetchAudioStatus,
  fetchLoudness,
  getCachedAudioUrl,
  getLiveStreamUrl,
  getStreamUrl,
  removeCustomTrack,
  removeExcludedTrack,
  removeTrackOverride,
  resolveStream,
  ResolveResponse,
  setTrackOverride,
} from "./api";
import {
  AudioEngine,
  computeSpotifyFadeSlider,
  disposeAudioElement,
  readGainOffsetDb,
  writeGainOffsetDb,
} from "./audioEngine";

export interface TrackInfo {
  uri: string;
  artist: string;
  title: string;
  album?: string;
  coverUrl?: string;
  durationMs?: number;
}

export interface PlayerStatusSnapshot {
  enabled: boolean;
  showPlaylistBadges: boolean;
  backendOnline: boolean;
  isReplacing: boolean;
  isBypassed: boolean;
  isRemoteDevice: boolean;
  currentTrack: TrackInfo | null;
  matchedTitle: string | null;
  matchedUrl: string | null;
  source: string | null;
  isOverride: boolean;
  cached: boolean;
  lufs: number | null;
  targetLufs: number;
  normalizeEnabled: boolean;
  gainOffsetDb: number;
}

interface PreloadedTrack {
  uri: string;
  track: TrackInfo;
  audio: HTMLAudioElement;
  isLocal: boolean;
  lufs: number | null;
  matchedTitle?: string | null;
  matchedUrl?: string | null;
  isOverride?: boolean;
  cacheVersion?: string | null;
  ready: boolean;
}

interface TrackTelemetry {
  uri: string;
  progressSec: number;
  durationSec: number;
  atMs: number;
  playing: boolean;
}

function unwrapSettingValue(val: unknown): unknown {
  if (val && typeof val === "object" && "value" in (val as Record<string, unknown>)) {
    return (val as { value: unknown }).value;
  }
  return val;
}

function smoothstep(edge0: number, edge1: number, x: number): number {
  const denom = edge1 - edge0;
  if (denom <= 0) return x >= edge1 ? 1 : 0;
  const t = Math.max(0, Math.min(1, (x - edge0) / denom));
  return t * t * (3 - 2 * t);
}

const STORAGE_SAVED_VOL = "spicetify-uncensor:saved-volume";
const STORAGE_MUTED_BY_US = "spicetify-uncensor:muted-by-us";
const STORAGE_ENABLED = "spicetify-uncensor:enabled";
const STORAGE_PLAYLIST_BADGES = "spicetify-uncensor:playlist-badges";
const STYLE_ID = "spicetify-uncensor-vol-style";
const HOLD_TIMEOUT_MS = 1800;

const ICON_HIGH =
  '<path d="M9.741.85a.75.75 0 0 1 .375.65v13a.75.75 0 0 1-1.125.65l-6.925-4a3.642 3.642 0 0 1-1.33-4.967 3.639 3.639 0 0 1 1.33-1.332l6.925-4a.75.75 0 0 1 .75 0zm-6.924 5.3a2.139 2.139 0 0 0 0 3.7l5.8 3.35V2.8l-5.8 3.35zm8.683 4.29V5.56a2.75 2.75 0 0 1 0 4.88z"></path><path d="M11.5 13.614a5.752 5.752 0 0 0 0-11.228v1.55a4.252 4.252 0 0 1 0 8.127v1.55z"></path>';
const ICON_MED =
  '<path d="M9.741.85a.75.75 0 0 1 .375.65v13a.75.75 0 0 1-1.125.65l-6.925-4a3.642 3.642 0 0 1-1.33-4.967 3.639 3.639 0 0 1 1.33-1.332l6.925-4a.75.75 0 0 1 .75 0zm-6.924 5.3a2.139 2.139 0 0 0 0 3.7l5.8 3.35V2.8l-5.8 3.35zm8.683 4.29V5.56a2.75 2.75 0 0 1 0 4.88z"></path>';
const ICON_LOW =
  '<path d="M9.741.85a.75.75 0 0 1 .375.65v13a.75.75 0 0 1-1.125.65l-6.925-4a3.642 3.642 0 0 1-1.33-4.967 3.639 3.639 0 0 1 1.33-1.332l6.925-4a.75.75 0 0 1 .75 0zm-6.924 5.3a2.139 2.139 0 0 0 0 3.7l5.8 3.35V2.8l-5.8 3.35z"></path>';

function normalizeImageUrl(raw?: string): string | undefined {
  if (!raw) return undefined;
  if (raw.startsWith("spotify:image:")) {
    return `https://i.scdn.co/image/${raw.slice("spotify:image:".length)}`;
  }
  return raw;
}

function normMatchPart(s: string): string {
  return s
    .toLowerCase()
    .replace(/ё/g, "е")
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .trim();
}

function isSameTrack(a: TrackInfo, b: TrackInfo): boolean {
  if (a.uri === b.uri) return true;
  return (
    normMatchPart(a.title) === normMatchPart(b.title) &&
    normMatchPart(a.artist) === normMatchPart(b.artist)
  );
}

export function extractCurrentTrack(): TrackInfo | null {
  const item = Spicetify.Player.data?.item;
  if (!item?.uri) return null;

  const title = item.name || item.metadata?.title;
  const artist =
    item.artists?.map((a) => a.name).filter(Boolean).join(", ") ||
    item.metadata?.artist_name;

  if (!title || !artist) return null;

  const album = item.album?.name || item.metadata?.album_title;
  const coverUrl = normalizeImageUrl(
    item.metadata?.image_xlarge_url ||
      item.metadata?.image_large_url ||
      item.metadata?.image_url ||
      item.album?.images?.[0]?.url
  );

  const durMs =
    typeof item.duration?.milliseconds === "number" && Number.isFinite(item.duration.milliseconds)
      ? item.duration.milliseconds
      : undefined;

  return { uri: item.uri, artist, title, album, coverUrl, durationMs: durMs };
}

export class UncensorPlayer {
  private audio: HTMLAudioElement;
  private engine: AudioEngine;
  private mse: MediaSource | null = null;
  private mseObjectUrl: string | null = null;
  private mseAbort: AbortController | null = null;
  private mseEnded = false;
  private isMseMode = false;
  private isSeekableAudio = false;
  private lastSeekTargetSec: number | null = null;
  private activeUri: string | null = null;
  private currentTrack: TrackInfo | null = null;
  private isReplacing = false;
  private isLegacyLiveMode = false;
  private streamOffsetSec = 0;
  private lastSeekAtMs = 0;
  private lastRestoredAtMs = 0;
  private lastSpotifyVolSetAtMs = 0;
  private recoverTimers: number[] = [];
  private currentCacheVersion: string | null = null;
  private seekDebounceTimer: number | null = null;
  private pendingSeekTargetSec: number | null = null;
  private isHoldingPlayback = false;
  private holdTimeoutTimer: number | null = null;
  private savedVolume = 0.5;
  private userMuted = false;
  private didMuteSpotify = false;
  private isDraggingVolume = false;
  private syncTimer: number | null = null;
  private prefetchTimer: number | null = null;
  private activeAbort: AbortController | null = null;
  private prefetchedUris = new Set<string>();
  private oneTimeTarget: TrackInfo | null = null;
  private generation = 0;
  private currentTrackLufs: number | null = null;
  private crossfadeEnabled = false;
  private crossfadeSec = 0;
  private crossfadeSettingKnown = false;
  private gaplessEnabled = true;
  private automixEnabled = false;
  private lastRepeatMode = 0;
  private lastSelfCrossfadeAtMs = 0;
  private lastSongChangeAtMs = 0;
  private currTelemetry: TrackTelemetry | null = null;
  private prevTelemetry: TrackTelemetry | null = null;
  private prevSameUriProgressSec: number | null = null;
  private prevSameUriAtMs = 0;
  private settingsRetryTimer: number | null = null;
  private preloaded: PreloadedTrack | null = null;
  private preloadAbort: AbortController | null = null;
  private outgoingAudio: HTMLAudioElement | null = null;
  private outgoingEngine: AudioEngine | null = null;
  private outgoingMseObjectUrl: string | null = null;
  private outgoingMseAbort: AbortController | null = null;
  private crossfadeTimer: number | null = null;
  private isFadingSpotifyVolume = false;
  private crossfadeSpotifyDirection: "none" | "in" | "out" = "none";
  private crossfadeStartedAtMs = 0;
  private crossfadeLastSpotifySec: number | null = null;
  private crossfadeLastSpotifyAtMs = 0;
  private enabled = true;
  private showPlaylistBadges = true;
  private backendOnline = true;
  private isRemoteDevice = false;
  private bypassedUri: string | null = null;
  private matchedTitle: string | null = null;
  private matchedUrl: string | null = null;
  private matchedSource: string | null = null;
  private matchedIsOverride = false;
  private matchedCached = false;
  private statusListeners = new Set<(snap: PlayerStatusSnapshot) => void>();
  private listListeners = new Set<() => void>();
  private healthTimer: number | null = null;
  private connectApi: any = null;

  constructor() {
    this.audio = new Audio();
    this.audio.preload = "auto";
    this.audio.crossOrigin = "anonymous";
    this.engine = new AudioEngine(this.audio);
    try {
      const en = localStorage.getItem(STORAGE_ENABLED);
      if (en === "0" || en === "false") this.enabled = false;
      const pb = localStorage.getItem(STORAGE_PLAYLIST_BADGES);
      if (pb === "0" || pb === "false") this.showPlaylistBadges = false;
    } catch {
      // ignore storage errors
    }
  }

  init(): void {
    this.recoverStuckMute();
    this.injectVolumeStyle();
    this.attachVolumeBarListeners();
    void this.bindSpotifyAudioSettings();
    void this.bindConnectApi();
    void this.refreshHealth();
    this.startHealthMonitor();

    Spicetify.Player.addEventListener("songchange", () => {
      void this.onSongChange();
    });
    Spicetify.Player.addEventListener("onplaypause", () => {
      this.syncPlayState();
    });
    Spicetify.Player.addEventListener("onprogress", () => {
      this.recordPlaybackTelemetry();
      this.syncProgress();
    });

    const restoreOnUnload = () => {
      if (this.didMuteSpotify && !this.userMuted && this.savedVolume > 0.001) {
        try {
          Spicetify.Player.setVolume(this.savedVolume);
          localStorage.removeItem(STORAGE_MUTED_BY_US);
        } catch {
          // ignore
        }
      }
    };
    window.addEventListener("beforeunload", restoreOnUnload);
    window.addEventListener("pagehide", restoreOnUnload);

    if (Spicetify.Player.data?.item) {
      void this.onSongChange();
    }
  }

  subscribeStatus(cb: (snap: PlayerStatusSnapshot) => void): () => void {
    this.statusListeners.add(cb);
    cb(this.getStatusSnapshot());
    return () => {
      this.statusListeners.delete(cb);
    };
  }

  subscribeListsChanged(cb: () => void): () => void {
    this.listListeners.add(cb);
    return () => {
      this.listListeners.delete(cb);
    };
  }

  notifyListsChanged(): void {
    for (const cb of this.listListeners) {
      try {
        cb();
      } catch {
        // ignore listener error
      }
    }
  }

  async onListsMutatedFromUi(affectedTrack?: { artist: string; title: string }): Promise<void> {
    if (affectedTrack) {
      const dummy: TrackInfo = {
        uri: "",
        artist: affectedTrack.artist,
        title: affectedTrack.title,
      };
      if (this.preloaded && isSameTrack(this.preloaded.track, dummy)) {
        this.prefetchedUris.delete(this.preloaded.uri);
        this.disposePreloaded();
      }
      this.notifyListsChanged();
      const current = extractCurrentTrack();
      if (current && isSameTrack(current, dummy) && this.enabled) {
        this.prefetchedUris.delete(current.uri);
        await this.onSongChange();
      }
      return;
    }
    this.disposePreloaded();
    this.prefetchedUris.clear();
    this.notifyListsChanged();
  }

  onCacheClearedFromUi(): void {
    this.disposePreloaded();
    this.prefetchedUris.clear();
    this.currentCacheVersion = null;
  }

  private rememberPrefetchedUri(uri: string): void {
    if (this.prefetchedUris.size >= 200) {
      const oldest = this.prefetchedUris.values().next().value;
      if (oldest !== undefined) {
        this.prefetchedUris.delete(oldest);
      }
    }
    this.prefetchedUris.add(uri);
  }

  getStatusSnapshot(): PlayerStatusSnapshot {
    const norm = this.engine.getNormalizationSettings();
    const cur = this.currentTrack ?? extractCurrentTrack();
    return {
      enabled: this.enabled,
      showPlaylistBadges: this.showPlaylistBadges,
      backendOnline: this.backendOnline,
      isReplacing: this.isReplacing,
      isBypassed: Boolean(this.bypassedUri && cur && this.bypassedUri === cur.uri),
      isRemoteDevice: this.isRemoteDevice,
      currentTrack: cur,
      matchedTitle: this.matchedTitle,
      matchedUrl: this.matchedUrl,
      source: this.matchedSource,
      isOverride: this.matchedIsOverride,
      cached: this.matchedCached,
      lufs: this.currentTrackLufs,
      targetLufs: norm.targetLufs,
      normalizeEnabled: norm.enabled,
      gainOffsetDb: readGainOffsetDb(),
    };
  }

  private emitStatus(): void {
    const snap = this.getStatusSnapshot();
    for (const cb of this.statusListeners) {
      try {
        cb(snap);
      } catch {
        // ignore listener error
      }
    }
  }

  isEnabled(): boolean {
    return this.enabled;
  }

  setEnabled(enabled: boolean): void {
    if (this.enabled === enabled) return;
    this.enabled = enabled;
    try {
      localStorage.setItem(STORAGE_ENABLED, enabled ? "1" : "0");
    } catch {
      // ignore
    }
    if (!enabled) {
      this.disposePreloaded();
      this.stopReplacement();
      this.emitStatus();
      return;
    }
    this.emitStatus();
    if (Spicetify.Player.data?.item) {
      void this.onSongChange();
    }
  }

  getShowPlaylistBadges(): boolean {
    return this.showPlaylistBadges;
  }

  setShowPlaylistBadges(show: boolean): void {
    if (this.showPlaylistBadges === show) return;
    this.showPlaylistBadges = show;
    try {
      localStorage.setItem(STORAGE_PLAYLIST_BADGES, show ? "1" : "0");
    } catch {
      // ignore
    }
    this.emitStatus();
    this.notifyListsChanged();
  }

  getGainOffsetDb(): number {
    return readGainOffsetDb();
  }

  setGainOffsetDb(db: number): number {
    const clamped = writeGainOffsetDb(db);
    this.engine.refreshOffset();
    if (this.outgoingEngine) {
      this.outgoingEngine.refreshOffset();
    }
    this.emitStatus();
    return clamped;
  }

  async refreshHealth(): Promise<boolean> {
    const health = await checkHealth();
    const online = health !== null;
    if (this.backendOnline !== online) {
      this.backendOnline = online;
      this.emitStatus();
      if (online && this.enabled && !this.isReplacing && Spicetify.Player.data?.item) {
        void this.onSongChange();
      }
    }
    return online;
  }

  async onBackendConfigUpdated(): Promise<boolean> {
    const online = await this.refreshHealth();
    this.notifyListsChanged();
    if (online && this.enabled && Spicetify.Player.data?.item) {
      await this.onSongChange();
    }
    return online;
  }

  private startHealthMonitor(): void {
    if (this.healthTimer !== null) return;
    this.healthTimer = window.setInterval(() => {
      if (!this.backendOnline) {
        void this.refreshHealth();
      }
    }, 15_000);
  }

  private async bindConnectApi(): Promise<void> {
    try {
      let api: any = Spicetify.Platform?.ConnectAPI;
      if (!api && Spicetify.Platform?.Registry?._map) {
        for (const [key, value] of Spicetify.Platform.Registry._map.entries()) {
          if (key?.description === "ConnectAPI") {
            api = value;
            break;
          }
        }
      }
      if (!api) return;
      this.connectApi = api;

      const updateRemoteState = (state: any) => {
        const remote = this.checkRemoteFromState(state);
        if (remote !== this.isRemoteDevice) {
          this.isRemoteDevice = remote;
          if (remote && this.isReplacing) {
            this.disposePreloaded();
            this.stopReplacement();
          } else if (!remote && this.enabled && !this.isReplacing && Spicetify.Player.data?.item) {
            void this.onSongChange();
          }
          this.emitStatus();
        }
      };

      if (typeof api.getState === "function") {
        updateRemoteState(await api.getState());
      } else if (api.state) {
        updateRemoteState(api.state);
      }

      if (typeof api.getEvents === "function") {
        const events = api.getEvents();
        events?.addListener?.("active_device_changed", (e: any) => updateRemoteState(e?.data ?? api.state));
        events?.addListener?.("devices_changed", (e: any) => updateRemoteState(e?.data ?? api.state));
      } else if (typeof api.addListener === "function") {
        api.addListener("UPDATE", (e: any) => updateRemoteState(e?.data ?? e));
      }
    } catch {
      // ignore ConnectAPI unavailability
    }
  }

  private checkRemoteFromState(state: any): boolean {
    if (!state) return false;
    const active = state.activeDevice ?? state.active_device;
    if (active) {
      if (active.is_local === false || active.isLocal === false || active.isActiveOnLocalDevice === false) {
        return true;
      }
      if (active.is_local === true || active.isLocal === true) {
        return false;
      }
    }
    if (state.isActiveOnLocalDevice === false || state.is_active_on_local_device === false) {
      return true;
    }
    return false;
  }

  private isPlayingRemotely(): boolean {
    try {
      if (this.connectApi) {
        if (this.connectApi.state && this.checkRemoteFromState(this.connectApi.state)) {
          this.isRemoteDevice = true;
          return true;
        }
        if (
          this.connectApi.activeDevice &&
          (this.connectApi.activeDevice.is_local === false || this.connectApi.activeDevice.isLocal === false)
        ) {
          this.isRemoteDevice = true;
          return true;
        }
      }
    } catch {
      // ignore
    }
    return this.isRemoteDevice;
  }

  async toggleBypassCurrentTrack(): Promise<void> {
    const track = extractCurrentTrack();
    if (!track) return;

    if (this.isReplacing) {
      this.bypassedUri = track.uri;
      this.stopReplacement();
      this.emitStatus();
      return;
    }

    if (this.bypassedUri === track.uri) {
      this.bypassedUri = null;
      this.emitStatus();
      await this.onSongChange();
    }
  }

  private getRepeatMode(): number {
    try {
      if (typeof Spicetify.Player.getRepeat === "function") {
        const rep = Spicetify.Player.getRepeat();
        if (typeof rep === "number" && Number.isFinite(rep)) return rep;
      }
      const dataRep = Spicetify.Player.data?.repeat;
      if (typeof dataRep === "number" && Number.isFinite(dataRep)) return dataRep;
      const apiRep = Spicetify.Platform?.PlayerAPI?._state?.repeat;
      if (typeof apiRep === "number" && Number.isFinite(apiRep)) return apiRep;
    } catch {
      // ignore
    }
    return 0;
  }

  private async bindSpotifyAudioSettings(allowRetry = true): Promise<void> {
    try {
      let settingsApi: any = Spicetify.Platform?.SettingsAPI;
      if (!settingsApi && Spicetify.Platform?.Registry?._map) {
        for (const [key, value] of Spicetify.Platform.Registry._map.entries()) {
          if (key?.description === "SettingsAPI") {
            settingsApi = value;
            break;
          }
        }
      }
      if (!settingsApi) {
        if (allowRetry && this.settingsRetryTimer === null) {
          this.settingsRetryTimer = window.setTimeout(() => {
            this.settingsRetryTimer = null;
            void this.bindSpotifyAudioSettings(false);
          }, 1500);
        }
      }

      const normalizeSetting = settingsApi?.quality?.normalizeVolume;
      const levelSetting = settingsApi?.quality?.volumeLevel;
      const crossfadeSetting = settingsApi?.playback?.audioCrossfade;
      const crossfadeMsSetting = settingsApi?.playback?.audioCrossfadeMs;
      const gaplessSetting = settingsApi?.playback?.gapless;
      const automixSetting = settingsApi?.playback?.automix;

      if (normalizeSetting || levelSetting) {
        let normalizeEnabled = true;
        let targetLufs = -14.0;
        const mapLevelToLufs = (level: unknown): number => {
          if (level === 0) return -23.0;
          if (level === 2) return -11.0;
          return -14.0;
        };
        const apply = () => {
          this.engine.setSpotifyNormalization(normalizeEnabled, targetLufs);
          if (this.outgoingEngine) {
            this.outgoingEngine.setSpotifyNormalization(normalizeEnabled, targetLufs);
          }
        };

        if (typeof normalizeSetting?.getValue === "function") {
          normalizeEnabled = Boolean(unwrapSettingValue(await normalizeSetting.getValue()));
        }
        if (typeof levelSetting?.getValue === "function") {
          targetLufs = mapLevelToLufs(unwrapSettingValue(await levelSetting.getValue()));
        }
        apply();

        if (typeof normalizeSetting?.subValue === "function") {
          normalizeSetting.subValue((val: unknown) => {
            normalizeEnabled = Boolean(unwrapSettingValue(val));
            apply();
          });
        }
        if (typeof levelSetting?.subValue === "function") {
          levelSetting.subValue((val: unknown) => {
            targetLufs = mapLevelToLufs(unwrapSettingValue(val));
            apply();
          });
        }
      }

      if (typeof crossfadeSetting?.getValue === "function") {
        this.crossfadeEnabled = Boolean(unwrapSettingValue(await crossfadeSetting.getValue()));
        this.crossfadeSettingKnown = true;
      }
      if (typeof crossfadeSetting?.subValue === "function") {
        crossfadeSetting.subValue((val: unknown) => {
          this.crossfadeEnabled = Boolean(unwrapSettingValue(val));
          this.crossfadeSettingKnown = true;
        });
      }

      const applyCrossfadeMs = (raw: unknown) => {
        const ms = Number(unwrapSettingValue(raw));
        this.crossfadeSec = Number.isFinite(ms) ? Math.max(0, Math.min(12, ms / 1000)) : 0;
        this.crossfadeSettingKnown = true;
      };
      if (typeof crossfadeMsSetting?.getValue === "function") {
        applyCrossfadeMs(await crossfadeMsSetting.getValue());
      }
      if (typeof crossfadeMsSetting?.subValue === "function") {
        crossfadeMsSetting.subValue((val: unknown) => {
          applyCrossfadeMs(val);
        });
      }

      if (!crossfadeSetting || !crossfadeMsSetting) {
        try {
          const prefs = await Spicetify.CosmosAsync?.get?.("sp://prefs/v1");
          if (prefs && typeof prefs === "object") {
            if (!crossfadeSetting) {
              const rawEn = prefs["audio.crossfade_v2"] ?? prefs["audio.crossfade.enabled"];
              if (rawEn !== undefined) {
                this.crossfadeEnabled = Boolean(unwrapSettingValue(rawEn));
                this.crossfadeSettingKnown = true;
              }
            }
            if (!crossfadeMsSetting) {
              const rawMs = prefs["audio.crossfade.time_v2"];
              if (rawMs !== undefined) {
                applyCrossfadeMs(rawMs);
              }
            }
          }
        } catch {
          // sp://prefs/v1 unavailable on this client build
        }
      }

      if (typeof gaplessSetting?.getValue === "function") {
        this.gaplessEnabled = Boolean(unwrapSettingValue(await gaplessSetting.getValue()));
      }
      if (typeof gaplessSetting?.subValue === "function") {
        gaplessSetting.subValue((val: unknown) => {
          this.gaplessEnabled = Boolean(unwrapSettingValue(val));
        });
      }

      if (typeof automixSetting?.getValue === "function") {
        this.automixEnabled = Boolean(unwrapSettingValue(await automixSetting.getValue()));
      }
      if (typeof automixSetting?.subValue === "function") {
        automixSetting.subValue((val: unknown) => {
          this.automixEnabled = Boolean(unwrapSettingValue(val));
        });
      }
    } catch {
      // keep Spotify default (-14 LUFS) when SettingsAPI is unavailable
    }
  }

  private injectVolumeStyle(): void {
    if (document.getElementById(STYLE_ID)) return;
    const style = document.createElement("style");
    style.id = STYLE_ID;
    style.textContent = `
      body.uncensor-replacing [data-testid="volume-bar"] [data-testid="progress-bar"] {
        --progress-bar-transform: var(--uncensor-vol-pct, 50%) !important;
      }
      body.uncensor-replacing:not(.uncensor-user-muted) [data-testid="volume-bar-toggle-mute-button"] svg:not(.uncensor-vol-icon) {
        display: none !important;
      }
    `;
    document.head.appendChild(style);
  }

  private attachVolumeBarListeners(): void {
    document.addEventListener(
      "click",
      (e) => {
        if (!this.didMuteSpotify) return;
        const target = e.target as Element | null;
        if (!target?.closest('[data-testid="volume-bar-toggle-mute-button"]')) return;
        e.preventDefault();
        e.stopImmediatePropagation();
        this.userMuted = !this.userMuted;
        if (!this.userMuted && this.savedVolume <= 0.001) {
          this.savedVolume = 0.5;
          this.persistSavedVolume(this.savedVolume);
        }
        this.applyAudioVolume();
        this.syncVolumeBarUi();
      },
      true
    );

    document.addEventListener(
      "wheel",
      (e) => {
        if (!this.didMuteSpotify) return;
        const target = e.target as Element | null;
        if (!target?.closest('[data-testid="volume-bar"]')) return;
        e.preventDefault();
        e.stopImmediatePropagation();
        const delta = e.deltaY < 0 || e.deltaX > 0 ? 0.05 : -0.05;
        this.setVirtualVolume(this.userMuted ? Math.max(0, delta) : this.savedVolume + delta);
      },
      { capture: true, passive: false }
    );

    document.addEventListener(
      "pointerdown",
      (e) => {
        if (!this.didMuteSpotify || e.button !== 0) return;
        const target = e.target as Element | null;
        const bar = target?.closest('[data-testid="volume-bar"]');
        if (!bar || target?.closest('[data-testid="volume-bar-toggle-mute-button"]')) return;
        const slider = bar.querySelector('[data-testid="progress-bar"]') ?? bar;
        e.preventDefault();
        e.stopImmediatePropagation();
        this.isDraggingVolume = true;
        this.updateVolumeFromPointer(e, bar, slider);
      },
      true
    );

    window.addEventListener(
      "pointermove",
      (e) => {
        if (!this.isDraggingVolume || !this.didMuteSpotify) return;
        const bar = document.querySelector('[data-testid="volume-bar"]');
        if (!bar) return;
        const slider = bar.querySelector('[data-testid="progress-bar"]') ?? bar;
        e.preventDefault();
        e.stopImmediatePropagation();
        this.updateVolumeFromPointer(e, bar, slider);
      },
      true
    );

    window.addEventListener(
      "pointerup",
      () => {
        this.isDraggingVolume = false;
      },
      true
    );
  }

  private updateVolumeFromPointer(e: PointerEvent, _bar: Element, slider: Element): void {
    const rect = slider.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const isVertical = rect.height > rect.width;
    const ratio = isVertical
      ? 1 - (e.clientY - rect.top) / rect.height
      : (e.clientX - rect.left) / rect.width;
    this.setVirtualVolume(ratio);
  }

  private setVirtualVolume(vol: number): void {
    const clamped = Math.max(0, Math.min(1, vol));
    if (clamped <= 0.001) {
      this.userMuted = true;
    } else {
      this.userMuted = false;
      this.savedVolume = clamped;
      this.persistSavedVolume(clamped);
    }
    this.applyAudioVolume();
    this.syncVolumeBarUi();
  }

  private persistSavedVolume(vol: number): void {
    try {
      localStorage.setItem(STORAGE_SAVED_VOL, String(vol));
    } catch {
      // ignore
    }
  }

  private syncVolumeBarUi(): void {
    const body = document.body;
    if (!body) return;

    if (!this.didMuteSpotify) {
      body.classList.remove("uncensor-replacing", "uncensor-user-muted");
      document.documentElement.style.removeProperty("--uncensor-vol-pct");
      document.querySelectorAll(".uncensor-vol-icon").forEach((el) => el.remove());
      return;
    }

    const effective = this.userMuted ? 0 : this.savedVolume;
    const pct = `${(effective * 100).toFixed(2)}%`;
    document.documentElement.style.setProperty("--uncensor-vol-pct", pct);
    body.classList.add("uncensor-replacing");
    body.classList.toggle("uncensor-user-muted", this.userMuted);

    const btn = document.querySelector('[data-testid="volume-bar-toggle-mute-button"]');
    if (!btn) return;

    const existing = btn.querySelector<SVGSVGElement>("svg.uncensor-vol-icon");
    if (this.userMuted) {
      existing?.remove();
      return;
    }

    const paths = effective >= 0.66 ? ICON_HIGH : effective >= 0.33 ? ICON_MED : ICON_LOW;
    if (existing) {
      if (existing.innerHTML !== paths) {
        existing.innerHTML = paths;
      }
      return;
    }

    const icon = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    icon.setAttribute("class", "uncensor-vol-icon");
    icon.setAttribute("viewBox", "0 0 16 16");
    icon.setAttribute("width", "16");
    icon.setAttribute("height", "16");
    icon.setAttribute("fill", "currentColor");
    icon.setAttribute("aria-hidden", "true");
    icon.innerHTML = paths;
    btn.appendChild(icon);
  }

  private setSpotifyVolumeRaw(vol: number): void {
    this.lastSpotifyVolSetAtMs = Date.now();
    Spicetify.Player.setVolume(Math.max(0, Math.min(1, vol)));
  }

  private clearRecoverTimers(): void {
    for (const id of this.recoverTimers) {
      clearTimeout(id);
    }
    this.recoverTimers = [];
  }

  private recoverStuckMute(): void {
    try {
      const wasMutedByUs = localStorage.getItem(STORAGE_MUTED_BY_US) === "1";
      const storedVolRaw = localStorage.getItem(STORAGE_SAVED_VOL);
      const storedVol = storedVolRaw ? Number.parseFloat(storedVolRaw) : NaN;
      if (Number.isFinite(storedVol) && storedVol > 0.001 && storedVol <= 1) {
        this.savedVolume = storedVol;
      }
      if (!wasMutedByUs) return;

      this.lastRestoredAtMs = Date.now();
      const targetVol = this.savedVolume;
      const attemptRestore = (isFinal: boolean) => {
        if (this.didMuteSpotify) return;
        const cur = Spicetify.Player.getVolume();
        if (cur <= 0.001) {
          this.setSpotifyVolumeRaw(targetVol);
        }
        if (isFinal || Spicetify.Player.getVolume() > 0.001) {
          try {
            localStorage.removeItem(STORAGE_MUTED_BY_US);
          } catch {
            // ignore
          }
        }
      };

      attemptRestore(false);
      this.clearRecoverTimers();
      this.recoverTimers.push(window.setTimeout(() => attemptRestore(false), 350));
      this.recoverTimers.push(window.setTimeout(() => attemptRestore(true), 1500));
    } catch {
      // ignore storage access errors
    }
  }

  private muteSpotify(): void {
    this.clearRecoverTimers();
    const now = Date.now();
    if (!this.didMuteSpotify) {
      const currentVol = Spicetify.Player.getVolume();
      const volIsFresh =
        now - this.lastSpotifyVolSetAtMs > 500 && now - this.lastRestoredAtMs > 500;
      if (currentVol > 0.001 && volIsFresh) {
        this.savedVolume = currentVol;
        this.userMuted = false;
        this.persistSavedVolume(currentVol);
      } else if (
        currentVol <= 0.001 &&
        now - this.lastRestoredAtMs > 2500 &&
        now - this.lastSpotifyVolSetAtMs > 2500 &&
        typeof Spicetify.Player.getMute === "function" &&
        Spicetify.Player.getMute() === true
      ) {
        this.userMuted = true;
      }
      this.didMuteSpotify = true;
      try {
        localStorage.setItem(STORAGE_MUTED_BY_US, "1");
      } catch {
        // ignore
      }
    }
    if (!this.isFadingSpotifyVolume) {
      this.setSpotifyVolumeRaw(0);
    }
    this.syncVolumeBarUi();
  }

  private restoreSpotifyVolume(): void {
    if (!this.didMuteSpotify) return;
    this.didMuteSpotify = false;
    this.isDraggingVolume = false;
    this.lastRestoredAtMs = Date.now();
    try {
      localStorage.removeItem(STORAGE_MUTED_BY_US);
    } catch {
      // ignore
    }
    this.syncVolumeBarUi();
    if (!this.userMuted && this.savedVolume > 0.001) {
      const restoreTo = this.savedVolume;
      this.setSpotifyVolumeRaw(restoreTo);
      window.setTimeout(() => {
        if (!this.didMuteSpotify && !this.userMuted && Spicetify.Player.getVolume() <= 0.001) {
          this.setSpotifyVolumeRaw(restoreTo);
        }
      }, 180);
    }
  }

  private applyAudioVolume(): void {
    this.engine.setVolume(this.savedVolume, this.userMuted);
    if (this.outgoingEngine) {
      this.outgoingEngine.setVolume(this.savedVolume, this.userMuted);
    }
  }

  private getSpotifyDurationSec(): number {
    try {
      const durMs =
        typeof Spicetify.Player.getDuration === "function"
          ? Spicetify.Player.getDuration()
          : Spicetify.Player.data?.item?.duration?.milliseconds ?? 0;
      return Number.isFinite(durMs) && durMs > 0 ? durMs / 1000 : 0;
    } catch {
      return 0;
    }
  }

  private recordPlaybackTelemetry(): void {
    const uri = Spicetify.Player.data?.item?.uri;
    if (!uri) return;
    const rawSec = Spicetify.Player.getProgress() / 1000;
    if (!Number.isFinite(rawSec)) return;
    const clampedSec = Math.max(0, rawSec);
    const durSec = this.getSpotifyDurationSec();
    const now = Date.now();
    const playing = Spicetify.Player.isPlaying();

    if (this.currTelemetry && this.currTelemetry.uri !== uri) {
      this.prevTelemetry = this.currTelemetry;
      this.prevSameUriProgressSec = null;
      this.prevSameUriAtMs = 0;
    } else if (this.currTelemetry && this.currTelemetry.uri === uri) {
      if (clampedSec < this.currTelemetry.progressSec - 3.0) {
        this.prevSameUriProgressSec = this.currTelemetry.progressSec;
        this.prevSameUriAtMs = this.currTelemetry.atMs;
      } else if (
        this.prevSameUriProgressSec !== null &&
        clampedSec >= this.currTelemetry.progressSec - 0.5 &&
        now - this.prevSameUriAtMs > 1500
      ) {
        this.prevSameUriProgressSec = null;
        this.prevSameUriAtMs = 0;
      }
    }

    this.currTelemetry = {
      uri,
      progressSec: clampedSec,
      durationSec: durSec,
      atMs: now,
      playing,
    };
  }

  private estimateSpotifyRemainingSec(uri: string | null): number | null {
    if (!uri) return null;
    const sample =
      this.currTelemetry?.uri === uri
        ? this.currTelemetry
        : this.prevTelemetry?.uri === uri
          ? this.prevTelemetry
          : null;
    if (!sample || sample.durationSec <= 1 || !sample.playing) return null;
    const elapsedSec = Math.max(0, (Date.now() - sample.atMs) / 1000);
    if (elapsedSec >= 15) return null;
    return sample.durationSec - (sample.progressSec + elapsedSec);
  }

  private getOutgoingAudioRemainingSec(): number | null {
    if (
      this.isReplacing &&
      Number.isFinite(this.audio.duration) &&
      this.audio.duration > 1 &&
      !this.audio.paused
    ) {
      return Math.max(0, this.audio.duration - this.audio.currentTime);
    }
    return null;
  }

  private computeNaturalFadeSec(spotifyRemainingSec: number | null): number {
    if (!this.crossfadeEnabled || this.crossfadeSec < 0.5) return 0;
    if (
      spotifyRemainingSec === null ||
      spotifyRemainingSec < 0.6 ||
      spotifyRemainingSec > this.crossfadeSec + 2.5
    ) {
      return 0;
    }
    return Math.min(this.crossfadeSec, Math.max(0.5, spotifyRemainingSec));
  }

  private computeOutDurationSec(fadeSec: number, outgoingAudioRemainingSec: number | null): number {
    if (fadeSec <= 0) return 0;
    if (outgoingAudioRemainingSec !== null && outgoingAudioRemainingSec > 0.25) {
      return Math.min(fadeSec, Math.max(0.3, outgoingAudioRemainingSec - 0.05));
    }
    return fadeSec;
  }

  private getSafeInitialStartSec(
    isNaturalTransition: boolean,
    track: TrackInfo,
    prevUri: string | null
  ): number {
    const rawSec = Spicetify.Player.getProgress() / 1000;
    if (!Number.isFinite(rawSec) || rawSec <= 0.25) return 0;
    if (isNaturalTransition && rawSec > 3.0) return 0;
    const trackDurSec =
      track.durationMs && track.durationMs > 1000
        ? track.durationMs / 1000
        : this.getSpotifyDurationSec();
    if (trackDurSec > 2 && rawSec >= trackDurSec - 1.5) return 0;
    if (prevUri && prevUri !== track.uri) {
      const prevSample =
        this.prevTelemetry?.uri === prevUri
          ? this.prevTelemetry
          : this.currTelemetry?.uri === prevUri
            ? this.currTelemetry
            : null;
      if (prevSample && rawSec > 3.0 && Math.abs(rawSec - prevSample.progressSec) < 3.0) {
        return 0;
      }
    }
    return rawSec;
  }

  private disposePreloaded(): void {
    if (this.preloadAbort) {
      this.preloadAbort.abort();
      this.preloadAbort = null;
    }
    if (this.preloaded) {
      this.preloaded.audio.onloadedmetadata = null;
      this.preloaded.audio.oncanplay = null;
      this.preloaded.audio.onerror = null;
      this.preloaded.audio.pause();
      this.preloaded.audio.removeAttribute("src");
      this.preloaded.audio.load();
      disposeAudioElement(this.preloaded.audio);
      this.preloaded = null;
    }
  }

  private stopCrossfade(snapIncomingFull = true): void {
    if (this.crossfadeTimer !== null) {
      clearInterval(this.crossfadeTimer);
      this.crossfadeTimer = null;
    }
    if (this.outgoingAbortControllerSafe()) {
      this.outgoingMseAbort?.abort();
      this.outgoingMseAbort = null;
    }
    if (this.outgoingMseObjectUrl) {
      URL.revokeObjectURL(this.outgoingMseObjectUrl);
      this.outgoingMseObjectUrl = null;
    }
    if (this.outgoingEngine) {
      this.outgoingEngine.dispose();
      this.outgoingEngine = null;
    }
    if (this.outgoingAudio) {
      disposeAudioElement(this.outgoingAudio);
      this.outgoingAudio.pause();
      this.outgoingAudio.removeAttribute("src");
      this.outgoingAudio.load();
      this.outgoingAudio = null;
    }
    if (snapIncomingFull) {
      this.engine.setFadeMultiplier(1);
    }
    this.crossfadeSpotifyDirection = "none";
    this.crossfadeLastSpotifySec = null;
    this.crossfadeLastSpotifyAtMs = 0;

    if (this.isFadingSpotifyVolume) {
      this.isFadingSpotifyVolume = false;
      if (!this.isReplacing && this.didMuteSpotify) {
        this.restoreSpotifyVolume();
      } else if (this.didMuteSpotify && this.isReplacing) {
        this.setSpotifyVolumeRaw(0);
      }
    }
  }

  private outgoingAbortControllerSafe(): boolean {
    return this.outgoingMseAbort !== null;
  }

  private detachCurrentToOutgoing(): void {
    this.stopCrossfade(false);

    this.outgoingAudio = this.audio;
    this.outgoingMseObjectUrl = this.mseObjectUrl;
    this.outgoingMseAbort = this.mseAbort;
    this.mseObjectUrl = null;
    this.mseAbort = null;
    this.mse = null;
    this.mseEnded = false;
    this.isMseMode = false;

    const outgoingEngine = new AudioEngine(this.outgoingAudio);
    const norm = this.engine.getNormalizationSettings();
    outgoingEngine.setSpotifyNormalization(norm.enabled, norm.targetLufs);
    outgoingEngine.setTrackLufs(this.currentTrackLufs ?? -7.5);
    outgoingEngine.setFadeMultiplier(1);
    outgoingEngine.setVolume(this.savedVolume, this.userMuted);
    this.outgoingEngine = outgoingEngine;

    const freshAudio = new Audio();
    freshAudio.preload = "auto";
    freshAudio.crossOrigin = "anonymous";
    this.audio = freshAudio;
    this.engine.setAudioElement(freshAudio);
  }

  private startCrossfadeLoop(opts: {
    durationSec: number;
    outDurationSec?: number;
    fadeOutAudio: boolean;
    fadeInAudio: boolean;
    spotifyFade: "none" | "in" | "out";
    waitForIncomingAudio?: boolean;
    onDone?: () => void;
  }): void {
    if (this.crossfadeTimer !== null) {
      clearInterval(this.crossfadeTimer);
      this.crossfadeTimer = null;
    }

    const totalInMs = Math.max(150, Math.round(opts.durationSec * 1000));
    const totalOutMs = Math.max(
      150,
      Math.round((opts.outDurationSec ?? opts.durationSec) * 1000)
    );
    let outElapsedMs = 0;
    let inElapsedMs = 0;
    let inStarted = !opts.waitForIncomingAudio;
    let inEffectiveTotalMs = totalInMs;
    let lastTickMs = Date.now();
    let lastSentSpotifyVol: number | null = null;

    this.crossfadeSpotifyDirection = opts.spotifyFade;
    this.crossfadeStartedAtMs = lastTickMs;
    this.crossfadeLastSpotifySec = null;
    this.crossfadeLastSpotifyAtMs = 0;

    if (opts.fadeInAudio) {
      this.engine.setFadeMultiplier(0, true);
    }
    if (opts.spotifyFade !== "none") {
      this.isFadingSpotifyVolume = true;
    }

    const sendSpotifyVol = (vol: number, force: boolean) => {
      const clamped = Math.max(0, Math.min(1, vol));
      if (!force && lastSentSpotifyVol !== null && Math.abs(clamped - lastSentSpotifyVol) < 0.005) {
        return;
      }
      lastSentSpotifyVol = clamped;
      this.setSpotifyVolumeRaw(clamped);
    };

    const step = (outP: number, inP: number, forceVol: boolean) => {
      const op = Math.max(0, Math.min(1, outP));
      const ip = Math.max(0, Math.min(1, inP));
      const outMult = Math.cos(op * Math.PI * 0.5);
      const inMult = Math.sin(ip * Math.PI * 0.5);

      if (opts.fadeOutAudio && this.outgoingEngine) {
        this.outgoingEngine.setFadeMultiplier(outMult);
      }
      if (opts.fadeInAudio) {
        this.engine.setFadeMultiplier(inMult);
      }
      if (opts.spotifyFade === "out") {
        const volMult = 1 - smoothstep(0.05, 0.85, op);
        const vol = this.userMuted ? 0 : computeSpotifyFadeSlider(this.savedVolume, volMult);
        sendSpotifyVol(vol, forceVol);
      } else if (opts.spotifyFade === "in") {
        const volMult = smoothstep(0.15, 0.95, ip);
        const vol = this.userMuted ? 0 : computeSpotifyFadeSlider(this.savedVolume, volMult);
        sendSpotifyVol(vol, forceVol);
      }
    };

    step(0, 0, true);

    this.crossfadeTimer = window.setInterval(() => {
      const now = Date.now();
      const dt = Math.max(0, now - lastTickMs);
      lastTickMs = now;
      if (Spicetify.Player.isPlaying()) {
        outElapsedMs += dt;
        if (!inStarted) {
          const incomingReady =
            (opts.fadeInAudio && this.audio.readyState >= 2 && !this.audio.paused) ||
            !this.isReplacing ||
            outElapsedMs >= Math.max(totalOutMs, totalInMs) + 4000;
          if (incomingReady) {
            inStarted = true;
            inEffectiveTotalMs = Math.max(300, totalInMs - outElapsedMs);
          }
        }
        if (inStarted) {
          inElapsedMs += dt;
        }
      }
      const outP = outElapsedMs / totalOutMs;
      const inP = inStarted ? inElapsedMs / inEffectiveTotalMs : 0;
      const outDone = outP >= 1;
      const inDone = inP >= 1 || (!this.isReplacing && opts.fadeInAudio && outDone);
      step(outP, inDone ? 1 : inP, outDone && inDone);

      if (outDone && inDone) {
        if (this.crossfadeTimer !== null) {
          clearInterval(this.crossfadeTimer);
          this.crossfadeTimer = null;
        }
        if (this.outgoingMseAbort) {
          this.outgoingMseAbort.abort();
          this.outgoingMseAbort = null;
        }
        if (this.outgoingMseObjectUrl) {
          URL.revokeObjectURL(this.outgoingMseObjectUrl);
          this.outgoingMseObjectUrl = null;
        }
        if (this.outgoingEngine) {
          this.outgoingEngine.dispose();
          this.outgoingEngine = null;
        }
        if (this.outgoingAudio) {
          disposeAudioElement(this.outgoingAudio);
          this.outgoingAudio.pause();
          this.outgoingAudio.removeAttribute("src");
          this.outgoingAudio.load();
          this.outgoingAudio = null;
        }
        this.engine.setFadeMultiplier(1);
        this.isFadingSpotifyVolume = false;
        this.crossfadeSpotifyDirection = "none";
        this.crossfadeLastSpotifySec = null;
        this.crossfadeLastSpotifyAtMs = 0;

        if (opts.spotifyFade === "out") {
          this.setSpotifyVolumeRaw(0);
        }
        opts.onDone?.();
      }
    }, 25);
  }

  private performSelfCrossfade(fadeSec: number, spotifySec: number): void {
    if (!this.isReplacing || !this.currentTrack) return;
    const track = this.currentTrack;
    const isLocal = this.matchedSource === "local";
    const lufs = this.currentTrackLufs;
    const outDurationSec = this.computeOutDurationSec(fadeSec, this.getOutgoingAudioRemainingSec());
    const gen = ++this.generation;
    this.lastSelfCrossfadeAtMs = Date.now();
    this.lastSongChangeAtMs = this.lastSelfCrossfadeAtMs;

    this.detachCurrentToOutgoing();

    this.pendingSeekTargetSec = null;
    this.lastSeekTargetSec = 0;
    this.lastSeekAtMs = Date.now();
    this.streamOffsetSec = 0;
    this.isLegacyLiveMode = false;
    this.isSeekableAudio = true;
    this.isMseMode = false;

    const targetStartSec = Number.isFinite(spotifySec) && spotifySec > 0.25 ? spotifySec : 0;

    if (this.preloaded && this.preloaded.uri === track.uri && this.preloaded.ready) {
      const pre = this.preloaded;
      this.preloaded = null;
      if (this.preloadAbort) {
        this.preloadAbort.abort();
        this.preloadAbort = null;
      }
      pre.audio.onloadedmetadata = null;
      pre.audio.oncanplay = null;
      pre.audio.onerror = null;

      this.engine.setFadeMultiplier(0, true);
      this.audio = pre.audio;
      this.engine.setAudioElement(this.audio, true);
      this.engine.setTrackLufs(lufs ?? pre.lufs ?? -7.5);
      this.currentTrackLufs = lufs ?? pre.lufs;

      this.audio.onerror = () => {
        this.audio.onerror = null;
        if (gen !== this.generation || !this.isReplacing) return;
        const rawSec = Spicetify.Player.getProgress() / 1000;
        const curSec = Number.isFinite(rawSec) && rawSec > 0 ? rawSec : 0;
        this.connectLegacyLiveStream(track, curSec, true);
      };

      if (targetStartSec > 0.25) {
        try {
          this.audio.currentTime = targetStartSec;
        } catch {
          // ignore
        }
      }
      this.applyAudioVolume();
      this.syncPlayState();
      this.startCrossfadeLoop({
        durationSec: fadeSec,
        outDurationSec,
        fadeOutAudio: true,
        fadeInAudio: true,
        spotifyFade: "none",
        waitForIncomingAudio: false,
      });
    } else {
      this.engine.setFadeMultiplier(0, true);
      this.engine.setAudioElement(this.audio, true);
      this.engine.setTrackLufs(lufs ?? -7.5);

      let completed = false;
      const onReady = () => {
        if (completed) return;
        completed = true;
        this.audio.onloadedmetadata = null;
        this.audio.oncanplay = null;
        if (gen !== this.generation || !this.isReplacing) return;
        if (targetStartSec > 0.25) {
          try {
            const dur = this.audio.duration;
            this.audio.currentTime =
              Number.isFinite(dur) && dur > 0.25
                ? Math.min(targetStartSec, dur - 0.25)
                : targetStartSec;
          } catch {
            // ignore
          }
        }
        this.applyAudioVolume();
        this.syncPlayState();
      };

      this.audio.onerror = () => {
        this.audio.onerror = null;
        if (gen !== this.generation || !this.isReplacing) return;
        const rawSec = Spicetify.Player.getProgress() / 1000;
        const curSec = Number.isFinite(rawSec) && rawSec > 0 ? rawSec : 0;
        this.connectLegacyLiveStream(track, curSec, true);
      };

      this.audio.src = isLocal
        ? getStreamUrl(track.artist, track.title)
        : getCachedAudioUrl(
            track.artist,
            track.title,
            undefined,
            this.currentCacheVersion,
            track.durationMs
          );
      if (this.audio.readyState >= 1) {
        onReady();
      } else {
        this.audio.onloadedmetadata = onReady;
        this.audio.oncanplay = onReady;
      }

      this.startCrossfadeLoop({
        durationSec: fadeSec,
        outDurationSec,
        fadeOutAudio: true,
        fadeInAudio: true,
        spotifyFade: "none",
        waitForIncomingAudio: true,
      });
    }

    this.schedulePrefetchNext();
  }

  private cleanupMse(): void {
    if (this.mseAbort) {
      this.mseAbort.abort();
      this.mseAbort = null;
    }
    if (this.mseObjectUrl) {
      URL.revokeObjectURL(this.mseObjectUrl);
      this.mseObjectUrl = null;
    }
    this.mse = null;
    this.mseEnded = false;
    this.isMseMode = false;
  }

  private canUseMseAudio(durationSec?: number | null): boolean {
    if (typeof MediaSource === "undefined" || typeof MediaSource.isTypeSupported !== "function") {
      return false;
    }
    if (!MediaSource.isTypeSupported("audio/mpeg")) {
      return false;
    }
    return durationSec == null || durationSec <= 420;
  }

  private getBufferedEnd(): number {
    let maxEnd = 0;
    try {
      for (let i = 0; i < this.audio.buffered.length; i++) {
        const end = this.audio.buffered.end(i);
        if (end > maxEnd) maxEnd = end;
      }
    } catch {
      // ignore buffered inspection error
    }
    return maxEnd;
  }

  private isTimeBuffered(sec: number): boolean {
    try {
      for (let i = 0; i < this.audio.buffered.length; i++) {
        const start = this.audio.buffered.start(i);
        const end = this.audio.buffered.end(i);
        if (sec >= start - 0.1 && sec <= end + 0.1) {
          return true;
        }
      }
    } catch {
      // ignore
    }
    return false;
  }

  private async onSongChange(): Promise<void> {
    const songChangeStartMs = Date.now();
    const wasHolding = this.isHoldingPlayback;
    const wasReplacing = this.isReplacing;
    const wasAudioPlaying = wasReplacing && !this.audio.paused;
    const prevUri = this.activeUri ?? this.currTelemetry?.uri ?? null;
    const track = extractCurrentTrack();

    const spotifyRemainingSec = this.estimateSpotifyRemainingSec(prevUri);
    const outgoingAudioRemainingSec = this.getOutgoingAudioRemainingSec();

    if (track && wasReplacing && track.uri === this.activeUri) {
      const spotifySec = Spicetify.Player.getProgress() / 1000;
      const currentPos =
        !this.isMseMode && !this.isSeekableAudio
          ? this.streamOffsetSec + this.audio.currentTime
          : this.audio.currentTime;
      if (Number.isFinite(spotifySec) && spotifySec > 2.5 && Math.abs(currentPos - spotifySec) < 2.0) {
        return;
      }
      if (Number.isFinite(spotifySec) && spotifySec <= 2.5) {
        const preJumpSec =
          this.prevSameUriProgressSec ??
          (this.currTelemetry?.uri === track.uri && this.currTelemetry.progressSec > 5
            ? this.currTelemetry.progressSec
            : this.audio.currentTime > 5
              ? this.audio.currentTime
              : null);
        const durSec = this.getSpotifyDurationSec();
        const preJumpRemaining =
          preJumpSec !== null && durSec > 1 ? durSec - preJumpSec : spotifyRemainingSec;
        const repeatFadeSec = this.computeNaturalFadeSec(preJumpRemaining);
        const rep = this.getRepeatMode();
        const isLoopingSameTrack =
          rep === 2 || (rep === 1 && (Spicetify.Queue?.nextTracks?.length ?? 0) <= 1);
        if (
          isLoopingSameTrack &&
          wasAudioPlaying &&
          repeatFadeSec >= 0.5 &&
          Date.now() - this.lastSelfCrossfadeAtMs > 2000
        ) {
          this.prevSameUriProgressSec = null;
          this.performSelfCrossfade(repeatFadeSec, spotifySec);
          return;
        }
        if (this.isSeekableAudio && !this.isLegacyLiveMode) {
          this.prevSameUriProgressSec = null;
          this.lastSeekAtMs = Date.now();
          this.lastSeekTargetSec = Math.max(0, spotifySec);
          try {
            this.audio.currentTime = Math.max(0, spotifySec);
          } catch {
            // ignore
          }
          this.syncPlayState();
          return;
        }
      }
    }

    this.lastSongChangeAtMs = songChangeStartMs;
    this.stopCrossfade(false);

    const fadeSec = this.computeNaturalFadeSec(spotifyRemainingSec);
    const outDurationSec = this.computeOutDurationSec(fadeSec, outgoingAudioRemainingSec);
    const isNaturalCrossfade = fadeSec >= 0.5;
    const isNaturalTransition =
      isNaturalCrossfade || (spotifyRemainingSec !== null && spotifyRemainingSec <= 2.5);

    if (isNaturalCrossfade && wasAudioPlaying) {
      this.detachCurrentToOutgoing();
      this.stopReplacement({ keepMuted: true, keepOutgoing: true });
    } else {
      this.stopReplacement();
    }

    if (
      !this.didMuteSpotify &&
      !this.isFadingSpotifyVolume &&
      Date.now() - this.lastRestoredAtMs > 600 &&
      Date.now() - this.lastSpotifyVolSetAtMs > 600
    ) {
      const vol = Spicetify.Player.getVolume();
      if (vol > 0.001) {
        this.savedVolume = vol;
        this.userMuted = false;
        this.persistSavedVolume(vol);
      }
    }

    const reqGen = this.generation;
    if (!track) {
      this.stopCrossfade(true);
      this.restoreSpotifyVolume();
      this.emitStatus();
      return;
    }
    if (this.bypassedUri && this.bypassedUri !== track.uri) {
      this.bypassedUri = null;
    }
    if (!this.enabled || this.isPlayingRemotely() || this.bypassedUri === track.uri) {
      this.disposePreloaded();
      this.stopCrossfade(true);
      this.restoreSpotifyVolume();
      if (wasHolding && !Spicetify.Player.isPlaying()) {
        try {
          Spicetify.Player.play();
        } catch {
          // ignore
        }
      }
      this.emitStatus();
      return;
    }

    this.activeUri = track.uri;
    const safeStartSec = this.getSafeInitialStartSec(isNaturalTransition, track, prevUri);
    this.recordPlaybackTelemetry();

    const controller = new AbortController();
    this.activeAbort = controller;

    const isOneTime = this.oneTimeTarget !== null && isSameTrack(this.oneTimeTarget, track);
    if (isOneTime) {
      this.oneTimeTarget = null;
      this.disposePreloaded();
      if (this.outgoingAudio && fadeSec > 0) {
        this.engine.setFadeMultiplier(0, true);
        this.startCrossfadeLoop({
          durationSec: fadeSec,
          outDurationSec,
          fadeOutAudio: true,
          fadeInAudio: true,
          spotifyFade: "none",
          waitForIncomingAudio: true,
        });
      } else {
        this.engine.setFadeMultiplier(1);
        this.beginPlaybackHold(reqGen);
      }
      await this.startLiveReplacement(track, reqGen, controller.signal, safeStartSec);
      this.schedulePrefetchNext();
      return;
    }

    if (this.preloaded && this.preloaded.uri === track.uri && this.preloaded.ready) {
      const pre = this.preloaded;
      this.preloaded = null;
      if (this.preloadAbort) {
        this.preloadAbort.abort();
        this.preloadAbort = null;
      }

      pre.audio.onloadedmetadata = null;
      pre.audio.oncanplay = null;
      pre.audio.onerror = null;

      const willFadeIn =
        (this.outgoingAudio !== null && fadeSec > 0) ||
        (!wasReplacing && isNaturalCrossfade && fadeSec > 0);
      if (willFadeIn) {
        this.engine.setFadeMultiplier(0, true);
      } else {
        this.engine.setFadeMultiplier(1, true);
      }

      this.audio = pre.audio;
      this.engine.setAudioElement(this.audio, willFadeIn);
      this.currentTrack = track;
      this.isReplacing = true;
      this.isLegacyLiveMode = false;
      this.isSeekableAudio = true;
      this.isMseMode = false;
      this.streamOffsetSec = 0;
      this.lastSeekAtMs = Date.now();
      this.lastSeekTargetSec = safeStartSec;
      this.currentTrackLufs = pre.lufs;
      this.matchedTitle = pre.matchedTitle ?? track.title;
      this.matchedUrl = pre.matchedUrl ?? null;
      this.matchedSource = pre.isLocal ? "local" : "cache";
      this.matchedIsOverride = pre.isOverride ?? false;
      this.matchedCached = true;
      this.currentCacheVersion = pre.cacheVersion ?? null;
      this.engine.setTrackLufs(pre.lufs ?? -7.5);
      if (pre.lufs === null) {
        void fetchLoudness(track.artist, track.title, pre.isLocal, controller.signal).then(
          (measured) => {
            if (measured !== null && !controller.signal.aborted && this.isReplacing && this.activeUri === track.uri) {
              this.currentTrackLufs = measured;
              this.engine.setTrackLufs(measured);
              this.emitStatus();
            }
          }
        );
      }

      this.audio.onerror = () => {
        this.audio.onerror = null;
        if (reqGen !== this.generation || !this.isReplacing) return;
        const rawSec = Spicetify.Player.getProgress() / 1000;
        const curSec = Number.isFinite(rawSec) && rawSec > 0 ? rawSec : 0;
        this.connectLegacyLiveStream(track, curSec, true);
      };

      if (safeStartSec > 0.25) {
        try {
          this.audio.currentTime = safeStartSec;
        } catch {
          // ignore
        }
      }

      if (this.outgoingAudio && fadeSec > 0) {
        this.muteSpotify();
        this.applyAudioVolume();
        this.syncPlayState();
        this.startCrossfadeLoop({
          durationSec: fadeSec,
          outDurationSec,
          fadeOutAudio: true,
          fadeInAudio: true,
          spotifyFade: "none",
          waitForIncomingAudio: false,
        });
      } else if (!wasReplacing && isNaturalCrossfade && fadeSec > 0) {
        this.didMuteSpotify = true;
        this.isFadingSpotifyVolume = true;
        try {
          localStorage.setItem(STORAGE_MUTED_BY_US, "1");
        } catch {
          // ignore
        }
        this.syncVolumeBarUi();
        this.applyAudioVolume();
        this.syncPlayState();
        this.startCrossfadeLoop({
          durationSec: fadeSec,
          outDurationSec,
          fadeOutAudio: false,
          fadeInAudio: true,
          spotifyFade: "out",
          waitForIncomingAudio: false,
        });
      } else {
        this.muteSpotify();
        this.applyAudioVolume();
        this.syncPlayState();
      }

      this.startSyncLoop();
      this.schedulePrefetchNext();
      this.emitStatus();
      return;
    }

    if (this.preloaded && this.preloaded.uri !== track.uri) {
      this.disposePreloaded();
    }

    const status = await checkTrack(track.artist, track.title, controller.signal);
    const onlineNow = status !== null;
    if (this.backendOnline !== onlineNow && !controller.signal.aborted) {
      this.backendOnline = onlineNow;
    }
    if (
      controller.signal.aborted ||
      reqGen !== this.generation ||
      extractCurrentTrack()?.uri !== track.uri
    ) {
      this.emitStatus();
      return;
    }

    this.schedulePrefetchNext();

    if (!status || !status.is_censored) {
      const elapsedAfterCheckSec = Math.max(0, (Date.now() - songChangeStartMs) / 1000);
      const remFadeSec = fadeSec - elapsedAfterCheckSec;
      const remOutSec = outDurationSec - elapsedAfterCheckSec;
      if (this.outgoingAudio && remFadeSec >= 0.35) {
        this.didMuteSpotify = true;
        this.isFadingSpotifyVolume = true;
        this.syncVolumeBarUi();
        this.startCrossfadeLoop({
          durationSec: remFadeSec,
          outDurationSec: Math.max(0.3, remOutSec),
          fadeOutAudio: true,
          fadeInAudio: false,
          spotifyFade: "in",
          onDone: () => {
            this.restoreSpotifyVolume();
          },
        });
      } else {
        this.stopCrossfade(true);
        this.restoreSpotifyVolume();
      }
      if (wasHolding && !Spicetify.Player.isPlaying()) {
        try {
          Spicetify.Player.play();
        } catch {
          // ignore
        }
      }
      this.emitStatus();
      return;
    }

    const postCheckStartSec = this.getSafeInitialStartSec(isNaturalTransition, track, prevUri);

    if (status.local_file_exists && !status.has_override) {
      if (this.outgoingAudio && fadeSec > 0) {
        this.engine.setFadeMultiplier(0, true);
        this.startLocalReplacement(track, reqGen, true, postCheckStartSec);
        this.startCrossfadeLoop({
          durationSec: fadeSec,
          outDurationSec,
          fadeOutAudio: true,
          fadeInAudio: true,
          spotifyFade: "none",
          waitForIncomingAudio: true,
        });
      } else if (!wasReplacing && isNaturalCrossfade && fadeSec > 0) {
        this.didMuteSpotify = true;
        this.isFadingSpotifyVolume = true;
        try {
          localStorage.setItem(STORAGE_MUTED_BY_US, "1");
        } catch {
          // ignore
        }
        this.syncVolumeBarUi();
        this.engine.setFadeMultiplier(0, true);
        this.startLocalReplacement(track, reqGen, true, postCheckStartSec);
        this.startCrossfadeLoop({
          durationSec: fadeSec,
          outDurationSec,
          fadeOutAudio: false,
          fadeInAudio: true,
          spotifyFade: "out",
          waitForIncomingAudio: true,
        });
      } else {
        this.engine.setFadeMultiplier(1);
        this.startLocalReplacement(track, reqGen, false, postCheckStartSec);
      }
      return;
    }

    if (this.outgoingAudio && fadeSec > 0) {
      this.engine.setFadeMultiplier(0, true);
      this.startCrossfadeLoop({
        durationSec: fadeSec,
        outDurationSec,
        fadeOutAudio: true,
        fadeInAudio: true,
        spotifyFade: "none",
        waitForIncomingAudio: true,
      });
    } else if (!wasReplacing && isNaturalCrossfade && fadeSec > 0) {
      this.didMuteSpotify = true;
      this.isFadingSpotifyVolume = true;
      try {
        localStorage.setItem(STORAGE_MUTED_BY_US, "1");
      } catch {
        // ignore
      }
      this.syncVolumeBarUi();
      this.engine.setFadeMultiplier(0, true);
      this.startCrossfadeLoop({
        durationSec: fadeSec,
        outDurationSec,
        fadeOutAudio: false,
        fadeInAudio: true,
        spotifyFade: "out",
        waitForIncomingAudio: true,
      });
    } else {
      this.engine.setFadeMultiplier(1);
      this.beginPlaybackHold(reqGen);
    }

    await this.startLiveReplacement(track, reqGen, controller.signal, postCheckStartSec);
  }

  private beginPlaybackHold(gen: number): void {
    if (!Spicetify.Player.isPlaying() || Spicetify.Player.getProgress() >= 2500) {
      return;
    }
    this.muteSpotify();
    this.isHoldingPlayback = true;
    try {
      Spicetify.Player.pause();
      Spicetify.Player.seek(0);
    } catch {
      // ignore if player API rejects
    }

    if (this.holdTimeoutTimer !== null) {
      clearTimeout(this.holdTimeoutTimer);
    }
    this.holdTimeoutTimer = window.setTimeout(() => {
      this.holdTimeoutTimer = null;
      if (!this.isHoldingPlayback || gen !== this.generation) return;
      this.isHoldingPlayback = false;
      this.restoreSpotifyVolume();
      try {
        Spicetify.Player.play();
      } catch {
        // ignore
      }
    }, HOLD_TIMEOUT_MS);
  }

  private cancelPlaybackHold(resumeIfHolding: boolean): void {
    if (this.holdTimeoutTimer !== null) {
      clearTimeout(this.holdTimeoutTimer);
      this.holdTimeoutTimer = null;
    }
    if (this.isHoldingPlayback) {
      this.isHoldingPlayback = false;
      if (resumeIfHolding) {
        this.restoreSpotifyVolume();
        try {
          Spicetify.Player.play();
        } catch {
          // ignore
        }
      }
    }
  }

  private schedulePrefetchNext(): void {
    if (this.prefetchTimer !== null) {
      clearTimeout(this.prefetchTimer);
    }
    this.prefetchTimer = window.setTimeout(() => {
      this.prefetchTimer = null;
      void this.prefetchNextInQueue();
    }, 3500);
  }

  private async prefetchNextInQueue(): Promise<void> {
    if (!this.enabled || this.isPlayingRemotely()) return;

    const repeatMode = this.getRepeatMode();
    if (repeatMode === 2 && this.isReplacing && this.currentTrack) {
      const selfTrack = this.currentTrack;
      if (this.preloaded?.uri === selfTrack.uri && this.preloaded.ready) return;
      if (this.preloaded) {
        this.disposePreloaded();
      }
      const selfAbort = new AbortController();
      this.preloadAbort = selfAbort;
      const selfSignal = selfAbort.signal;
      const isLocal = this.matchedSource === "local";

      if (!isLocal) {
        const st = await fetchAudioStatus(selfTrack.artist, selfTrack.title, selfSignal);
        if (selfSignal.aborted || !st?.cached) return;
      }

      const a = new Audio();
      a.preload = "auto";
      a.crossOrigin = "anonymous";
      a.volume = 0;

      const entry: PreloadedTrack = {
        uri: selfTrack.uri,
        track: selfTrack,
        audio: a,
        isLocal,
        lufs: this.currentTrackLufs,
        matchedTitle: this.matchedTitle ?? selfTrack.title,
        matchedUrl: this.matchedUrl,
        isOverride: this.matchedIsOverride,
        cacheVersion: this.currentCacheVersion,
        ready: false,
      };
      const markReady = () => {
        if (selfSignal.aborted || this.preloaded !== entry) return;
        entry.ready = true;
      };
      a.onloadedmetadata = markReady;
      a.oncanplay = markReady;
      a.onerror = () => {
        if (this.preloaded === entry) {
          this.disposePreloaded();
        }
      };
      this.preloaded = entry;
      a.src = isLocal
        ? getStreamUrl(selfTrack.artist, selfTrack.title)
        : getCachedAudioUrl(
            selfTrack.artist,
            selfTrack.title,
            undefined,
            this.currentCacheVersion,
            selfTrack.durationMs
          );
      if (a.readyState >= 1) {
        entry.ready = true;
      }
      return;
    }

    const queueItems = (Spicetify.Queue?.nextTracks ?? [])
      .slice(0, 5)
      .map((item) => {
        const ctx = item?.contextTrack;
        const durRaw = ctx?.metadata?.duration ? Number(ctx.metadata.duration) : undefined;
        return {
          uri: ctx?.uri ?? "",
          title: ctx?.metadata?.title ?? "",
          artist: ctx?.metadata?.artist_name ?? "",
          durationMs: durRaw && Number.isFinite(durRaw) && durRaw > 0 ? durRaw : undefined,
        };
      })
      .filter((t) => Boolean(t.uri && t.title && t.artist));

    if (queueItems.length === 0) return;
    const first = queueItems[0];

    if (this.preloadAbort) {
      this.preloadAbort.abort();
      this.preloadAbort = null;
    }
    const abort = new AbortController();
    this.preloadAbort = abort;
    const signal = abort.signal;

    const batchResults = await checkTracksBatch(
      queueItems.map((q) => ({ id: q.uri, artist: q.artist, title: q.title })),
      signal
    );
    if (signal.aborted) return;

    const statusByUri = new Map(batchResults.map((r) => [r.id, r]));

    // Warm up backend cache for upcoming censored tracks further down the queue
    for (const q of queueItems.slice(1, 4)) {
      const st = statusByUri.get(q.uri);
      if (st?.is_censored && !st.local_file_exists && !this.prefetchedUris.has(q.uri)) {
        this.rememberPrefetchedUri(q.uri);
        void resolveStream(q.artist, q.title, q.durationMs, signal).catch(() => {});
      }
    }

    if (this.preloaded?.uri === first.uri) return;
    if (this.preloaded && this.preloaded.uri !== first.uri) {
      this.disposePreloaded();
    }

    const firstStatus = statusByUri.get(first.uri);
    if (!firstStatus || !firstStatus.is_censored) return;

    const isLocal = firstStatus.local_file_exists && !firstStatus.has_override;
    let resolved: ResolveResponse | null = null;

    if (!isLocal) {
      try {
        resolved = await resolveStream(first.artist, first.title, first.durationMs, signal);
      } catch {
        return;
      }
      if (signal.aborted) return;

      if (!resolved.cached) {
        for (let attempt = 0; attempt < 8; attempt++) {
          await new Promise<void>((resolve) => {
            const t = window.setTimeout(resolve, 600);
            signal.addEventListener(
              "abort",
              () => {
                clearTimeout(t);
                resolve();
              },
              { once: true }
            );
          });
          if (signal.aborted) return;
          const st = await fetchAudioStatus(first.artist, first.title, signal);
          if (signal.aborted) return;
          if (st?.cached) {
            resolved.cached = true;
            if (st.cache_version) {
              resolved.cache_version = st.cache_version;
            }
            break;
          }
        }
      }
      if (!resolved.cached) return;
    }

    if (signal.aborted) return;
    this.rememberPrefetchedUri(first.uri);

    const a = new Audio();
    a.preload = "auto";
    a.crossOrigin = "anonymous";
    a.volume = 0;

    const trackInfo: TrackInfo = {
      uri: first.uri,
      artist: first.artist,
      title: first.title,
      durationMs: first.durationMs,
    };
    const entry: PreloadedTrack = {
      uri: first.uri,
      track: trackInfo,
      audio: a,
      isLocal,
      lufs: resolved?.loudness_lufs ?? null,
      matchedTitle: resolved?.title ?? first.title,
      matchedUrl: resolved?.url ?? null,
      isOverride: resolved?.is_override ?? false,
      cacheVersion: resolved?.cache_version ?? null,
      ready: false,
    };

    const markReady = () => {
      if (signal.aborted || this.preloaded !== entry) return;
      entry.ready = true;
    };
    a.onloadedmetadata = markReady;
    a.oncanplay = markReady;
    a.onerror = () => {
      if (this.preloaded === entry) {
        this.disposePreloaded();
      }
    };

    this.preloaded = entry;
    a.src = isLocal
      ? getStreamUrl(first.artist, first.title)
      : getCachedAudioUrl(
          first.artist,
          first.title,
          undefined,
          resolved?.cache_version ?? null,
          first.durationMs
        );
    if (a.readyState >= 1) {
      entry.ready = true;
    }

    if (entry.lufs === null) {
      void fetchLoudness(first.artist, first.title, isLocal, signal).then((measured) => {
        if (measured !== null && !signal.aborted && this.preloaded === entry) {
          entry.lufs = measured;
        }
      });
    }
  }

  async replaceOnce(track: TrackInfo): Promise<void> {
    Spicetify.showNotification(`Ищем оригинал: ${track.artist} — ${track.title}`);

    const current = extractCurrentTrack();
    if (current && isSameTrack(current, track)) {
      this.stopReplacement();
      const reqGen = this.generation;
      this.activeUri = current.uri;
      const controller = new AbortController();
      this.activeAbort = controller;
      await this.startLiveReplacement({ ...track, uri: current.uri }, reqGen, controller.signal);
      return;
    }

    this.oneTimeTarget = track;
    try {
      await Spicetify.Player.playUri(track.uri);
    } catch {
      this.oneTimeTarget = null;
      Spicetify.showNotification("Не удалось запустить трек", true);
    }
  }

  async togglePermanentTrack(track: TrackInfo): Promise<void> {
    try {
      const status = await checkTrack(track.artist, track.title);
      if (status?.is_custom) {
        await removeCustomTrack(track.artist, track.title);
        this.notifyListsChanged();
        Spicetify.showNotification(`Убрано из постоянной замены: ${track.artist} — ${track.title}`);

        const current = extractCurrentTrack();
        if (current && isSameTrack(current, track)) {
          const updated = await checkTrack(track.artist, track.title);
          if (extractCurrentTrack()?.uri === current.uri && (!updated || !updated.is_censored)) {
            this.stopReplacement();
          }
        }
        return;
      }

      await addCustomTrack(track.artist, track.title);
      this.notifyListsChanged();
      Spicetify.showNotification(`Добавлено в постоянную замену: ${track.artist} — ${track.title}`);

      const current = extractCurrentTrack();
      if (current && isSameTrack(current, track) && !this.isReplacing && this.enabled) {
        this.stopReplacement();
        const reqGen = this.generation;
        this.activeUri = current.uri;
        if (status?.local_file_exists) {
          this.startLocalReplacement({ ...track, uri: current.uri }, reqGen);
        } else {
          const controller = new AbortController();
          this.activeAbort = controller;
          await this.startLiveReplacement({ ...track, uri: current.uri }, reqGen, controller.signal);
        }
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      Spicetify.showNotification(`Ошибка обновления списка: ${msg}`, true);
    }
  }

  async toggleExcludedTrack(track: TrackInfo): Promise<void> {
    try {
      const status = await checkTrack(track.artist, track.title);
      if (status?.is_excluded) {
        await removeExcludedTrack(track.artist, track.title);
        this.notifyListsChanged();
        Spicetify.showNotification(`Исключение снято: ${track.artist} — ${track.title}`);
        const current = extractCurrentTrack();
        if (current && isSameTrack(current, track) && this.enabled) {
          await this.onSongChange();
        }
        return;
      }

      await addExcludedTrack(track.artist, track.title);
      this.notifyListsChanged();
      Spicetify.showNotification(`Трек исключён из подмены: ${track.artist} — ${track.title}`);
      const current = extractCurrentTrack();
      if (current && isSameTrack(current, track) && this.isReplacing) {
        this.stopReplacement();
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      Spicetify.showNotification(`Ошибка исключения: ${msg}`, true);
    }
  }

  async applyTrackOverride(
    track: TrackInfo,
    overrideData: { soundcloud_url: string; sc_title?: string; sc_artist?: string }
  ): Promise<void> {
    await setTrackOverride({
      artist: track.artist,
      title: track.title,
      soundcloud_url: overrideData.soundcloud_url,
      sc_title: overrideData.sc_title ?? null,
      sc_artist: overrideData.sc_artist ?? null,
    });
    if (this.preloaded && isSameTrack(this.preloaded.track, track)) {
      this.prefetchedUris.delete(this.preloaded.uri);
      this.disposePreloaded();
    }
    this.prefetchedUris.delete(track.uri);
    this.notifyListsChanged();
    Spicetify.showNotification(`Версия сохранена: ${track.artist} — ${track.title}`);

    const current = extractCurrentTrack();
    if (current && isSameTrack(current, track) && this.enabled) {
      this.prefetchedUris.delete(current.uri);
      this.bypassedUri = null;
      this.stopReplacement();
      const reqGen = this.generation;
      this.activeUri = current.uri;
      const controller = new AbortController();
      this.activeAbort = controller;
      await this.startLiveReplacement(
        { ...track, uri: current.uri, durationMs: current.durationMs ?? track.durationMs },
        reqGen,
        controller.signal
      );
    }
  }

  async clearTrackOverride(track: TrackInfo): Promise<void> {
    await removeTrackOverride(track.artist, track.title);
    if (this.preloaded && isSameTrack(this.preloaded.track, track)) {
      this.prefetchedUris.delete(this.preloaded.uri);
      this.disposePreloaded();
    }
    this.prefetchedUris.delete(track.uri);
    this.notifyListsChanged();
    Spicetify.showNotification(`Сброшено к автопоиску: ${track.artist} — ${track.title}`);
    const current = extractCurrentTrack();
    if (current && isSameTrack(current, track) && this.enabled) {
      this.prefetchedUris.delete(current.uri);
      await this.onSongChange();
    }
  }

  async downloadTrackToDisk(track: TrackInfo): Promise<void> {
    Spicetify.showNotification(`Скачивание трека: ${track.artist} — ${track.title}...`);
    try {
      const res = await downloadTrack({
        artist: track.artist,
        title: track.title,
        album: track.album,
        cover_url: track.coverUrl,
        duration_ms: track.durationMs,
      });
      Spicetify.showNotification(`Сохранено: ${res.path}`);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      Spicetify.showNotification(`Ошибка скачивания: ${msg}`, true);
    }
  }

  private async startLiveReplacement(
    track: TrackInfo,
    reqGen: number,
    signal?: AbortSignal,
    overrideStartSec?: number
  ): Promise<void> {
    const durationMs =
      track.durationMs ??
      (() => {
        const s = this.getSpotifyDurationSec();
        return s > 1 ? Math.round(s * 1000) : undefined;
      })();

    let resolved: ResolveResponse;
    try {
      resolved = await resolveStream(track.artist, track.title, durationMs, signal);
    } catch (err) {
      if (signal?.aborted || (err instanceof DOMException && err.name === "AbortError")) {
        return;
      }
      this.cancelPlaybackHold(true);
      this.stopReplacement();
      const msg = err instanceof Error ? err.message : String(err);
      Spicetify.showNotification(`Ошибка стрима оригинала: ${msg}`, true);
      return;
    }

    if (signal?.aborted || reqGen !== this.generation) {
      return;
    }
    if (extractCurrentTrack()?.uri !== track.uri) {
      this.stopReplacement();
      return;
    }

    const startSec = this.isHoldingPlayback
      ? 0
      : overrideStartSec !== undefined
        ? overrideStartSec
        : (() => {
            const rawSec = Spicetify.Player.getProgress() / 1000;
            return Number.isFinite(rawSec) && rawSec > 0.25 ? rawSec : 0;
          })();

    this.connectStream(track, startSec, resolved);
  }

  private connectStream(track: TrackInfo, startSec: number, resolved: ResolveResponse): void {
    if (this.syncTimer !== null) {
      clearInterval(this.syncTimer);
      this.syncTimer = null;
    }
    if (this.seekDebounceTimer !== null) {
      clearTimeout(this.seekDebounceTimer);
      this.seekDebounceTimer = null;
    }

    this.cleanupMse();
    this.activeUri = track.uri;
    this.currentTrack = track;

    const gen = ++this.generation;
    this.pendingSeekTargetSec = null;
    this.lastSeekTargetSec = null;
    this.isReplacing = true;
    this.isLegacyLiveMode = false;
    this.isSeekableAudio = false;
    this.isMseMode = false;
    this.streamOffsetSec = Math.max(0, startSec);
    this.lastSeekAtMs = Date.now();

    this.audio.oncanplay = null;
    this.audio.onerror = null;
    this.audio.onloadedmetadata = null;
    this.audio.pause();
    this.currentTrackLufs = resolved.loudness_lufs ?? null;
    this.matchedTitle = resolved.title ?? track.title;
    this.matchedUrl = resolved.url ?? null;
    this.matchedSource = resolved.source ?? "soundcloud";
    this.matchedIsOverride = Boolean(resolved.is_override);
    this.matchedCached = Boolean(resolved.cached);
    this.currentCacheVersion = resolved.cache_version ?? null;
    if (resolved.snipped) {
      Spicetify.showNotification(
        "Внимание: выбранный трек на SoundCloud доступен только как 30-сек превью (Go+)",
        false,
        6000
      );
    }
    this.engine.setTrackLufs(this.currentTrackLufs ?? -7.5);
    this.emitStatus();
    if (resolved.loudness_lufs == null) {
      const abortSignal = this.activeAbort?.signal;
      void fetchLoudness(track.artist, track.title, false, abortSignal).then(
        (measured) => {
          if (
            measured !== null &&
            !abortSignal?.aborted &&
            this.isReplacing &&
            this.activeUri === track.uri
          ) {
            this.currentTrackLufs = measured;
            this.engine.setTrackLufs(measured);
            this.emitStatus();
          }
        }
      );
    }

    const finishReady = (alignSeek: boolean) => {
      if (gen !== this.generation || !this.isReplacing) return;
      if (extractCurrentTrack()?.uri !== track.uri) {
        this.stopReplacement();
        return;
      }

      if (this.holdTimeoutTimer !== null) {
        clearTimeout(this.holdTimeoutTimer);
        this.holdTimeoutTimer = null;
      }

      this.lastSeekAtMs = Date.now();
      this.muteSpotify();
      this.applyAudioVolume();

      if (this.isHoldingPlayback) {
        this.isHoldingPlayback = false;
        try {
          Spicetify.Player.seek(0);
          Spicetify.Player.play();
        } catch {
          // ignore
        }
        this.engine.ensureResumed();
        void this.audio.play().catch(() => {});
        return;
      }

      if (alignSeek) {
        const curSec = Spicetify.Player.getProgress() / 1000;
        const targetSec = this.isLegacyLiveMode || !this.isSeekableAudio
          ? this.streamOffsetSec
          : this.audio.currentTime;
        if (!Number.isFinite(curSec) || Math.abs(curSec - targetSec) > 0.4) {
          const posMs = targetSec <= 0.1 ? 0 : Math.max(2, Math.round(targetSec * 1000));
          try {
            Spicetify.Player.seek(posMs);
          } catch {
            // ignore
          }
        }
      }

      this.syncPlayState();
    };

    if (resolved.cached) {
      this.connectDirectCachedAudio(track, startSec, gen, finishReady, false);
      this.startSyncLoop();
      return;
    }

    if (this.canUseMseAudio(resolved.duration_sec)) {
      this.connectMseCachedAudio(track, startSec, gen, finishReady);
      this.startSyncLoop();
      return;
    }

    this.connectDirectCachedAudio(track, startSec, gen, finishReady, true);
    this.startSyncLoop();
  }

  private connectMseCachedAudio(
    track: TrackInfo,
    startSec: number,
    gen: number,
    finishReady: (alignSeek: boolean) => void
  ): void {
    this.cleanupMse();
    const mse = new MediaSource();
    const objectUrl = URL.createObjectURL(mse);
    const abort = new AbortController();
    this.mse = mse;
    this.mseObjectUrl = objectUrl;
    this.mseAbort = abort;
    this.mseEnded = false;
    this.isMseMode = true;
    this.isSeekableAudio = true;
    this.streamOffsetSec = 0;

    let fellBack = false;
    const fallbackToDirect = () => {
      if (fellBack || gen !== this.generation || !this.isReplacing) return;
      fellBack = true;
      this.cleanupMse();
      const rawSec = Spicetify.Player.getProgress() / 1000;
      const curSec = Number.isFinite(rawSec) && rawSec > 0 ? rawSec : startSec;
      this.connectDirectCachedAudio(track, curSec, gen, finishReady, true);
    };

    this.audio.onerror = () => {
      this.audio.onerror = null;
      fallbackToDirect();
    };

    mse.addEventListener(
      "sourceopen",
      () => {
        void (async () => {
          if (gen !== this.generation || !this.isReplacing || abort.signal.aborted) return;
          let sb: SourceBuffer;
          try {
            sb = mse.addSourceBuffer("audio/mpeg");
            if (sb.mode !== "sequence") {
              sb.mode = "sequence";
            }
          } catch {
            fallbackToDirect();
            return;
          }

          const waitUpdateEnd = () =>
            new Promise<void>((resolve, reject) => {
              if (!sb.updating) {
                resolve();
                return;
              }
              const onEnd = () => {
                sb.removeEventListener("updateend", onEnd);
                sb.removeEventListener("error", onErr);
                resolve();
              };
              const onErr = () => {
                sb.removeEventListener("updateend", onEnd);
                sb.removeEventListener("error", onErr);
                reject(new Error("SourceBuffer error"));
              };
              sb.addEventListener("updateend", onEnd);
              sb.addEventListener("error", onErr);
            });

          const appendChunk = async (chunk: Uint8Array) => {
            if (gen !== this.generation || !this.isReplacing || abort.signal.aborted) return;
            if (mse.readyState !== "open") throw new Error("MediaSource not open");
            await waitUpdateEnd();
            if (gen !== this.generation || !this.isReplacing || abort.signal.aborted) return;
            if (mse.readyState !== "open") throw new Error("MediaSource not open");
            const copy = new Uint8Array(chunk.byteLength);
            copy.set(chunk);
            sb.appendBuffer(copy.buffer);
            await waitUpdateEnd();
          };

          let startedReady = false;
          const maybeMarkReady = () => {
            if (startedReady || gen !== this.generation || !this.isReplacing) return;
            const bufEnd = this.getBufferedEnd();
            if ((startSec <= 0.25 && bufEnd > 0.1) || bufEnd >= startSec + 0.1) {
              startedReady = true;
              if (startSec > 0.25) {
                this.lastSeekAtMs = Date.now();
                this.lastSeekTargetSec = startSec;
                this.audio.currentTime = startSec;
              }
              finishReady(false);
            }
          };

          try {
            const resp = await fetch(
              getCachedAudioUrl(
                track.artist,
                track.title,
                undefined,
                this.currentCacheVersion,
                track.durationMs
              ),
              {
                signal: abort.signal,
              }
            );
            if (!resp.ok || !resp.body) {
              throw new Error(`HTTP ${resp.status}`);
            }

            const reader = resp.body.getReader();
            let pending = new Uint8Array(0);
            const FIRST_FLUSH_BYTES = 8 * 1024;
            const BATCH_BYTES = 64 * 1024;

            while (true) {
              const { done, value } = await reader.read();
              if (gen !== this.generation || !this.isReplacing || abort.signal.aborted) {
                try {
                  await reader.cancel();
                } catch {
                  // ignore
                }
                return;
              }

              if (value && value.byteLength > 0) {
                const merged = new Uint8Array(pending.byteLength + value.byteLength);
                merged.set(pending, 0);
                merged.set(value, pending.byteLength);
                pending = merged;
              }

              const threshold = startedReady ? BATCH_BYTES : FIRST_FLUSH_BYTES;
              if (pending.byteLength >= threshold || (done && pending.byteLength > 0)) {
                const toAppend = pending;
                pending = new Uint8Array(0);
                await appendChunk(toAppend);
                if (gen !== this.generation || !this.isReplacing || abort.signal.aborted) return;
                if (!startedReady) {
                  maybeMarkReady();
                } else {
                  this.checkPendingMseSeek();
                }
              }

              if (done) break;
            }

            await waitUpdateEnd();
            if (gen !== this.generation || !this.isReplacing || abort.signal.aborted) return;
            if (mse.readyState === "open") {
              mse.endOfStream();
            }
            this.mseEnded = true;

            if (!startedReady) {
              startedReady = true;
              if (startSec > 0.25) {
                const dur = this.audio.duration;
                const clamped =
                  Number.isFinite(dur) && dur > 0.25 ? Math.min(startSec, dur - 0.25) : startSec;
                this.lastSeekAtMs = Date.now();
                this.lastSeekTargetSec = clamped;
                this.audio.currentTime = clamped;
              }
              finishReady(false);
            }
            this.checkPendingMseSeek();
          } catch {
            if (!abort.signal.aborted) {
              fallbackToDirect();
            }
          }
        })();
      },
      { once: true }
    );

    this.audio.src = objectUrl;
  }

  private connectDirectCachedAudio(
    track: TrackInfo,
    startSec: number,
    gen: number,
    finishReady: (alignSeek: boolean) => void,
    allowOffset: boolean
  ): void {
    this.cleanupMse();
    this.isLegacyLiveMode = false;
    this.isMseMode = false;
    this.pendingSeekTargetSec = null;
    this.lastSeekTargetSec = null;
    this.audio.oncanplay = null;
    this.audio.onerror = null;
    this.audio.onloadedmetadata = null;

    if (!allowOffset) {
      this.streamOffsetSec = 0;
      this.isSeekableAudio = true;
      this.audio.src = getCachedAudioUrl(
        track.artist,
        track.title,
        undefined,
        this.currentCacheVersion,
        track.durationMs
      );

      let completed = false;
      const onReady = () => {
        if (completed) return;
        completed = true;
        this.audio.onloadedmetadata = null;
        this.audio.oncanplay = null;
        if (gen !== this.generation || !this.isReplacing) return;
        if (startSec > 0.25) {
          const dur = this.audio.duration;
          const clamped =
            Number.isFinite(dur) && dur > 0.25 ? Math.min(startSec, dur - 0.25) : startSec;
          this.lastSeekAtMs = Date.now();
          this.lastSeekTargetSec = clamped;
          this.audio.currentTime = clamped;
        }
        finishReady(false);
      };

      this.audio.onerror = () => {
        this.audio.onerror = null;
        if (gen !== this.generation || !this.isReplacing) return;
        const rawSec = Spicetify.Player.getProgress() / 1000;
        const curSec = Number.isFinite(rawSec) && rawSec > 0 ? rawSec : startSec;
        this.connectLegacyLiveStream(track, curSec, true);
      };

      if (this.audio.readyState >= 1) {
        onReady();
      } else {
        this.audio.onloadedmetadata = onReady;
        this.audio.oncanplay = onReady;
      }
      return;
    }

    this.streamOffsetSec = startSec > 0.25 ? startSec : 0;
    this.isSeekableAudio = false;
    this.audio.src = getCachedAudioUrl(
      track.artist,
      track.title,
      startSec,
      this.currentCacheVersion,
      track.durationMs
    );

    let completed = false;
    const onReady = () => {
      if (completed) return;
      completed = true;
      this.audio.onloadedmetadata = null;
      this.audio.oncanplay = null;
      if (gen !== this.generation || !this.isReplacing) return;
      try {
        this.isSeekableAudio =
          this.streamOffsetSec === 0 &&
          this.audio.seekable.length > 0 &&
          this.audio.seekable.end(0) > 1;
      } catch {
        this.isSeekableAudio = false;
      }
      finishReady(false);
    };

    this.audio.onerror = () => {
      this.audio.onerror = null;
      if (gen !== this.generation || !this.isReplacing) return;
      const rawSec = Spicetify.Player.getProgress() / 1000;
      const curSec = Number.isFinite(rawSec) && rawSec > 0 ? rawSec : startSec;
      this.connectLegacyLiveStream(track, curSec, true);
    };

    if (this.audio.readyState >= 1) {
      onReady();
    } else {
      this.audio.onloadedmetadata = onReady;
      this.audio.oncanplay = onReady;
    }
  }

  private checkPendingMseSeek(): void {
    if (!this.isMseMode || this.pendingSeekTargetSec === null || !this.isReplacing) return;
    const rawSec = Spicetify.Player.getProgress() / 1000;
    const spotifySec = Number.isFinite(rawSec) ? rawSec : this.pendingSeekTargetSec;
    const bufEnd = this.getBufferedEnd();

    if (!this.mseEnded && bufEnd < spotifySec + 0.15) {
      return;
    }

    let target = spotifySec;
    if (this.mseEnded && Number.isFinite(this.audio.duration) && this.audio.duration > 0.25) {
      target = Math.min(target, this.audio.duration - 0.25);
    }
    target = Math.max(0, target);

    this.pendingSeekTargetSec = null;
    this.lastSeekAtMs = Date.now();
    this.lastSeekTargetSec = target;
    this.audio.currentTime = target;
    this.syncPlayState();
  }

  private connectLegacyLiveStream(track: TrackInfo, startSec: number, initial: boolean): void {
    if (initial) {
      if (this.syncTimer !== null) {
        clearInterval(this.syncTimer);
        this.syncTimer = null;
      }
      if (this.seekDebounceTimer !== null) {
        clearTimeout(this.seekDebounceTimer);
        this.seekDebounceTimer = null;
      }
      this.activeUri = track.uri;
      this.currentTrack = track;
    } else if (this.seekDebounceTimer !== null) {
      clearTimeout(this.seekDebounceTimer);
      this.seekDebounceTimer = null;
    }

    this.cleanupMse();
    const gen = ++this.generation;
    this.pendingSeekTargetSec = null;
    this.lastSeekTargetSec = null;
    this.isReplacing = true;
    this.isLegacyLiveMode = true;
    this.isSeekableAudio = false;
    this.isMseMode = false;
    this.streamOffsetSec = Math.max(0, startSec);
    this.lastSeekAtMs = Date.now();

    this.audio.oncanplay = null;
    this.audio.onerror = null;
    this.audio.onloadedmetadata = null;
    this.audio.pause();
    this.engine.setTrackLufs(this.currentTrackLufs ?? -7.5);
    this.audio.src = getLiveStreamUrl(
      track.artist,
      track.title,
      this.streamOffsetSec,
      track.durationMs
    );

    this.audio.oncanplay = () => {
      this.audio.oncanplay = null;
      if (gen !== this.generation || !this.isReplacing) return;
      if (extractCurrentTrack()?.uri !== track.uri) {
        this.stopReplacement();
        return;
      }

      if (this.holdTimeoutTimer !== null) {
        clearTimeout(this.holdTimeoutTimer);
        this.holdTimeoutTimer = null;
      }

      this.lastSeekAtMs = Date.now();
      this.muteSpotify();
      this.applyAudioVolume();

      if (this.isHoldingPlayback) {
        this.isHoldingPlayback = false;
        try {
          Spicetify.Player.seek(0);
          Spicetify.Player.play();
        } catch {
          // ignore
        }
        this.engine.ensureResumed();
        void this.audio.play().catch(() => {});
        return;
      }

      const curSec = Spicetify.Player.getProgress() / 1000;
      if (!Number.isFinite(curSec) || Math.abs(curSec - this.streamOffsetSec) > 0.4) {
        const posMs = this.streamOffsetSec <= 0.1 ? 0 : Math.max(2, Math.round(this.streamOffsetSec * 1000));
        try {
          Spicetify.Player.seek(posMs);
        } catch {
          // ignore if seek unavailable
        }
      }

      this.syncPlayState();
    };

    this.audio.onerror = () => {
      this.audio.onerror = null;
      if (gen !== this.generation || !this.isReplacing) return;
      this.cancelPlaybackHold(true);
      this.stopReplacement();
      Spicetify.showNotification(`Не удалось воспроизвести стрим: ${track.artist} — ${track.title}`, true);
    };

    if (this.syncTimer === null) {
      this.startSyncLoop();
    }
  }

  private startLocalReplacement(
    track: TrackInfo,
    reqGen: number,
    skipMute = false,
    initialStartSec?: number
  ): void {
    if (reqGen !== this.generation || extractCurrentTrack()?.uri !== track.uri) return;

    this.stopReplacement({ keepMuted: true, keepOutgoing: true });

    const gen = ++this.generation;
    const controller = new AbortController();
    this.activeAbort = controller;
    this.activeUri = track.uri;
    this.currentTrack = track;
    this.isReplacing = true;
    this.isLegacyLiveMode = false;
    this.isSeekableAudio = true;
    this.isMseMode = false;
    this.streamOffsetSec = 0;

    this.currentTrackLufs = null;
    this.matchedTitle = track.title;
    this.matchedUrl = null;
    this.matchedSource = "local";
    this.matchedIsOverride = false;
    this.matchedCached = true;
    this.engine.setTrackLufs(-7.5);
    this.emitStatus();
    void fetchLoudness(track.artist, track.title, true, controller.signal).then((measured) => {
      if (measured !== null && gen === this.generation && this.isReplacing) {
        this.currentTrackLufs = measured;
        this.engine.setTrackLufs(measured);
        this.emitStatus();
      }
    });
    if (!skipMute && !this.isFadingSpotifyVolume) {
      this.muteSpotify();
    }
    this.applyAudioVolume();
    this.audio.onerror = () => {
      this.audio.onerror = null;
      if (gen !== this.generation || !this.isReplacing) return;
      if (!this.backendOnline) {
        this.stopReplacement();
        Spicetify.showNotification(`Не удалось открыть локальный файл: ${track.artist} — ${track.title}`, true);
        return;
      }
      const rawSec = Spicetify.Player.getProgress() / 1000;
      const curSec = Number.isFinite(rawSec) && rawSec > 0 ? rawSec : 0;
      const fallbackAbort = new AbortController();
      this.activeAbort = fallbackAbort;
      void this.startLiveReplacement(track, gen, fallbackAbort.signal, curSec);
    };
    this.audio.src = getStreamUrl(track.artist, track.title);

    const targetSec =
      initialStartSec !== undefined ? initialStartSec : Spicetify.Player.getProgress() / 1000;
    const applyInitialSeek = () => {
      this.audio.onloadedmetadata = null;
      if (gen !== this.generation || !this.isReplacing) return;
      if (extractCurrentTrack()?.uri !== track.uri) {
        this.stopReplacement();
        return;
      }
      if (Number.isFinite(targetSec) && targetSec > 0.25) {
        this.lastSeekAtMs = Date.now();
        this.lastSeekTargetSec = targetSec;
        this.audio.currentTime = targetSec;
      }
      this.syncPlayState();
    };

    if (this.audio.readyState >= 1) {
      applyInitialSeek();
    } else {
      this.audio.onloadedmetadata = applyInitialSeek;
    }

    this.startSyncLoop();
  }

  private startSyncLoop(): void {
    if (this.syncTimer !== null) return;
    this.lastRepeatMode = this.getRepeatMode();
    this.syncTimer = window.setInterval(() => {
      this.recordPlaybackTelemetry();
      const rep = this.getRepeatMode();
      if (rep !== this.lastRepeatMode) {
        this.lastRepeatMode = rep;
        this.schedulePrefetchNext();
      }
      if (!this.isReplacing) return;

      const currentVol = Spicetify.Player.getVolume();
      if (
        this.didMuteSpotify &&
        !this.isFadingSpotifyVolume &&
        Date.now() - this.lastSpotifyVolSetAtMs > 250 &&
        currentVol > 0.001
      ) {
        this.savedVolume = currentVol;
        this.userMuted = false;
        this.persistSavedVolume(currentVol);
        this.applyAudioVolume();
        this.setSpotifyVolumeRaw(0);
      }

      this.syncVolumeBarUi();
      this.syncProgress();
    }, 100);
  }

  private stopReplacement(opts?: { keepMuted?: boolean; keepOutgoing?: boolean }): void {
    this.generation++;
    this.activeUri = null;
    this.currentTrackLufs = null;
    this.pendingSeekTargetSec = null;
    this.lastSeekTargetSec = null;
    this.cancelPlaybackHold(false);

    if (this.activeAbort) {
      this.activeAbort.abort();
      this.activeAbort = null;
    }

    if (this.prefetchTimer !== null) {
      clearTimeout(this.prefetchTimer);
      this.prefetchTimer = null;
    }

    if (this.syncTimer !== null) {
      clearInterval(this.syncTimer);
      this.syncTimer = null;
    }

    if (this.seekDebounceTimer !== null) {
      clearTimeout(this.seekDebounceTimer);
      this.seekDebounceTimer = null;
    }

    this.cleanupMse();
    if (!opts?.keepOutgoing) {
      this.stopCrossfade(true);
    }

    this.audio.oncanplay = null;
    this.audio.onerror = null;
    this.audio.onloadedmetadata = null;

    if (this.isReplacing) {
      this.isReplacing = false;
      this.isLegacyLiveMode = false;
      this.isSeekableAudio = false;
      this.isMseMode = false;
      this.currentTrack = null;
      this.matchedTitle = null;
      this.matchedUrl = null;
      this.matchedSource = null;
      this.matchedIsOverride = false;
      this.matchedCached = false;
      this.streamOffsetSec = 0;
      this.audio.pause();
      this.audio.removeAttribute("src");
      this.audio.load();
    }

    if (!opts?.keepMuted) {
      this.restoreSpotifyVolume();
    }
    this.emitStatus();
  }

  private syncPlayState(): void {
    const playing = Spicetify.Player.isPlaying();
    if (this.outgoingAudio) {
      if (playing && this.outgoingAudio.paused) {
        void this.outgoingAudio.play().catch(() => {});
      } else if (!playing && !this.outgoingAudio.paused) {
        this.outgoingAudio.pause();
      }
    }

    if (!this.isReplacing || this.isHoldingPlayback || extractCurrentTrack()?.uri !== this.activeUri) return;
    if (playing) {
      const spotifySec = Spicetify.Player.getProgress() / 1000;
      if (
        this.audio.ended &&
        Number.isFinite(this.audio.duration) &&
        this.audio.duration > 1 &&
        Number.isFinite(spotifySec) &&
        spotifySec >= this.audio.duration - 0.5
      ) {
        return;
      }
      if (this.audio.paused) {
        this.engine.ensureResumed();
        void this.audio.play().catch(() => {});
      }
    } else if (!this.audio.paused) {
      this.audio.pause();
    }
  }

  private syncProgress(): void {
    const spotifySec = Spicetify.Player.getProgress() / 1000;
    if (!Number.isFinite(spotifySec)) return;

    if (!this.isReplacing) {
      if (this.crossfadeTimer !== null && this.crossfadeSpotifyDirection === "in") {
        const now = Date.now();
        const settled =
          spotifySec <= Math.max(this.crossfadeSec + 2, 5) ||
          now - this.crossfadeStartedAtMs > 700;
        if (settled) {
          if (this.crossfadeLastSpotifySec !== null) {
            const dtSec = Math.max(0, (now - this.crossfadeLastSpotifyAtMs) / 1000);
            if (Math.abs(spotifySec - (this.crossfadeLastSpotifySec + dtSec)) > 2.0) {
              this.stopCrossfade(true);
              return;
            }
          }
          this.crossfadeLastSpotifySec = spotifySec;
          this.crossfadeLastSpotifyAtMs = now;
        }
      }
      return;
    }

    if (this.isHoldingPlayback || this.audio.readyState < 1) return;

    const currentUri = extractCurrentTrack()?.uri;
    if (!currentUri || currentUri !== this.activeUri) return;

    const now = Date.now();
    if (
      now - this.lastSongChangeAtMs < 650 &&
      spotifySec > Math.max(this.crossfadeSec + 3, 10) &&
      this.audio.currentTime < 3.0
    ) {
      return;
    }

    // Detect Spotify Repeat-One (самоповтор) wrap-around before treating it as a manual seek to 0
    if (
      spotifySec <= 2.5 &&
      Spicetify.Player.isPlaying() &&
      now - this.lastSelfCrossfadeAtMs > 2000
    ) {
      const preJumpSec =
        this.prevSameUriProgressSec ?? (this.audio.currentTime > 5 ? this.audio.currentTime : null);
      const repeatMode = this.getRepeatMode();
      const isLoopingSameTrack =
        repeatMode === 2 ||
        (repeatMode === 1 && (Spicetify.Queue?.nextTracks?.length ?? 0) <= 1);
      if (isLoopingSameTrack && preJumpSec !== null && preJumpSec - spotifySec > 4.0) {
        const spotifyDurSec = this.getSpotifyDurationSec();
        const preJumpRemaining = spotifyDurSec > 1 ? spotifyDurSec - preJumpSec : null;
        let repeatFadeSec = 0;
        if (
          this.crossfadeEnabled &&
          this.crossfadeSec >= 0.5 &&
          preJumpRemaining !== null &&
          preJumpRemaining >= 0.6 &&
          preJumpRemaining <= this.crossfadeSec + 3.0
        ) {
          repeatFadeSec = Math.min(this.crossfadeSec, preJumpRemaining);
        } else if (
          !this.crossfadeSettingKnown &&
          preJumpRemaining !== null &&
          preJumpRemaining >= 1.0 &&
          preJumpRemaining <= 12.5
        ) {
          repeatFadeSec = preJumpRemaining;
        }
        if (repeatFadeSec >= 0.5) {
          this.prevSameUriProgressSec = null;
          this.prevSameUriAtMs = 0;
          this.performSelfCrossfade(repeatFadeSec, spotifySec);
          return;
        }
      }
    }

    if (this.crossfadeTimer !== null) {
      const settled =
        spotifySec <= Math.max(this.crossfadeSec + 2, 5) ||
        now - this.crossfadeStartedAtMs > 700;
      if (settled) {
        if (this.crossfadeLastSpotifySec !== null) {
          const dtSec = Math.max(0, (now - this.crossfadeLastSpotifyAtMs) / 1000);
          if (Math.abs(spotifySec - (this.crossfadeLastSpotifySec + dtSec)) > 2.0) {
            this.stopCrossfade(true);
          }
        }
        this.crossfadeLastSpotifySec = spotifySec;
        this.crossfadeLastSpotifyAtMs = now;
      }
    }

    if (this.isMseMode) {
      if (this.pendingSeekTargetSec !== null) {
        if (Math.abs(spotifySec - this.pendingSeekTargetSec) > 1.0) {
          this.pendingSeekTargetSec = spotifySec;
        }
        this.checkPendingMseSeek();
        return;
      }

      if (
        this.audio.seeking &&
        this.lastSeekTargetSec !== null &&
        Math.abs(spotifySec - this.lastSeekTargetSec) <= 1.5
      ) {
        return;
      }

      if (
        Number.isFinite(this.audio.duration) &&
        this.audio.duration > 1 &&
        spotifySec >= this.audio.duration - 0.15 &&
        (this.audio.ended || this.audio.currentTime >= this.audio.duration - 0.35)
      ) {
        return;
      }

      if (Math.abs(this.audio.currentTime - spotifySec) > 0.5) {
        if (this.mseEnded || this.isTimeBuffered(spotifySec)) {
          if (Date.now() - this.lastSeekAtMs < 120) return;
          let target = Math.max(0, spotifySec);
          if (this.mseEnded && Number.isFinite(this.audio.duration) && this.audio.duration > 0.25) {
            target = Math.min(target, this.audio.duration - 0.25);
          }
          this.lastSeekAtMs = Date.now();
          this.lastSeekTargetSec = target;
          this.audio.currentTime = target;
          this.syncPlayState();
        } else {
          this.pendingSeekTargetSec = spotifySec;
          if (!this.audio.paused) {
            this.audio.pause();
          }
        }
      }
      return;
    }

    if (this.isSeekableAudio && !this.isLegacyLiveMode) {
      if (
        this.audio.seeking &&
        this.lastSeekTargetSec !== null &&
        Math.abs(spotifySec - this.lastSeekTargetSec) <= 1.5
      ) {
        return;
      }
      if (
        Number.isFinite(this.audio.duration) &&
        this.audio.duration > 1 &&
        spotifySec >= this.audio.duration - 0.15 &&
        (this.audio.ended || this.audio.currentTime >= this.audio.duration - 0.35)
      ) {
        return;
      }
      if (Date.now() - this.lastSeekAtMs < 150) return;
      if (Math.abs(this.audio.currentTime - spotifySec) > 0.5) {
        let target = Math.max(0, spotifySec);
        if (Number.isFinite(this.audio.duration) && this.audio.duration > 0.25) {
          target = Math.min(target, this.audio.duration - 0.25);
        }
        this.lastSeekAtMs = Date.now();
        this.lastSeekTargetSec = target;
        this.audio.currentTime = target;
        this.syncPlayState();
      }
      return;
    }

    if (!this.isLegacyLiveMode) {
      if (this.audio.readyState < 2 || Date.now() - this.lastSeekAtMs < 350) return;
      const effectiveSec = this.streamOffsetSec + this.audio.currentTime;
      if (Math.abs(effectiveSec - spotifySec) > 1.0 && this.currentTrack) {
        const targetTrack = this.currentTrack;
        if (this.seekDebounceTimer !== null && this.pendingSeekTargetSec !== null) {
          if (Math.abs(spotifySec - this.pendingSeekTargetSec) <= 1.0) {
            return;
          }
          clearTimeout(this.seekDebounceTimer);
        }
        this.pendingSeekTargetSec = spotifySec;
        this.seekDebounceTimer = window.setTimeout(() => {
          this.seekDebounceTimer = null;
          this.pendingSeekTargetSec = null;
          if (!this.isReplacing || this.activeUri !== targetTrack.uri) return;
          void (async () => {
            const st = await fetchAudioStatus(
              targetTrack.artist,
              targetTrack.title,
              this.activeAbort?.signal
            );
            if (!this.isReplacing || this.activeUri !== targetTrack.uri) return;
            const freshRaw = Spicetify.Player.getProgress() / 1000;
            const freshSec = Number.isFinite(freshRaw) && freshRaw > 0 ? freshRaw : 0;
            const gen = ++this.generation;
            this.lastSeekAtMs = Date.now();
            this.connectDirectCachedAudio(
              targetTrack,
              freshSec,
              gen,
              () => {
                if (gen === this.generation && this.isReplacing) {
                  this.syncPlayState();
                }
              },
              !(st?.cached ?? false)
            );
          })();
        }, 80);
      }
      return;
    }

    if (this.audio.readyState < 2 || Date.now() - this.lastSeekAtMs < 1500) {
      return;
    }

    const effectiveSec = this.streamOffsetSec + this.audio.currentTime;
    if (Math.abs(effectiveSec - spotifySec) > 1.5 && this.currentTrack) {
      const targetTrack = this.currentTrack;
      if (this.seekDebounceTimer !== null && this.pendingSeekTargetSec !== null) {
        if (Math.abs(spotifySec - this.pendingSeekTargetSec) <= 1.5) {
          return;
        }
        clearTimeout(this.seekDebounceTimer);
      }
      this.pendingSeekTargetSec = spotifySec;
      this.seekDebounceTimer = window.setTimeout(() => {
        this.seekDebounceTimer = null;
        this.pendingSeekTargetSec = null;
        if (!this.isReplacing || this.activeUri !== targetTrack.uri) return;
        const freshRaw = Spicetify.Player.getProgress() / 1000;
        const freshSec = Number.isFinite(freshRaw) && freshRaw > 0 ? freshRaw : 0;
        this.connectLegacyLiveStream(targetTrack, freshSec, false);
      }, 150);
    }
  }
}
