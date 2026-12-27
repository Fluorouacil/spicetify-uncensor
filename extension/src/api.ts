const DEFAULT_BASE_URL = "http://127.0.0.1:18492";
const STORAGE_BACKEND_URL = "spicetify-uncensor:backend-url";

export function getBackendBaseUrl(): string {
  try {
    const saved = localStorage.getItem(STORAGE_BACKEND_URL);
    if (saved && /^https?:\/\//i.test(saved.trim())) {
      return saved.trim().replace(/\/+$/, "");
    }
  } catch {
    // ignore storage errors
  }
  return DEFAULT_BASE_URL;
}

export function setBackendBaseUrl(url: string): string {
  const cleaned = url.trim().replace(/\/+$/, "");
  if (!/^https?:\/\/[^/\s]+$/i.test(cleaned)) {
    throw new Error("URL должен быть в формате http://127.0.0.1:18492");
  }
  localStorage.setItem(STORAGE_BACKEND_URL, cleaned);
  return cleaned;
}

export function resetBackendBaseUrl(): string {
  try {
    localStorage.removeItem(STORAGE_BACKEND_URL);
  } catch {
    // ignore
  }
  return DEFAULT_BASE_URL;
}

export interface CacheStats {
  ram_bytes: number;
  ram_tracks: number;
  ram_max_bytes: number;
  disk_bytes: number;
  disk_tracks: number;
  disk_max_bytes: number;
}

export interface HealthResponse {
  status: string;
  version?: string;
  tracks_count: number;
  last_db_refresh_unix?: number | null;
  custom_count?: number;
  excluded_count?: number;
  overrides_count?: number;
  cache?: CacheStats;
}

export interface CheckResponse {
  is_censored: boolean;
  is_custom?: boolean;
  is_excluded?: boolean;
  has_override?: boolean;
  override_url?: string | null;
  yandex_id: string | null;
  local_file_exists: boolean;
}

export interface BatchCheckInput {
  id: string;
  artist: string;
  title: string;
}

export interface BatchCheckResult {
  id: string;
  is_censored: boolean;
  is_custom: boolean;
  is_excluded: boolean;
  has_override: boolean;
  local_file_exists: boolean;
}

export interface DownloadPayload {
  artist: string;
  title: string;
  album?: string;
  cover_url?: string;
  duration_ms?: number;
}

export interface DownloadResponse {
  path: string;
}

export interface ResolveResponse {
  ready: boolean;
  source: string;
  title: string;
  url?: string | null;
  is_hls?: boolean;
  cached?: boolean;
  is_override?: boolean;
  snipped?: boolean;
  cache_version?: string | null;
  duration_sec?: number | null;
  loudness_lufs?: number | null;
}

export interface AudioCacheStatus {
  cached: boolean;
  active: boolean;
  buffered_bytes: number;
  duration_sec?: number | null;
  cache_version?: string | null;
}

export interface ScCandidate {
  id: number;
  title: string;
  uploader: string;
  permalink_url: string;
  duration_ms?: number | null;
  duration_diff_ms?: number | null;
  playback_count: number;
  likes_count: number;
  artwork_url?: string | null;
  is_exact: boolean;
  has_uncensored_tag: boolean;
  snipped?: boolean;
}

export interface TrackPair {
  artist: string;
  title: string;
}

export interface TrackOverrideItem {
  artist: string;
  title: string;
  soundcloud_url: string;
  sc_title?: string | null;
  sc_artist?: string | null;
}

export interface UpdateInfo {
  current_version: string;
  latest_version: string | null;
  update_available: boolean;
  release_url: string | null;
}

export interface ProxySettingsResponse {
  proxy: string | null;
}

export interface ProxyTestResponse {
  ok: boolean;
  status?: number | null;
  latency_ms: number;
  error?: string | null;
}

async function readErrorMessage(res: Response): Promise<string> {
  let message = `HTTP ${res.status}`;
  try {
    const err = (await res.json()) as { error?: string };
    if (err.error) message = err.error;
  } catch {
    // ignore invalid json
  }
  return message;
}

export async function checkHealth(): Promise<HealthResponse | null> {
  try {
    const res = await fetch(`${getBackendBaseUrl()}/health`);
    if (!res.ok) return null;
    return (await res.json()) as HealthResponse;
  } catch {
    return null;
  }
}

export async function checkTrack(
  artist: string,
  title: string,
  signal?: AbortSignal
): Promise<CheckResponse | null> {
  try {
    const res = await fetch(`${getBackendBaseUrl()}/check`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ artist, title }),
      signal,
    });
    if (!res.ok) return null;
    return (await res.json()) as CheckResponse;
  } catch {
    return null;
  }
}

export async function checkTracksBatch(
  tracks: BatchCheckInput[],
  signal?: AbortSignal
): Promise<BatchCheckResult[]> {
  if (tracks.length === 0) return [];
  try {
    const res = await fetch(`${getBackendBaseUrl()}/check/batch`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ tracks }),
      signal,
    });
    if (!res.ok) return [];
    const data = (await res.json()) as { results?: BatchCheckResult[] };
    return Array.isArray(data.results) ? data.results : [];
  } catch {
    return [];
  }
}

export async function downloadTrack(payload: DownloadPayload): Promise<DownloadResponse> {
  const res = await fetch(`${getBackendBaseUrl()}/download`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  if (!res.ok) {
    throw new Error(await readErrorMessage(res));
  }
  return (await res.json()) as DownloadResponse;
}

export function getStreamUrl(artist: string, title: string): string {
  const params = new URLSearchParams({ artist, title });
  return `${getBackendBaseUrl()}/stream?${params.toString()}`;
}

export async function resolveStream(
  artist: string,
  title: string,
  durationMs?: number,
  signal?: AbortSignal
): Promise<ResolveResponse> {
  const body: Record<string, unknown> = { artist, title };
  if (typeof durationMs === "number" && Number.isFinite(durationMs) && durationMs > 0) {
    body.duration_ms = Math.round(durationMs);
  }
  const res = await fetch(`${getBackendBaseUrl()}/resolve`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
    signal,
  });
  if (!res.ok) {
    throw new Error(await readErrorMessage(res));
  }
  return (await res.json()) as ResolveResponse;
}

export async function searchCandidates(
  artist: string,
  title: string,
  durationMs?: number,
  signal?: AbortSignal
): Promise<ScCandidate[]> {
  const body: Record<string, unknown> = { artist, title };
  if (typeof durationMs === "number" && Number.isFinite(durationMs) && durationMs > 0) {
    body.duration_ms = Math.round(durationMs);
  }
  const res = await fetch(`${getBackendBaseUrl()}/candidates`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
    signal,
  });
  if (!res.ok) {
    throw new Error(await readErrorMessage(res));
  }
  const data = (await res.json()) as { candidates?: ScCandidate[] };
  return Array.isArray(data.candidates) ? data.candidates : [];
}

export function getCandidatePreviewUrl(soundcloudUrl: string): string {
  const params = new URLSearchParams({ url: soundcloudUrl });
  return `${getBackendBaseUrl()}/candidates/preview?${params.toString()}`;
}

export function getLiveStreamUrl(
  artist: string,
  title: string,
  startSec: number,
  durationMs?: number
): string {
  const params = new URLSearchParams({
    artist,
    title,
    t: Math.max(0, startSec).toFixed(2),
  });
  if (typeof durationMs === "number" && Number.isFinite(durationMs) && durationMs > 0) {
    params.set("duration_ms", String(Math.round(durationMs)));
  }
  return `${getBackendBaseUrl()}/live?${params.toString()}`;
}

export function getCachedAudioUrl(
  artist: string,
  title: string,
  startSec?: number,
  cacheVersion?: string | null,
  durationMs?: number
): string {
  const params = new URLSearchParams({ artist, title });
  if (startSec !== undefined && Number.isFinite(startSec) && startSec > 0.25) {
    params.set("t", startSec.toFixed(2));
  }
  if (cacheVersion && cacheVersion.trim().length > 0) {
    params.set("v", cacheVersion.trim());
  }
  if (typeof durationMs === "number" && Number.isFinite(durationMs) && durationMs > 0) {
    params.set("duration_ms", String(Math.round(durationMs)));
  }
  return `${getBackendBaseUrl()}/audio?${params.toString()}`;
}

export async function fetchAudioStatus(
  artist: string,
  title: string,
  signal?: AbortSignal
): Promise<AudioCacheStatus | null> {
  try {
    const params = new URLSearchParams({ artist, title });
    const res = await fetch(`${getBackendBaseUrl()}/audio/status?${params.toString()}`, { signal });
    if (!res.ok) return null;
    return (await res.json()) as AudioCacheStatus;
  } catch {
    return null;
  }
}

export async function fetchLoudness(
  artist: string,
  title: string,
  local: boolean,
  signal?: AbortSignal
): Promise<number | null> {
  try {
    const params = new URLSearchParams({ artist, title });
    if (local) params.set("local", "1");
    const res = await fetch(`${getBackendBaseUrl()}/loudness?${params.toString()}`, { signal });
    if (!res.ok) return null;
    const data = (await res.json()) as { loudness_lufs?: number | null };
    return typeof data.loudness_lufs === "number" && Number.isFinite(data.loudness_lufs)
      ? data.loudness_lufs
      : null;
  } catch {
    return null;
  }
}

export async function listCustomTracks(): Promise<TrackPair[]> {
  const res = await fetch(`${getBackendBaseUrl()}/custom`);
  if (!res.ok) throw new Error(await readErrorMessage(res));
  const data = (await res.json()) as { tracks?: TrackPair[] };
  return Array.isArray(data.tracks) ? data.tracks : [];
}

export async function addCustomTrack(
  artist: string,
  title: string
): Promise<{ added: boolean; count: number }> {
  const res = await fetch(`${getBackendBaseUrl()}/custom`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ artist, title }),
  });
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as { added: boolean; count: number };
}

export async function removeCustomTrack(
  artist: string,
  title: string
): Promise<{ removed: boolean; count: number }> {
  const res = await fetch(`${getBackendBaseUrl()}/custom`, {
    method: "DELETE",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ artist, title }),
  });
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as { removed: boolean; count: number };
}

export async function listExcludedTracks(): Promise<TrackPair[]> {
  const res = await fetch(`${getBackendBaseUrl()}/excluded`);
  if (!res.ok) throw new Error(await readErrorMessage(res));
  const data = (await res.json()) as { tracks?: TrackPair[] };
  return Array.isArray(data.tracks) ? data.tracks : [];
}

export async function addExcludedTrack(
  artist: string,
  title: string
): Promise<{ added: boolean; count: number }> {
  const res = await fetch(`${getBackendBaseUrl()}/excluded`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ artist, title }),
  });
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as { added: boolean; count: number };
}

export async function removeExcludedTrack(
  artist: string,
  title: string
): Promise<{ removed: boolean; count: number }> {
  const res = await fetch(`${getBackendBaseUrl()}/excluded`, {
    method: "DELETE",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ artist, title }),
  });
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as { removed: boolean; count: number };
}

export async function listOverrides(): Promise<TrackOverrideItem[]> {
  const res = await fetch(`${getBackendBaseUrl()}/overrides`);
  if (!res.ok) throw new Error(await readErrorMessage(res));
  const data = (await res.json()) as { overrides?: TrackOverrideItem[] };
  return Array.isArray(data.overrides) ? data.overrides : [];
}

export async function setTrackOverride(payload: TrackOverrideItem): Promise<{ count: number }> {
  const res = await fetch(`${getBackendBaseUrl()}/overrides`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as { count: number };
}

export async function removeTrackOverride(
  artist: string,
  title: string
): Promise<{ removed: boolean; count: number }> {
  const res = await fetch(`${getBackendBaseUrl()}/overrides`, {
    method: "DELETE",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ artist, title }),
  });
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as { removed: boolean; count: number };
}

export async function refreshDatabase(): Promise<{ tracks_count: number }> {
  const res = await fetch(`${getBackendBaseUrl()}/db/refresh`, { method: "POST" });
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as { tracks_count: number };
}

export async function clearBackendCache(): Promise<{ cleared: boolean; cache: CacheStats }> {
  const res = await fetch(`${getBackendBaseUrl()}/cache/clear`, { method: "POST" });
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as { cleared: boolean; cache: CacheStats };
}

export async function fetchLogs(lines = 200): Promise<{ path: string; lines: string[] }> {
  const res = await fetch(`${getBackendBaseUrl()}/logs?lines=${lines}`);
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as { path: string; lines: string[] };
}

export async function checkForUpdate(): Promise<UpdateInfo | null> {
  try {
    const res = await fetch(`${getBackendBaseUrl()}/update`);
    if (!res.ok) return null;
    return (await res.json()) as UpdateInfo;
  } catch {
    return null;
  }
}

export async function getProxySettings(): Promise<ProxySettingsResponse> {
  const res = await fetch(`${getBackendBaseUrl()}/settings/proxy`);
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as ProxySettingsResponse;
}

export async function setProxySettings(
  proxy: string | null
): Promise<{ proxy: string | null; applied: boolean }> {
  const res = await fetch(`${getBackendBaseUrl()}/settings/proxy`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ proxy }),
  });
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as { proxy: string | null; applied: boolean };
}

export async function testProxySettings(proxy: string | null): Promise<ProxyTestResponse> {
  const res = await fetch(`${getBackendBaseUrl()}/settings/proxy/test`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ proxy }),
  });
  if (!res.ok) throw new Error(await readErrorMessage(res));
  return (await res.json()) as ProxyTestResponse;
}
