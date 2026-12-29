package com.limelight.nvstream.jni;

/**
 * Pure-JDK JNI bridge to Rust's cross-host console repository (`nightjar_core::console`),
 * persistent console stores (`console-library/`, `hidden_apps.json`, `console_recents.json`,
 * `console_favourites.json`), Home filter/sort/search projections, Game detail state, and
 * pure native API JSON/policy helpers.
 */
public final class NightjarConsoleJni {
    static {
        NightjarJni.ensureLibraryLoaded();
    }

    /** Transport callback invoked by Rust worker threads for tests / demo transports. */
    public interface TransportCallback {
        String call(String hostUuid, String op, String arg);
    }

    private NightjarConsoleJni() {
    }

    // Repository lifecycle & one-time legacy SharedPreferences migration
    public static native long repoCreate(String baseDir);
    public static native void repoDestroy(long handle);
    public static native void repoClearCache(long handle);
    public static native String repoImportLegacy(
            long handle,
            String recentsJson,
            String favouritesJson,
            String hiddenEntriesJson);

    // Snapshot, refresh & library actions
    public static native String repoCached(long handle, String hostsJson);
    public static native String repoRefresh(
            long handle,
            String hostsJson,
            byte[] certDer,
            byte[] keyPkcs8,
            String uniqueId,
            long nowMs,
            TransportCallback callback);
    public static native String repoAddToLibrary(
            long handle,
            String hostJson,
            String gameId,
            byte[] certDer,
            byte[] keyPkcs8,
            String uniqueId,
            TransportCallback callback);

    // Favourites, recents, hidden state & cleanup
    public static native boolean repoSetFavourite(long handle, String entryJson, boolean starred);
    public static native int repoPrepareFavouritesExport(long handle, boolean confirmEmpty);
    public static native String repoStarredIndices(long handle, String candidates);
    public static native boolean repoIsFavourite(
            long handle,
            String hostId,
            String installId,
            int appId);
    public static native boolean repoSetHidden(long handle, String keysJson, boolean hidden);
    public static native void repoRecordLaunch(long handle, String recentJson);
    public static native String repoRecents(long handle);
    public static native void repoForgetHost(long handle, String hostId);
    public static native String repoHiddenOf(long handle, String hostId);
    public static native String repoHiddenIds(long handle, String hostId);
    public static native boolean repoHiddenSetApp(
            long handle,
            String hostId,
            int appId,
            String stableId,
            boolean hidden);
    public static native String repoHiddenFollowing(
            long handle,
            String hostId,
            String gamesJson);
    public static native String repoHiddenChanged(
            long handle,
            String hostId,
            String shownJson,
            String hiddenJson);
    public static native boolean repoHasAnyLibrary(String baseDir, String excludedHostsJson);
    public static native boolean repoHasLibrary(String baseDir, String hostId);
    public static native String repoFindCachedLibraryCover(
            String baseDir,
            String hostId,
            int appId,
            String installId);

    // Pictures chosen for the PCs' apps (com.limelight.grid.assets.ChosenPictures)
    /** The chosen picture's name, empty for Nightjar's own tile, null when nothing was chosen. */
    public static native String pictureOf(
            String baseDir,
            String hostId,
            String installId,
            String appUuid,
            int appId,
            String title);
    /** Keeps an image's bytes, or Nightjar's own tile for null; the name as above, null when it could not be kept. */
    public static native String pictureChoose(
            String baseDir,
            String hostId,
            String installId,
            String appUuid,
            int appId,
            String title,
            byte[] picture);
    public static native boolean pictureAutomatic(
            String baseDir,
            String hostId,
            String installId,
            String appUuid,
            int appId,
            String title);

    // Pure JSON / policy helpers
    public static native String parseAdded(String rawJson, String gameId);
    public static native String parseCapabilitiesLenient(String rawJson);
    public static native String coopProblemKind(int status, String code, String message);
    public static native boolean guestsEnded(String reason);
    /** The place of the PC's words in {@code nightjar_policy::http::GuestNotice}, or -1 when they are no word to a guest. */
    public static native int guestNotice(String message);
}
