import { extractCurrentTrack, TrackInfo, UncensorPlayer } from "./player";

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
  const trackId = parsed?.id ?? (uri.startsWith("spotify:track:") ? uri.slice("spotify:track:".length) : undefined);
  if (!trackId) return null;

  try {
    const def = Spicetify.GraphQL?.Definitions?.getTrack;
    if (def && Spicetify.GraphQL?.Request) {
      const gql = await Spicetify.GraphQL.Request(def, { uri });
      const union = gql?.data?.trackUnion;
      const title = union?.name as string | undefined;
      const items =
        (union?.artists?.items as Array<{ profile?: { name?: string }; name?: string }> | undefined) ??
        [
          ...((union?.firstArtist?.items as Array<{ profile?: { name?: string }; name?: string }> | undefined) ?? []),
          ...((union?.otherArtists?.items as Array<{ profile?: { name?: string }; name?: string }> | undefined) ?? []),
        ];
      const artist = items
        .map((a) => a.profile?.name ?? a.name)
        .filter(Boolean)
        .join(", ");

      if (title && artist) {
        return {
          uri,
          artist,
          title,
          album: union?.albumOfTrack?.name as string | undefined,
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
        return {
          uri,
          artist,
          title,
          album: meta?.album?.name as string | undefined,
        };
      }
    }
  } catch {
    // fall through to Web API
  }

  try {
    const data = await Spicetify.CosmosAsync.get(
      `https://api.spotify.com/v1/tracks/${trackId}`
    );
    const title = data?.name as string | undefined;
    const artist = (data?.artists as Array<{ name?: string }> | undefined)
      ?.map((a) => a.name)
      .filter(Boolean)
      .join(", ");

    if (!title || !artist) return null;

    return {
      uri,
      artist,
      title,
      album: data?.album?.name as string | undefined,
      coverUrl: data?.album?.images?.[0]?.url as string | undefined,
    };
  } catch {
    return null;
  }
}

const ICON_REPLACE_ONCE = `<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M8 1a7 7 0 1 0 6.93 8h-1.52A5.5 5.5 0 1 1 8 2.5c1.58 0 3 .67 4.01 1.74L9.75 6.5H15V1.25l-1.93 1.93A6.97 6.97 0 0 0 8 1z"/><path d="M6.75 5.25v5.5L11 8 6.75 5.25z"/></svg>`;
const ICON_PERMANENT = `<svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M8 1.25a6.75 6.75 0 1 0 0 13.5 6.75 6.75 0 0 0 0-13.5zM2.75 8a5.25 5.25 0 0 1 8.42-4.18L3.82 11.17A5.22 5.22 0 0 1 2.75 8zm5.25 5.25c-1.15 0-2.21-.37-3.08-1l7.35-7.35A5.25 5.25 0 0 1 8 13.25z"/></svg>`;

export function registerContextMenu(player: UncensorPlayer): void {
  const replaceOnceItem = new Spicetify.ContextMenu.Item(
    "Заменить на оригинал (Uncensor)",
    (uris) => {
      const uri = uris[0];
      if (!uri) return;
      void (async () => {
        const track = await resolveTrackByUri(uri);
        if (!track) {
          Spicetify.showNotification("Не удалось получить данные трека", true);
          return;
        }
        await player.replaceOnce(track);
      })();
    },
    isTrackUri,
    ICON_REPLACE_ONCE
  );

  const permanentItem = new Spicetify.ContextMenu.Item(
    "Всегда заменять на оригинал (Uncensor)",
    (uris) => {
      const uri = uris[0];
      if (!uri) return;
      void (async () => {
        const track = await resolveTrackByUri(uri);
        if (!track) {
          Spicetify.showNotification("Не удалось получить данные трека", true);
          return;
        }
        await player.togglePermanentTrack(track);
      })();
    },
    isTrackUri,
    ICON_PERMANENT
  );

  replaceOnceItem.register();
  permanentItem.register();
}
