/** A small local banner for one bound tile. A scroll never competes with the stage for a full-size decode. */
package com.limelight.console;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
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
    private final int width;
    private final String key;
    private volatile boolean cancelled;

    static BannerTile bind(HeroArtLoader loader, ComputerDetails pc, NvApp app, ConsoleSnapshot.Source source,
                           ImageView image, TextView fallback, int width) {
        if (!loader.mayHave(pc, app, source)) return null;
        BannerTile tile = new BannerTile(loader, pc, app, source, image, fallback, width);
        Bitmap art = CACHE.find(tile.key);
        if (art != null) tile.show(art);
        else IO.execute(tile);
        return tile;
    }

    private BannerTile(HeroArtLoader loader, ComputerDetails pc, NvApp app, ConsoleSnapshot.Source source,
                       ImageView image, TextView fallback, int width) {
        this.loader = loader;
        this.pc = pc;
        this.app = app;
        this.source = source;
        this.image = image;
        this.fallback = fallback;
        this.width = Math.max(128, Math.min(512, width));
        key = HeroArtLoader.keyOf(pc, app, source) + ":" + this.width;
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
            BitmapFactory.Options opts = new BitmapFactory.Options();
            opts.inJustDecodeBounds = true;
            BitmapFactory.decodeFile(file.getPath(), opts);
            if (opts.outWidth <= 0 || opts.outHeight <= 0 || cancelled) return;
            opts.inJustDecodeBounds = false;
            opts.inSampleSize = 1;
            int edge = Math.max(opts.outWidth, opts.outHeight);
            while (edge / opts.inSampleSize > width * 3 / 2) opts.inSampleSize *= 2;
            Bitmap small = BitmapFactory.decodeFile(file.getPath(), opts);
            if (small == null || cancelled) return;
            CACHE.put(key, small);
            MAIN.post(() -> show(small));
        } catch (RuntimeException | OutOfMemoryError unavailable) {
            // The bound poster or the title remains visible.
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
