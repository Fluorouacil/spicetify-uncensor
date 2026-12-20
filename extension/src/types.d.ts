declare namespace Spicetify {
  interface Artist {
    name?: string;
    uri?: string;
  }

  interface Album {
    name?: string;
    uri?: string;
    images?: Array<{ url?: string }>;
  }

  interface TrackMetadata {
    title?: string;
    artist_name?: string;
    album_title?: string;
    image_url?: string;
    image_large_url?: string;
    image_xlarge_url?: string;
  }

  interface PlayerTrack {
    uri?: string;
    name?: string;
    artists?: Artist[];
    album?: Album;
    metadata?: TrackMetadata;
    duration?: { milliseconds?: number };
  }

  interface PlayerData {
    item?: PlayerTrack;
    isPaused?: boolean;
    repeat?: number;
  }

  interface PlayerEvent {
    data?: unknown;
  }

  namespace Player {
    const data: PlayerData | undefined;
    function addEventListener(type: "songchange" | "onplaypause" | "onprogress", cb: (e: PlayerEvent) => void): void;
    function isPlaying(): boolean;
    function getProgress(): number;
    function getDuration(): number;
    function getRepeat(): number;
    function getVolume(): number;
    function setVolume(volume: number): void;
    function getMute(): boolean;
    function setMute(mute: boolean): void;
    function seek(position: number): void;
    function play(): void;
    function pause(): void;
    function playUri(uri: string): Promise<void>;
  }

  namespace ContextMenu {
    class Item {
      constructor(
        name: string,
        onClick: (uris: string[]) => void,
        shouldAdd?: (uris: string[]) => boolean,
        icon?: string
      );
      register(): void;
      deregister(): void;
    }

    class SubMenu {
      constructor(
        name: string,
        subItems: Item[],
        shouldAdd?: (uris: string[]) => boolean,
        isDisabled?: boolean
      );
      register(): void;
      deregister(): void;
    }
  }

  namespace Topbar {
    class Button {
      element: HTMLElement;
      constructor(
        label: string,
        icon: string,
        onClick: () => void,
        disabled?: boolean,
        isRight?: boolean
      );
      register(): void;
      deregister(): void;
    }
  }

  namespace URI {
    const Type: {
      TRACK: string;
    };
    function fromString(uri: string): { type: string; id?: string } | null;
    const idToHex: ((id: string) => string) | undefined;
  }

  namespace CosmosAsync {
    function get(url: string): Promise<any>;
  }

  namespace GraphQL {
    const Definitions: Record<string, any>;
    function Request(def: any, vars: Record<string, any>): Promise<any>;
  }

  namespace Queue {
    const nextTracks:
      | Array<{
          contextTrack?: {
            uri?: string;
            metadata?: Record<string, string>;
          };
        }>
      | undefined;
  }

  namespace Platform {
    const SettingsAPI: any;
    const ConnectAPI: any;
    const PlayerAPI: any;
    const Registry:
      | {
          _map?: Map<{ description?: string }, any>;
        }
      | undefined;
  }

  function showNotification(message: string, isError?: boolean, msTimeout?: number): void;
}
