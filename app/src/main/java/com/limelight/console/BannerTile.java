/** A small local banner for one bound tile. A scroll never competes with the stage for a full-size decode. */
package com.limelight.console;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.BitmapRegionDecoder;
import android.graphics.Rect;
import android.os.Handler;
import android.os.Looper;
import android.view.View;
import android.widget.ImageView;
import android.widget.TextView;

import com.limelight.grid.assets.ArtCache;
import com.limelight.grid.assets.ArtMemory;
import com.limelight.grid.assets.CachedAppAssetLoader;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;

import java.io.File;
import java.io.IOException;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

final class BannerTile implements Runnable {
    private static final ArtCache CACHE = new ArtCache(ArtMemory.Kind.TILES);
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final ThreadPoolExecutor IO = new ThreadPoolExecutor(0, 1, 15, TimeUnit.SECONDS,
            new LinkedBlockingQueue<>(64), task -> new Thread(task, "banner-tile"),
            new ThreadPoolExecutor.DiscardOldestPolicy());

    private final HeroArtLoader loader;
    private final ComputerDetails pc;
    private final NvApp app;
    private final ConsoleSnapshot.Source source;
    private final ImageView image;
    private final TextView fallback;
    private final int width, height;
    private final String key;
    private volatile boolean cancelled;

    static BannerTile bind(HeroArtLoader loader, ComputerDetails pc, NvApp app, ConsoleSnapshot.Source source,
                           ImageView image, TextView fallback, int width, int height) {
        if (width <= 0 || height <= 0 || !loader.mayHave(pc, app, source)) return null;
        BannerTile tile = new BannerTile(loader, pc, app, source, image, fallback, width, height);
        Bitmap art = CACHE.find(tile.key);
        if (art != null) tile.show(art);
        else IO.execute(tile);
        return tile;
    }

    private BannerTile(HeroArtLoader loader, ComputerDetails pc, NvApp app, ConsoleSnapshot.Source source,
                       ImageView image, TextView fallback, int width, int height) {
        this.loader = loader;
        this.pc = pc;
        this.app = app;
        this.source = source;
        this.image = image;
        this.fallback = fallback;
        this.width = width;
        this.height = height;
        key = HeroArtLoader.keyOf(pc, app, source) + ":" + width + "x" + height;
    }

    void cancel() {
        cancelled = true;
        IO.remove(this);
    }

    @Override public void run() {
        if (cancelled) return;
        try {
            File file = loader.cachedFile(pc, app, source);
            if (file == null || cancelled) return;
            Bitmap small = crop(file, width, height);
            if (small == null || cancelled) return;
            CACHE.put(key, small);
            MAIN.post(() -> show(small));
        } catch (IOException | RuntimeException | OutOfMemoryError unavailable) {
            // The bound poster or the title remains visible.
        }
    }

    /** Decode just the central region. Sampling must leave enough pixels along both axes. */
    static Bitmap crop(File file, int width, int height) throws IOException {
        BitmapRegionDecoder decoder = BitmapRegionDecoder.newInstance(file.getPath(), false);
        if (decoder == null) return null;
        try {
            int w = decoder.getWidth(), h = decoder.getHeight();
            int cw = Math.min(w, Math.max(1, Math.round(h * (float) width / height)));
            int ch = Math.min(h, Math.max(1, Math.round(w * (float) height / width)));
            int x = (w - cw) / 2, y = (h - ch) / 2;
            BitmapFactory.Options opts = new BitmapFactory.Options();
            opts.inSampleSize = Integer.highestOneBit(Math.max(1, Math.min(cw / width, ch / height)));
            Bitmap art = decoder.decodeRegion(new Rect(x, y, x + cw, y + ch), opts);
            if (art == null) return null;
            Bitmap result = Bitmap.createScaledBitmap(art, width, height, true);
            if (result != art) art.recycle();
            return result;
        } finally {
            decoder.recycle();
        }
    }

    private void show(Bitmap art) {
        if (cancelled) return;
        CachedAppAssetLoader.clearBoundView(image);
        image.setTag(null);
        image.setImageBitmap(art);
        image.setVisibility(View.VISIBLE);
        fallback.setVisibility(View.GONE);
    }
}
