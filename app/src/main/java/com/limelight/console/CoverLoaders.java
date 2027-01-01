package com.limelight.console;

import android.content.Context;
import android.graphics.Bitmap;
import android.os.Handler;
import android.os.Looper;
import android.widget.ImageView;
import android.widget.TextView;

import com.limelight.grid.assets.ArtCache;
import com.limelight.grid.assets.ArtMemory;
import com.limelight.grid.assets.CachedAppAssetLoader;
import com.limelight.grid.assets.ChosenPictures;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.grid.assets.MemoryAssetLoader;
import com.limelight.grid.assets.NetworkAssetLoader;
import com.limelight.grid.assets.ScaledBitmap;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;

import java.lang.ref.WeakReference;
import java.util.HashMap;
import java.util.Map;
import java.util.function.Consumer;

/**
 * Covers for Home and the game detail: the library grid's own box-art loader (memory, disk, then the
 * host's /appasset), one per host. A cover is cached under the app's id and the cover version the host
 * reported, so a new cover version loads a new image.
 */
final class CoverLoaders {
    /** The art is fetched about this wide; the loader scales it down to the view. */
    private static final int ART_WIDTH_PX = 300;
    /** Decoded SteamGridDB covers, so scrolling does not decode them again. */
    private static final ArtCache INFO_COVER_CACHE = new ArtCache(ArtMemory.Kind.LOOKED_UP);

    private final Context context;
    private final String uniqueId;
    private final int coverWidthDp;
    private final int densityDpi;
    private final HeroArtLoader heroArtLoader;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final Map<String, CachedAppAssetLoader> loaders = new HashMap<>();
    private final Map<String, String> addresses = new HashMap<>();
    private Consumer<NvApp> artListener;
    private volatile boolean released;

    CoverLoaders(Context context, String uniqueId, int coverWidthDp) {
        Context appContext = context != null ? context.getApplicationContext() : null;
        this.context = appContext != null ? appContext : context;
        this.uniqueId = uniqueId;
        this.coverWidthDp = coverWidthDp;
        this.densityDpi = context.getResources().getDisplayMetrics().densityDpi;
        this.heroArtLoader = new HeroArtLoader(this.context, uniqueId);
    }

    boolean coversPending(String uuid) {
        CachedAppAssetLoader loader = loaders.get(uuid);
        return (loader != null && loader.coversPending()) || heroArtLoader.pending(uuid);
    }

    static void clearMemoryCache() {
        INFO_COVER_CACHE.clear();
    }

    /** Wide hero artwork loader paired with this cover loader set. */
    HeroArtLoader heroArt() {
        return heroArtLoader;
    }

    /** The art of the game; {@code source} is null for a game the host's library does not list. */
    static NvApp appOf(String title, int appId, ConsoleSnapshot.Source source) {
        NvApp app = new NvApp(title, appId, source != null && source.hdrSupported);
        if (source != null) {
            app.setAppUuid(source.appUuid);
            app.setStableId(source.stableId());
            app.setGameId(source.gameId);
            app.setStoreEntry(source.storeSource, source.storeId);
            app.setArtVersion(source.coverVersion == null ? "" : source.coverVersion);
        }
        return app;
    }

    /**
     * The host to load {@code source}'s cover from, or null when a native host says the game has no cover of its own:
     * {@code /appasset} would send the host's grey placeholder, so the title stands in, as with no host. A picture
     * somebody chose for the game is loaded in the host's place either way.
     */
    ComputerDetails coverHost(ComputerDetails host, NvApp app, ConsoleSnapshot.Source source) {
        // A classic host's source has no install id and no cover path, and its covers load as before.
        boolean none = source != null && source.installId != null && source.coverPath == null;
        return host == null || !none || ChosenPictures.isChosen(artKey(host, app)) ? host : null;
    }

    /** The key of the cover {@code app} shows, which changes with the cover; null without a host. */
    String artKey(ComputerDetails host, NvApp app) {
        return host == null ? null : ChosenPictures.artKey(context, host.uuid, app);
    }

    /** Shows the cover in {@code image}, or the title in {@code text} until there is one. */
    void bind(ComputerDetails host, NvApp app, ImageView image, TextView text) {
        bind(host, app, image, text, 0);
    }

    void bind(ComputerDetails host, NvApp app, ImageView image, TextView text, int posterWidthPx) {
        if (released) return;
        boolean small = posterWidthPx > 0 && posterWidthPx <= ART_WIDTH_PX / 2;
        image.setTag(null);
        if (host == null) {
            CachedAppAssetLoader.clearBoundView(image);
            text.setText(app.getAppName());
            text.setVisibility(android.view.View.VISIBLE);
            image.setImageDrawable(null);
            bindInfoCover(app, image, text, small);
            return;
        }
        loader(host).populateImageView(app, image, text, small);
    }

    private String infoCoverKey(NvApp app) {
        return app.getAssetCacheKey() + "@" + coverWidthDp;
    }

    private void applyInfoCover(NvApp app, ImageView image, TextView text, Bitmap bitmap) {
        if (image instanceof com.limelight.ui.PosterImageView) ((com.limelight.ui.PosterImageView) image).setArt(bitmap);
        else image.setImageBitmap(bitmap);
        image.setVisibility(android.view.View.VISIBLE);
        text.setVisibility(android.view.View.GONE);
        if (artListener != null) artListener.accept(app);
    }

    /**
     * A game the host says has no cover (or no host at all): with a SteamGridDB key set, its cover from the lookup
     * replaces the title once the file is there. Off the main thread; nothing shows when there is none.
     */
    private void bindInfoCover(NvApp app, ImageView image, TextView text, boolean small) {
        if (released || !GameInfo.coverWanted(context)) return;
        String cacheKey = infoCoverKey(app) + (small ? ":small" : "");
        String tag = "game-info:" + cacheKey;
        image.setTag(tag);
        Bitmap cached = INFO_COVER_CACHE.find(cacheKey);
        if (cached != null) {
            applyInfoCover(app, image, text, cached);
            return;
        }
        final Context appContext = context.getApplicationContext();
        final WeakReference<CoverLoaders> selfRef = new WeakReference<>(this);
        final WeakReference<ImageView> imageRef = new WeakReference<>(image);
        final WeakReference<TextView> textRef = new WeakReference<>(text);
        java.util.function.Consumer<java.io.File> show = file -> {
            CoverLoaders self = selfRef.get();
            ImageView targetImage = imageRef.get();
            if (file == null || self == null || self.released || targetImage == null) return;
            Bitmap bitmap = INFO_COVER_CACHE.find(cacheKey);
            if (bitmap == null) {
                // At a cover's size like the PC's own: whole, one of these takes four times the memory.
                ScaledBitmap art = new DiskAssetLoader(appContext).decodeCover(file, small);
                if (art == null) return;
                bitmap = art.bitmap;
                INFO_COVER_CACHE.put(cacheKey, bitmap);
            }
            final Bitmap ready = bitmap;
            self.mainHandler.post(() -> {
                CoverLoaders active = selfRef.get();
                ImageView boundImage = imageRef.get();
                TextView boundText = textRef.get();
                if (active == null || active.released || boundImage == null || boundText == null) return;
                if (!tag.equals(boundImage.getTag())) return;
                active.applyInfoCover(app, boundImage, boundText, ready);
            });
        };
        // A cover kept on disk comes without a request; otherwise the lookup runs on the shared worker. Both off the
        // main thread, on bounded executors, and views asking for one game share one lookup.
        GameInfo.get(appContext).cover(GameInfo.Game.of(app), show);
    }

    /** The cover if it is in memory now (never starts a load), else null. */
    Bitmap peek(ComputerDetails host, NvApp app) {
        return released || host == null ? null : loader(host).peekCover(app);
    }

    /** True once the game is known to have no artwork, so its backdrop can stay the canvas instead of waiting for one. */
    boolean lacksArt(ComputerDetails host, NvApp app) {
        return released || host == null || loader(host).hasNoArt(app);
    }

    /** Called on the main thread when a cover that was still loading has arrived (or turned out to be missing). */
    void setArtListener(Consumer<NvApp> listener) {
        if (released) return;
        artListener = listener;
        for (CachedAppAssetLoader loader : loaders.values()) loader.setArtListener(listener);
    }

    private CachedAppAssetLoader loader(ComputerDetails host) {
        String address = host.activeAddress == null ? "" : host.activeAddress.address + ":" + host.activeAddress.port;
        CachedAppAssetLoader loader = loaders.get(host.uuid);
        if (loader == null || !address.equals(addresses.get(host.uuid))) {
            if (loader != null) {
                loader.shutdown();
            }
            double divisor = Math.max(1.0, ART_WIDTH_PX / (coverWidthDp * (densityDpi / 160.0)));
            loader = new CachedAppAssetLoader(host, divisor,
                    new NetworkAssetLoader(context, uniqueId), new MemoryAssetLoader(), new DiskAssetLoader(context),
                    // Without artwork the card shows the title on the cover's own surface.
                    Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888));
            loader.setArtListener(artListener);
            loaders.put(host.uuid, loader);
            addresses.put(host.uuid, address);
        }
        return loader;
    }

    /**
     * Stops loading; call when the screen goes away. The covers in memory stay: every screen shares that cache, and
     * the one this screen returns to would have to decode all of its own again.
     */
    void release() {
        released = true;
        artListener = null;
        mainHandler.removeCallbacksAndMessages(null);
        heroArtLoader.release();
        for (CachedAppAssetLoader loader : loaders.values()) {
            loader.shutdown();
        }
        loaders.clear();
        addresses.clear();
    }
}
