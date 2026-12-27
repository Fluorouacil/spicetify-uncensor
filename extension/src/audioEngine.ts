const STORAGE_OFFSET_DB = "spicetify-uncensor:gain-offset-db";
const DEFAULT_TRACK_LUFS = -7.5;

interface WebAudioChain {
  source: MediaElementAudioSourceNode;
  gain: GainNode;
  limiter: DynamicsCompressorNode;
}

let sharedAudioCtx: AudioContext | null = null;
let resumeListenersBound = false;
const elementChains = new WeakMap<HTMLAudioElement, WebAudioChain | null>();

function bindResumeListeners(): void {
  if (resumeListenersBound) return;
  resumeListenersBound = true;
  const resume = () => {
    if (sharedAudioCtx && sharedAudioCtx.state === "suspended") {
      void sharedAudioCtx.resume().catch(() => {});
    }
    if (sharedAudioCtx && sharedAudioCtx.state === "running") {
      window.removeEventListener("pointerdown", resume, true);
      window.removeEventListener("keydown", resume, true);
      resumeListenersBound = false;
    }
  };
  window.addEventListener("pointerdown", resume, { capture: true, passive: true });
  window.addEventListener("keydown", resume, { capture: true, passive: true });
}

function getAudioContext(): AudioContext | null {
  if (sharedAudioCtx) {
    if (sharedAudioCtx.state === "suspended") {
      void sharedAudioCtx.resume().catch(() => {});
      bindResumeListeners();
    }
    return sharedAudioCtx;
  }
  try {
    const Ctor =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!Ctor) return null;
    sharedAudioCtx = new Ctor();
    if (sharedAudioCtx.state === "suspended") {
      void sharedAudioCtx.resume().catch(() => {});
      bindResumeListeners();
    }
    return sharedAudioCtx;
  } catch {
    return null;
  }
}

export function disposeAudioElement(audio: HTMLAudioElement): void {
  const chain = elementChains.get(audio);
  if (chain) {
    try {
      chain.source.disconnect();
    } catch {
      // ignore
    }
    try {
      chain.gain.disconnect();
    } catch {
      // ignore
    }
    try {
      chain.limiter.disconnect();
    } catch {
      // ignore
    }
  }
  elementChains.delete(audio);
}

function ensureWebAudioChain(audio: HTMLAudioElement, initialGain?: number): WebAudioChain | null {
  if (elementChains.has(audio)) {
    return elementChains.get(audio) ?? null;
  }
  const ctx = getAudioContext();
  if (!ctx) {
    elementChains.set(audio, null);
    return null;
  }
  try {
    const source = ctx.createMediaElementSource(audio);
    const gain = ctx.createGain();
    if (initialGain !== undefined && Number.isFinite(initialGain)) {
      gain.gain.value = initialGain;
    }
    const limiter = ctx.createDynamicsCompressor();
    limiter.threshold.value = -1.0;
    limiter.knee.value = 3.0;
    limiter.ratio.value = 12.0;
    limiter.attack.value = 0.003;
    limiter.release.value = 0.1;

    source.connect(gain);
    gain.connect(limiter);
    limiter.connect(ctx.destination);

    const chain: WebAudioChain = { source, gain, limiter };
    elementChains.set(audio, chain);
    return chain;
  } catch {
    elementChains.set(audio, null);
    return null;
  }
}

function spotifyVolumeCurve(slider: number): number {
  const v = Math.max(0, Math.min(1, slider));
  if (v <= 0.001) return 0;
  // Spotify desktop native core uses a -60 dB logarithmic taper.
  const log60 = Math.pow(10, -3 * (1 - v));
  const bottomFade = v < 0.03 ? v / 0.03 : 1;
  return log60 * bottomFade;
}

export function computeSpotifyFadeSlider(baseSlider: number, linearMult: number): number {
  const v = Math.max(0, Math.min(1, baseSlider));
  const m = Math.max(0, Math.min(1, linearMult));
  if (v <= 0.001 || m <= 0.001) return 0;
  if (m >= 0.999) return v;
  return Math.max(0, Math.min(v, v + Math.log10(m) / 3));
}

export function readGainOffsetDb(): number {
  try {
    const raw = localStorage.getItem(STORAGE_OFFSET_DB);
    if (!raw) return 0;
    const parsed = Number.parseFloat(raw);
    return Number.isFinite(parsed) ? Math.max(-12, Math.min(12, parsed)) : 0;
  } catch {
    return 0;
  }
}

export function writeGainOffsetDb(db: number): number {
  const clamped = Number.isFinite(db) ? Math.max(-12, Math.min(12, Math.round(db * 2) / 2)) : 0;
  try {
    localStorage.setItem(STORAGE_OFFSET_DB, String(clamped));
  } catch {
    // ignore
  }
  return clamped;
}

export class AudioEngine {
  private audio: HTMLAudioElement;
  private normalizeEnabled = true;
  private targetLufs = -14.0;
  private trackLufs: number | null = null;
  private offsetDb = readGainOffsetDb();
  private lastSlider = 0.5;
  private lastMuted = false;
  private fadeMultiplier = 1.0;

  constructor(audio: HTMLAudioElement) {
    this.audio = audio;
  }

  setAudioElement(audio: HTMLAudioElement, immediate = false): void {
    this.audio = audio;
    this.setVolume(this.lastSlider, this.lastMuted, immediate);
  }

  ensureResumed(): void {
    getAudioContext();
  }

  dispose(): void {
    disposeAudioElement(this.audio);
  }

  setFadeMultiplier(mult: number, immediate = false): void {
    const clamped = Number.isFinite(mult) ? Math.max(0, Math.min(1, mult)) : 1;
    this.fadeMultiplier = clamped;
    this.setVolume(this.lastSlider, this.lastMuted, immediate);
  }

  getNormalizationSettings(): { enabled: boolean; targetLufs: number } {
    return { enabled: this.normalizeEnabled, targetLufs: this.targetLufs };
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

  refreshOffset(): void {
    this.offsetDb = readGainOffsetDb();
    this.setVolume(this.lastSlider, this.lastMuted);
  }

  private computeStaticGain(): number {
    this.offsetDb = readGainOffsetDb();
    if (!this.normalizeEnabled) {
      return Math.max(0.04, Math.min(2.5, Math.pow(10, this.offsetDb / 20)));
    }
    const sourceLufs = this.trackLufs ?? DEFAULT_TRACK_LUFS;
    const gainDb = this.targetLufs - sourceLufs + this.offsetDb;
    return Math.max(0.04, Math.min(2.5, Math.pow(10, gainDb / 20)));
  }

  setVolume(slider: number, muted: boolean, immediate = false): void {
    this.lastSlider = slider;
    this.lastMuted = muted;
    const targetLinear = muted
      ? 0
      : Math.max(0, Math.min(2.5, spotifyVolumeCurve(slider) * this.computeStaticGain() * this.fadeMultiplier));

    const chain = ensureWebAudioChain(this.audio, targetLinear);
    if (chain && sharedAudioCtx) {
      this.audio.volume = 1;
      try {
        const param = chain.gain.gain as AudioParam & {
          cancelAndHoldAtTime?: (t: number) => AudioParam;
        };
        const now = sharedAudioCtx.currentTime;
        if (immediate) {
          param.cancelScheduledValues(now);
          param.setValueAtTime(targetLinear, now);
        } else {
          if (typeof param.cancelAndHoldAtTime === "function") {
            param.cancelAndHoldAtTime(now);
          } else {
            const currentVal = param.value;
            param.cancelScheduledValues(now);
            param.setValueAtTime(currentVal, now);
          }
          param.setTargetAtTime(targetLinear, now, 0.012);
        }
      } catch {
        chain.gain.gain.value = targetLinear;
      }
      return;
    }

    this.audio.volume = Math.max(0, Math.min(1, targetLinear));
  }
}
