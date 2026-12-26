/**
 * The Steam shortcuts of the plugin: the panel's own, which every start from the panel goes
 * through, and one for each game put into the Steam library. Gamescope shows only what Steam
 * started (nightjar#340).
 */

import type { ShortcutSpec } from "./types";

const SHORTCUT_APP_TYPE = 1073741824;
const SHORTCUT_WAIT_POLL_MS = 50;
const SHORTCUT_WAIT_TIMEOUT_MS = 5000;
const MANAGED_SHORTCUT_LOOKUP_MS = 500;
const LAUNCH_OPTIONS_SETTLE_MS = 150;

/** What is known of one shortcut between a creation Steam has not confirmed and its saved id. */
interface Slot {
  pending: number | null;
  saved: number | null;
}

/** By the shortcut's key; the panel's own has none. */
const slots = new Map<string | null, Slot>();
let launchQueue: Promise<void> = Promise.resolve();

interface SteamAppOverview {
  appid?: number;
  app_type?: number;
  display_name?: string;
  gameid?: string;
  BIsShortcut?: () => boolean;
}

interface SteamAppStore {
  GetAppOverviewByAppID?: (appId: number) => SteamAppOverview | null | undefined;
}

interface SteamAppsApi {
  AddShortcut?: (
    appName: string,
    executablePath: string,
    startDir: string,
    launchOptions: string,
  ) => number | string | Promise<number | string>;
  SetShortcutName?: (appId: number, name: string) => void | Promise<void>;
  SetShortcutExe?: (appId: number, exePath: string) => void | Promise<void>;
  SetShortcutStartDir?: (appId: number, startDir: string) => void | Promise<void>;
  SetShortcutLaunchOptions?: (
    appId: number,
    options: string,
  ) => void | Promise<void>;
  RemoveShortcut?: (appId: number) => void | Promise<void>;
  /** `image` is base64 without a data URL's head. */
  SetCustomArtworkForApp?: (
    appId: number,
    image: string,
    extension: string,
    kind: number,
  ) => unknown;
  TerminateApp?: (gameId: string, force: boolean) => void;
  RunGame?: (
    gameId: string,
    launchOption?: string,
    unRungameFlags?: number,
    eLaunchSource?: number,
  ) => void | Promise<void>;
}

interface SteamGlobals {
  SteamClient?: {
    Apps?: SteamAppsApi;
  };
  appStore?: SteamAppStore;
}

export interface SteamLaunchResult {
  launched: boolean;
  error: string | null;
}

interface PreparedShortcut {
  appId: number;
  gameId: string;
  /** Why there is none; the ids then mean nothing. */
  error: string | null;
}

const NOT_CONFIRMED = "Steam did not confirm the Nightjar shortcut.";

function failed(error: string): PreparedShortcut {
  return { appId: 0, gameId: "", error };
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** Computes Steam's 64-bit gameid string from a 32-bit non-Steam shortcut AppID. */
export function shortcutGameId(appId: number): string {
  const unsigned = BigInt(appId >>> 0);
  return ((unsigned << 32n) | 0x02000000n).toString();
}

/** Resets module-level shortcut state between tests. */
export function resetSteamShortcutStateForTests(): void {
  slots.clear();
  launchQueue = Promise.resolve();
}

function slotOf(spec: ShortcutSpec): Slot {
  let slot = slots.get(spec.key);
  if (!slot) {
    slot = { pending: null, saved: null };
    slots.set(spec.key, slot);
  }
  return slot;
}

function steamGlobals(): SteamGlobals {
  return globalThis as unknown as SteamGlobals;
}

function isShortcutOverview(overview: SteamAppOverview): boolean {
  return typeof overview.BIsShortcut === "function"
    ? overview.BIsShortcut()
    : overview.app_type === SHORTCUT_APP_TYPE;
}

function getShortcutOverview(appId: number): SteamAppOverview | null {
  const overview = steamGlobals().appStore?.GetAppOverviewByAppID?.(appId);
  if (!overview) {
    return null;
  }
  return isShortcutOverview(overview) ? overview : null;
}

function overviewMatchesAppId(overview: SteamAppOverview, appId: number): boolean {
  return overview.appid === undefined || (overview.appid >>> 0) === appId;
}

function executableBasename(exe: string): string {
  const trimmed = exe.trim();
  if (!trimmed) {
    return "";
  }
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] ?? "";
}

function isAcceptableShortcutName(
  overview: SteamAppOverview,
  spec: ShortcutSpec,
): boolean {
  const displayName = overview.display_name ?? "";
  if (displayName.length === 0 || displayName === spec.shortcut_name) {
    return true;
  }
  const basename = executableBasename(spec.exe);
  return basename.length > 0 && displayName === basename;
}

async function waitForShortcutOverview(appId: number): Promise<SteamAppOverview | null> {
  if (typeof steamGlobals().appStore?.GetAppOverviewByAppID !== "function") {
    return null;
  }
  const expected = appId >>> 0;
  const deadline = Date.now() + SHORTCUT_WAIT_TIMEOUT_MS;
  while (Date.now() < deadline) {
    const overview = getShortcutOverview(expected);
    if (overview && overviewMatchesAppId(overview, expected)) {
      return overview;
    }
    await delay(SHORTCUT_WAIT_POLL_MS);
  }
  const overview = getShortcutOverview(expected);
  return overview && overviewMatchesAppId(overview, expected) ? overview : null;
}

async function findReusableManagedShortcut(
  appId: number,
  spec: ShortcutSpec,
): Promise<SteamAppOverview | null> {
  const basename = executableBasename(spec.exe);
  const deadline = Date.now() + MANAGED_SHORTCUT_LOOKUP_MS;
  while (true) {
    const overview = getShortcutOverview(appId);
    if (overview) {
      if (!overviewMatchesAppId(overview, appId)) {
        return null;
      }
      const displayName = overview.display_name ?? "";
      if (displayName === spec.shortcut_name) {
        return overview;
      }
      // Keep polling briefly while the name is still empty or the transient exe basename
      // (for example, a delayed SetShortcutName reflection), but reject any unrelated name
      // immediately and never accept the exe basename alone as proof of persisted ownership.
      const mayStillBeRenaming =
        displayName.length === 0 || (basename.length > 0 && displayName === basename);
      if (!mayStillBeRenaming) {
        return null;
      }
    }
    if (Date.now() >= deadline) {
      return null;
    }
    await delay(SHORTCUT_WAIT_POLL_MS);
  }
}

/** The shortcut kept in `slot`, once Steam shows it; one that is gone or not ours is forgotten. */
async function resolveKept(
  slot: Slot,
  kept: keyof Slot,
  spec: ShortcutSpec,
  rejectedIds: ReadonlySet<number>,
): Promise<number | null> {
  const id = slot[kept];
  if (id === null) {
    return null;
  }
  const deadline = Date.now() + MANAGED_SHORTCUT_LOOKUP_MS;
  while (!rejectedIds.has(id)) {
    const overview = getShortcutOverview(id);
    if (overview) {
      if (overviewMatchesAppId(overview, id) && isAcceptableShortcutName(overview, spec)) {
        return id;
      }
      break;
    }
    if (Date.now() >= deadline) {
      break;
    }
    await delay(SHORTCUT_WAIT_POLL_MS);
  }
  slot[kept] = null;
  return null;
}

/** Creates or updates the shortcut `spec` describes. Runs one at a time. */
async function prepareSerialized(
  spec: ShortcutSpec,
  saveManagedId: (appId: number) => Promise<void>,
): Promise<PreparedShortcut> {
  const apps = steamGlobals().SteamClient?.Apps;
  if (
    !apps ||
    typeof steamGlobals().appStore?.GetAppOverviewByAppID !== "function" ||
    typeof apps.AddShortcut !== "function" ||
    typeof apps.SetShortcutName !== "function" ||
    typeof apps.SetShortcutExe !== "function" ||
    typeof apps.SetShortcutLaunchOptions !== "function" ||
    typeof apps.RunGame !== "function"
  ) {
    return failed("Steam does not offer shortcuts to plugins here.");
  }
  const slot = slotOf(spec);

  try {
    let appId: number | null = null;
    let needsSave = false;
    let managedAppId: number | null = null;
    const rejectedIds = new Set<number>();

    if (
      typeof spec.managed_app_id === "number" &&
      Number.isInteger(spec.managed_app_id) &&
      spec.managed_app_id > 0 &&
      spec.managed_app_id <= 0xffffffff
    ) {
      managedAppId = spec.managed_app_id >>> 0;
      const overview = await findReusableManagedShortcut(managedAppId, spec);
      if (overview) {
        appId = managedAppId;
        needsSave = slot.pending === managedAppId;
      } else {
        rejectedIds.add(managedAppId);
        if (slot.pending === managedAppId) {
          slot.pending = null;
        }
        if (slot.saved === managedAppId) {
          slot.saved = null;
        }
      }
    }

    if (appId === null) {
      appId = await resolveKept(slot, "pending", spec, rejectedIds);
      needsSave = appId !== null;
    }

    if (appId === null && slot.saved !== managedAppId) {
      appId = await resolveKept(slot, "saved", spec, rejectedIds);
    }

    if (appId === null) {
      const created = await Promise.resolve(
        apps.AddShortcut(
          spec.shortcut_name,
          spec.exe,
          spec.start_dir,
          spec.launch_options,
        ),
      );
      const numeric = Number(created);
      if (!Number.isInteger(numeric) || numeric <= 0 || numeric > 0xffffffff) {
        return failed("Steam did not return a valid shortcut AppID for Nightjar.");
      }
      appId = numeric >>> 0;
      if (rejectedIds.has(appId)) {
        return failed(NOT_CONFIRMED);
      }
      slot.pending = appId;
      const shortcut = await waitForShortcutOverview(appId);
      if (!shortcut) {
        return failed(NOT_CONFIRMED);
      }
      if (!isAcceptableShortcutName(shortcut, spec)) {
        slot.pending = null;
        return failed(NOT_CONFIRMED);
      }
      needsSave = true;
    }

    // Update only the plugin-owned shortcut so any user-created Nightjar shortcuts stay intact.
    await Promise.resolve(apps.SetShortcutName(appId, spec.shortcut_name));
    if (needsSave || slot.pending === appId) {
      await saveManagedId(appId);
      if (slot.pending === appId) {
        slot.pending = null;
      }
      slot.saved = appId;
    }
    await Promise.resolve(apps.SetShortcutExe(appId, spec.exe));
    if (typeof apps.SetShortcutStartDir === "function") {
      await Promise.resolve(apps.SetShortcutStartDir(appId, spec.start_dir));
    }
    await Promise.resolve(apps.SetShortcutLaunchOptions(appId, spec.launch_options));
    await delay(LAUNCH_OPTIONS_SETTLE_MS);

    const rawOverview = steamGlobals().appStore?.GetAppOverviewByAppID?.(appId) ?? null;
    if (
      rawOverview !== null &&
      (!isShortcutOverview(rawOverview) ||
        !overviewMatchesAppId(rawOverview, appId) ||
        !isAcceptableShortcutName(rawOverview, spec))
    ) {
      if (slot.pending === appId) {
        slot.pending = null;
      }
      if (slot.saved === appId) {
        slot.saved = null;
      }
      return failed(NOT_CONFIRMED);
    }
    return { appId, gameId: rawOverview?.gameid || shortcutGameId(appId), error: null };
  } catch (err) {
    return failed(err instanceof Error ? err.message : String(err));
  }
}

function oneAtATime<T>(work: () => Promise<T>): Promise<T> {
  const done = launchQueue.then(work);
  launchQueue = done.then(
    () => undefined,
    () => undefined,
  );
  return done;
}

/**
 * Launches Nightjar through Steam's own shortcut runner so gamescope tracks and focuses it in
 * Game Mode, using only the plugin's own shortcut without modifying the player's.
 */
export function launchViaSteamShortcut(
  spec: ShortcutSpec,
  saveManagedId: (appId: number) => Promise<void>,
): Promise<SteamLaunchResult> {
  return oneAtATime(async () => {
    const { gameId, error } = await prepareSerialized(spec, saveManagedId);
    return error === null ? run(gameId) : { launched: false, error };
  });
}

async function run(gameId: string): Promise<SteamLaunchResult> {
  try {
    const apps = steamGlobals().SteamClient?.Apps;
    if (!apps?.RunGame) {
      return { launched: false, error: "Steam cannot start shortcuts here." };
    }
    await apps.RunGame(gameId, "", -1, 100);
    return { launched: true, error: null };
  } catch (err) {
    return { launched: false, error: err instanceof Error ? err.message : String(err) };
  }
}

function gameIdOf(appId: number, overview: SteamAppOverview): string {
  return overview.gameid || shortcutGameId(appId);
}

/** Starts a game's own library entry as the player left it, a new name included. Null: it is gone. */
export async function launchLibraryEntry(appId: number): Promise<SteamLaunchResult | null> {
  const overview = getShortcutOverview(appId);
  return overview && run(gameIdOf(appId, overview));
}

/** Lets a game's own library entry start what `spec` says. The name the player gave it stays. */
export function repointLibraryEntry(appId: number, spec: ShortcutSpec): Promise<void> {
  return oneAtATime(async () => {
    const apps = steamGlobals().SteamClient?.Apps;
    if (!apps?.SetShortcutExe || !apps.SetShortcutLaunchOptions) {
      throw new Error("Steam does not offer shortcuts to plugins here.");
    }
    await apps.SetShortcutExe(appId, spec.exe);
    await apps.SetShortcutStartDir?.(appId, spec.start_dir);
    await apps.SetShortcutLaunchOptions(appId, spec.launch_options);
    await delay(LAUNCH_OPTIONS_SETTLE_MS);
  });
}

/** Whether Steam still has the shortcut. */
export function hasLibraryEntry(appId: number | null): appId is number {
  return appId !== null && getShortcutOverview(appId) !== null;
}

/** Asks Steam to close what the shortcut runs. */
export function closeLibraryEntry(appId: number): void {
  const overview = getShortcutOverview(appId);
  if (overview) {
    steamGlobals().SteamClient?.Apps?.TerminateApp?.(gameIdOf(appId, overview), false);
  }
}

/** Steam's places for a picture of a library entry. */
export const ART = { portrait: 0, hero: 1, wide: 3 } as const;

/** One picture as `data:image/png;base64,...`, by its place. */
export type Artwork = Partial<Record<keyof typeof ART, string>>;

/**
 * Puts a game into the Steam library with its own artwork. The entry stays when only a picture
 * fails: `missingArt` says so.
 */
export function addToLibrary(
  spec: ShortcutSpec,
  saveManagedId: (appId: number) => Promise<void>,
  artwork: Artwork,
): Promise<{ appId: number; error: string | null; missingArt: boolean }> {
  return oneAtATime(async () => {
    const { appId, error } = await prepareSerialized(spec, saveManagedId);
    if (error !== null) {
      return { appId, error, missingArt: false };
    }
    let missingArt = false;
    const apps = steamGlobals().SteamClient?.Apps;
    for (const [place, url] of Object.entries(artwork)) {
      const image = url.slice(url.indexOf(",") + 1);
      try {
        if (!apps?.SetCustomArtworkForApp) {
          throw new Error("no artwork call");
        }
        await apps.SetCustomArtworkForApp(appId, image, "png", ART[place as keyof typeof ART]);
      } catch {
        missingArt = true;
      }
    }
    return { appId, error: null, missingArt };
  });
}

/** Takes a game's entry out of the Steam library. Only ids the plugin saved come here. */
export function removeFromLibrary(appId: number): Promise<void> {
  return oneAtATime(async () => {
    if (hasLibraryEntry(appId)) {
      const apps = steamGlobals().SteamClient?.Apps;
      if (!apps?.RemoveShortcut) {
        throw new Error("Steam cannot remove shortcuts here.");
      }
      await apps.RemoveShortcut(appId);
    }
    // Steam can still show the deleted shortcut when the player adds the game back.
    for (const [key, slot] of slots) {
      if (slot.saved === appId) slot.saved = null;
      if (slot.pending === appId) slot.pending = null;
      if (slot.saved === null && slot.pending === null) slots.delete(key);
    }
  });
}
