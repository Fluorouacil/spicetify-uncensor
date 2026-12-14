const BASE_URL = "http://127.0.0.1:18492";

export interface HealthResponse {
  status: string;
  tracks_count: number;
}

export interface CheckResponse {
  is_censored: boolean;
  is_custom?: boolean;
  yandex_id: string | null;
  local_file_exists: boolean;
}

export interface DownloadPayload {
  artist: string;
  title: string;
  album?: string;
  cover_url?: string;
}

export interface DownloadResponse {
  path: string;
}

export interface ResolveResponse {
  ready: boolean;
  source: string;
  title: string;
  is_hls?: boolean;
  cached?: boolean;
  duration_sec?: number | null;
  loudness_lufs?: number | null;
}

export interface AudioCacheStatus {
  cached: boolean;
  active: boolean;
  buffered_bytes: number;
  duration_sec?: number | null;
}

export async function checkHealth(): Promise<HealthResponse | null> {
  try {
    const res = await fetch(`${BASE_URL}/health`);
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
    const res = await fetch(`${BASE_URL}/check`, {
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

export async function downloadTrack(payload: DownloadPayload): Promise<DownloadResponse> {
  const res = await fetch(`${BASE_URL}/download`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  if (!res.ok) {
    let message = `HTTP ${res.status}`;
    try {
      const err = (await res.json()) as { error?: string };
      if (err.error) message = err.error;
    } catch {
      // ignore invalid error json
    }
    throw new Error(message);
  }
  return (await res.json()) as DownloadResponse;
}

export function getStreamUrl(artist: string, title: string): string {
  const params = new URLSearchParams({ artist, title });
  return `${BASE_URL}/stream?${params.toString()}`;
}

export async function resolveStream(
  artist: string,
  title: string,
  signal?: AbortSignal
): Promise<ResolveResponse> {
  const res = await fetch(`${BASE_URL}/resolve`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ artist, title }),
    signal,
  });
  if (!res.ok) {
    let message = `HTTP ${res.status}`;
    try {
      const err = (await res.json()) as { error?: string };
      if (err.error) message = err.error;
    } catch {
      // ignore invalid error json
    }
    throw new Error(message);
  }
  return (await res.json()) as ResolveResponse;
}

export function getLiveStreamUrl(artist: string, title: string, startSec: number): string {
  const params = new URLSearchParams({
    artist,
    title,
    t: Math.max(0, startSec).toFixed(2),
  });
  return `${BASE_URL}/live?${params.toString()}`;
}

export function getHlsManifestUrl(artist: string, title: string): string {
  const params = new URLSearchParams({ artist, title });
  return `${BASE_URL}/hls/manifest?${params.toString()}`;
}

export function getProxyUrl(artist: string, title: string): string {
  const params = new URLSearchParams({ artist, title });
  return `${BASE_URL}/proxy?${params.toString()}`;
}

export function getCachedAudioUrl(artist: string, title: string, startSec?: number): string {
  const params = new URLSearchParams({ artist, title });
  if (startSec !== undefined && Number.isFinite(startSec) && startSec > 0.25) {
    params.set("t", startSec.toFixed(2));
  }
  return `${BASE_URL}/audio?${params.toString()}`;
}

export async function fetchAudioStatus(
  artist: string,
  title: string,
  signal?: AbortSignal
): Promise<AudioCacheStatus | null> {
  try {
    const params = new URLSearchParams({ artist, title });
    const res = await fetch(`${BASE_URL}/audio/status?${params.toString()}`, { signal });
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
    const res = await fetch(`${BASE_URL}/loudness?${params.toString()}`, { signal });
    if (!res.ok) return null;
    const data = (await res.json()) as { loudness_lufs?: number | null };
    return typeof data.loudness_lufs === "number" && Number.isFinite(data.loudness_lufs)
      ? data.loudness_lufs
      : null;
  } catch {
    return null;
  }
}

export async function addCustomTrack(
  artist: string,
  title: string
): Promise<{ added: boolean; count: number }> {
  const res = await fetch(`${BASE_URL}/custom`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ artist, title }),
  });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status}`);
  }
  return (await res.json()) as { added: boolean; count: number };
}

export async function removeCustomTrack(
  artist: string,
  title: string
): Promise<{ removed: boolean; count: number }> {
  const res = await fetch(`${BASE_URL}/custom`, {
    method: "DELETE",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ artist, title }),
  });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status}`);
  }
  return (await res.json()) as { removed: boolean; count: number };
}
