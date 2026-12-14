const STORAGE_OFFSET_DB = "spicetify-uncensor:gain-offset-db";
const DEFAULT_TRACK_LUFS = -7.5;

function spotifyVolumeCurve(slider: number): number {
  const v = Math.max(0, Math.min(1, slider));
  if (v <= 0.001) return 0;
  // Spotify desktop native core uses a -60 dB logarithmic taper.
  const log60 = Math.pow(10, -3 * (1 - v));
  const bottomFade = v < 0.03 ? v / 0.03 : 1;
  return log60 * bottomFade;
}

function readGainOffsetDb(): number {
  try {
    const raw = localStorage.getItem(STORAGE_OFFSET_DB);
    if (!raw) return 0;
    const parsed = Number.parseFloat(raw);
    return Number.isFinite(parsed) ? Math.max(-12, Math.min(12, parsed)) : 0;
  } catch {
    return 0;
  }
}

export class AudioEngine {
  private audio: HTMLAudioElement;
  private normalizeEnabled = true;
  private targetLufs = -14.0;
  private trackLufs: number | null = null;
  private offsetDb = readGainOffsetDb();
  private lastSlider = 0.5;
  private lastMuted = false;

  constructor(audio: HTMLAudioElement) {
    this.audio = audio;
  }

  setSpotifyNormalization(enabled: boolean, targetLufs: number): void {
    this.normalizeEnabled = enabled;
    if (Number.isFinite(targetLufs)) {
      this.targetLufs = targetLufs;
    }
    this.setVolume(this.lastSlider, this.lastMuted);
  }

  setTrackLufs(lufs: number | null): void {
    this.trackLufs = lufs !== null && Number.isFinite(lufs) ? lufs : null;
    this.setVolume(this.lastSlider, this.lastMuted);
  }

  private computeStaticGain(): number {
    this.offsetDb = readGainOffsetDb();
    if (!this.normalizeEnabled) {
      return Math.max(0.04, Math.min(2.5, Math.pow(10, this.offsetDb / 20)));
    }
    const sourceLufs = this.trackLufs ?? DEFAULT_TRACK_LUFS;
    const gainDb = (this.targetLufs - sourceLufs) + this.offsetDb;
    return Math.max(0.04, Math.min(2.5, Math.pow(10, gainDb / 20)));
  }

  setVolume(slider: number, muted: boolean): void {
    this.lastSlider = slider;
    this.lastMuted = muted;
    if (muted) {
      this.audio.volume = 0;
      return;
    }
    const scaled = spotifyVolumeCurve(slider) * this.computeStaticGain();
    this.audio.volume = Math.max(0, Math.min(1, scaled));
  }
}
