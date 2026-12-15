import { extractCurrentTrack, TrackInfo, UncensorPlayer } from "./player";
import { openSettingsModal, openVersionPickerModal } from "./ui/modals";

function isTrackUri(uris: string[]): boolean {
  if (uris.length !== 1 || typeof uris[0] !== "string") return false;
  if (uris[0].startsWith("spotify:track:")) return true;
  try {
    return Spicetify.URI.fromString(uris[0])?.type === Spicetify.URI.Type.TRACK;
  } catch {
    return false;
  }
}

async function resolveTrackByUri(uri: string): Promise<TrackInfo | null> {
  const current = extractCurrentTrack();
  if (current && current.uri === uri) {
    return current;
  }

  const parsed = Spicetify.URI.fromString(uri);
  const trackId =
    parsed?.id ?? (uri.startsWith("spotify:track:") ? uri.slice("spotify:track:".length) : undefined);
  if (!trackId) return null;

  try {
    const def = Spicetify.GraphQL?.Definitions?.getTrack;
    if (def && Spicetify.GraphQL?.Request) {
      const gql = await Spicetify.GraphQL.Request(def, { uri });
      const union = gql?.data?.trackUnion;
      const title = union?.name as string | undefined;
      const items =
        (union?.artists?.items as Array<{ profile?: { name?: string }; name?: string }> | undefined) ?? [
          ...((union?.firstArtist?.items as Array<{ profile?: { name?: string }; name?: string }> | undefined) ??
            []),
          ...((union?.otherArtists?.items as Array<{ profile?: { name?: string }; name?: string }> | undefined) ??
            []),
        ];
      const artist = items
        .map((a) => a.profile?.name ?? a.name)
        .filter(Boolean)
        .join(", ");

      if (title && artist) {
        const durMs = Number(union?.duration?.totalMilliseconds);
        return {
          uri,
          artist,
          title,
          album: union?.albumOfTrack?.name as string | undefined,
          durationMs: Number.isFinite(durMs) && durMs > 0 ? durMs : undefined,
        };
      }
    }
  } catch {
    // fall through to spclient metadata
  }

  try {
    if (Spicetify.URI.idToHex) {
      const hex = Spicetify.URI.idToHex(trackId);
      const meta = await Spicetify.CosmosAsync.get(
        `https://spclient.wg.spotify.com/metadata/4/track/${hex}`
      );
      const title = meta?.name as string | undefined;
      const artist = (meta?.artist as Array<{ name?: string }> | undefined)
        ?.map((a) => a.name)
        .filter(Boolean)
        .join(", ");
      if (title && artist) {
        const durMs = Number(meta?.duration);
        return {
          uri,
          artist,
          title,
          album: meta?.album?.name as string | undefined,
          durationMs: Number.isFinite(durMs) && durMs > 0 ? durMs : undefined,
        };
      }
    }
  } catch {
    // fall through to Web API
  }

  try {
    const data = await Spicetify.CosmosAsync.get(`https://api.spotify.com/v1/tracks/${trackId}`);
    const title = data?.name as string | undefined;
    const artist = (data?.artists as Array<{ name?: string }> | undefined)
      ?.map((a) => a.name)
      .filter(Boolean)
      .join(", ");

    if (!title || !artist) return null;

    const durMs = Number(data?.duration_ms);
    return {
      uri,
      artist,
      title,
      album: data?.album?.name as string | undefined,
      coverUrl: data?.album?.images?.[0]?.url as string | undefined,
      durationMs: Number.isFinite(durMs) && durMs > 0 ? durMs : undefined,
    };
  } catch {
    return null;
  }
}

const ICON_REPLACE_ONCE = `<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M8 1a7 7 0 1 0 6.93 8h-1.52A5.5 5.5 0 1 1 8 2.5c1.58 0 3 .67 4.01 1.74L9.75 6.5H15V1.25l-1.93 1.93A6.97 6.97 0 0 0 8 1z"/><path d="M6.75 5.25v5.5L11 8 6.75 5.25z"/></svg>`;
const ICON_PERMANENT = `<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M8 1.25a6.75 6.75 0 1 0 0 13.5 6.75 6.75 0 0 0 0-13.5zM2.75 8a5.25 5.25 0 0 1 8.42-4.18L3.82 11.17A5.22 5.22 0 0 1 2.75 8zm5.25 5.25c-1.15 0-2.21-.37-3.08-1l7.35-7.35A5.25 5.25 0 0 1 8 13.25z"/></svg>`;
const ICON_EXCLUDE = `<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M8 1.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM3 8a5 5 0 0 1 8.03-3.97L4.03 11.03A4.98 4.98 0 0 1 3 8zm5 5a4.98 4.98 0 0 1-3.03-1.03l7-7A5 5 0 0 1 8 13z"/></svg>`;
const ICON_PICKER = `<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M2 3.5h12v1.5H2V3.5zm0 3.75h12v1.5H2v-1.5zm0 3.75h8v1.5H2V11z"/></svg>`;
const ICON_DOWNLOAD = `<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M7.25 1.5v7.69L4.78 6.72 3.72 7.78 8 12.06l4.28-4.28-1.06-1.06-2.47 2.47V1.5h-1.5zM2.5 13v1.5h11V13h-11z"/></svg>`;
const ICON_SETTINGS = `<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M9.4 1.5l.4 1.65c.46.15.9.37 1.3.66l1.56-.62 1.15 1.99-1.16 1.24c.05.35.08.7.08 1.08s-.03.73-.08 1.08l1.16 1.24-1.15 1.99-1.56-.62c-.4.29-.84.51-1.3.66l-.4 1.65H6.6l-.4-1.65a5.2 5.2 0 0 1-1.3-.66l-1.56.62-1.15-1.99 1.16-1.24A5.5 5.5 0 0 1 3.27 8c0-.38.03-.73.08-1.08L2.19 5.68 3.34 3.69l1.56.62c.4-.29.84-.51 1.3-.66L6.6 1.5h2.8zM8 5.75A2.25 2.25 0 1 0 8 10.25 2.25 2.25 0 0 0 8 5.75z"/></svg>`;

function withTrack(uris: string[], handler: (track: TrackInfo) => Promise<void> | void): void {
  const uri = uris[0];
  if (!uri) return;
  void (async () => {
    const track = await resolveTrackByUri(uri);
    if (!track) {
      Spicetify.showNotification("Не удалось получить данные трека", true);
      return;
    }
    await handler(track);
  })();
}

export function registerContextMenu(player: UncensorPlayer): void {
  const replaceOnceItem = new Spicetify.ContextMenu.Item(
    "Заменить сейчас (разово)",
    (uris) => withTrack(uris, (t) => player.replaceOnce(t)),
    isTrackUri,
    ICON_REPLACE_ONCE
  );

  const permanentItem = new Spicetify.ContextMenu.Item(
    "Всегда заменять / убрать из списка",
    (uris) => withTrack(uris, (t) => player.togglePermanentTrack(t)),
    isTrackUri,
    ICON_PERMANENT
  );

  const excludeItem = new Spicetify.ContextMenu.Item(
    "Не заменять (исключить / вернуть)",
    (uris) => withTrack(uris, (t) => player.toggleExcludedTrack(t)),
    isTrackUri,
    ICON_EXCLUDE
  );

  const pickVersionItem = new Spicetify.ContextMenu.Item(
    "Выбрать версию на SoundCloud...",
    (uris) => withTrack(uris, (t) => openVersionPickerModal(player, t)),
    isTrackUri,
    ICON_PICKER
  );

  const downloadItem = new Spicetify.ContextMenu.Item(
    "Скачать локально (/download)",
    (uris) => withTrack(uris, (t) => player.downloadTrackToDisk(t)),
    isTrackUri,
    ICON_DOWNLOAD
  );

  const settingsItem = new Spicetify.ContextMenu.Item(
    "Настройки Uncensor...",
    () => openSettingsModal(player),
    isTrackUri,
    ICON_SETTINGS
  );

  if (typeof Spicetify.ContextMenu.SubMenu === "function") {
    const submenu = new Spicetify.ContextMenu.SubMenu(
      "Uncensor",
      [replaceOnceItem, permanentItem, excludeItem, pickVersionItem, downloadItem, settingsItem],
      isTrackUri
    );
    submenu.register();
    return;
  }

  replaceOnceItem.register();
  permanentItem.register();
  excludeItem.register();
  pickVersionItem.register();
  downloadItem.register();
  settingsItem.register();
}
