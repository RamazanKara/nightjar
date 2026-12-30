/** What the plugin's backend answers. The parts from Nightjar are docs/json-interface.md's. */

export interface Refusal {
  code: string;
  message: string;
}

/** Every answer: its own fields when `ok`, else `error`. */
export type Answer<T> = ({ ok: true; error?: undefined } & T) | { ok: false; error: Refusal };

export interface NightjarCopy {
  kind: "flatpak" | "appimage";
  version: string | null;
}

export interface Host {
  id: string;
  name: string;
  state: "on" | "playing" | "away" | "unpaired";
  can_wake: boolean;
  running: { id: number; uuid: string; name: string | null } | null;
}

export interface Game {
  id: number;
  uuid: string;
  name: string;
  running: boolean;
  /** Missing from a Nightjar before 8.3.0. */
  can_quit?: boolean;
  favourite: boolean;
  hidden: boolean;
  /** Seconds since 1970. */
  last_played: number | null;
  /** A file on this device. */
  cover: string | null;
  /** The game's own entry in the Steam library, if the player made one. */
  steam_app_id: number | null;
}

/** The last second's measurements; null is not measured. */
export interface Live {
  shown_fps: number | null;
  received_fps: number | null;
  mbps: number | null;
  network_ms: number | null;
  host_ms: number | null;
  decode_ms: number | null;
  loss_percent: number | null;
}

export interface Stream {
  host: string;
  host_name: string;
  /** Its uuid, empty where the PC has none. */
  game: string;
  game_id: number;
  game_name: string;
  width: number;
  height: number;
  fps: number;
  hdr: boolean;
  codec: string;
  bitrate_kbps: number;
  seconds: number;
  live: Live;
}

export interface NightjarState {
  /** A Nightjar window is open. */
  open: boolean;
  starting: boolean;
  stream: Stream | null;
}

/** 0 is the display's own size or rate, and an automatic bitrate. */
export interface StreamSettings {
  width: number;
  height: number;
  /** The percentage of this screen's size that 0 stands for. */
  native_scale: number;
  fps: number;
  bitrate_kbps: number;
  hdr: boolean;
}

/** What a Steam shortcut of the plugin must say. */
export interface ShortcutSpec {
  /** The game it belongs to; null for the panel's own. */
  key: string | null;
  shortcut_name: string;
  exe: string;
  start_dir: string;
  launch_options: string;
  managed_app_id: number | null;
  /** The key of the game's own entry when that one still starts another copy of Nightjar. */
  moved_entry: string | null;
}
