package com.limelight.grid.assets;

import android.content.res.Resources;
import android.graphics.Bitmap;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.os.AsyncTask;
import android.view.View;
import android.view.animation.Animation;
import android.view.animation.AnimationUtils;
import android.widget.ImageView;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;

import java.io.IOException;
import java.io.InputStream;
import java.lang.ref.WeakReference;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ThreadFactory;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Asynchronous multi-tier box-art loader coordinating memory, disk, and network fetches for
 * app grid tiles and cover previews.
 */
public class CachedAppAssetLoader {
    private static final int MAX_CONCURRENT_DISK_LOADS = 3;
    private static final int MAX_CONCURRENT_NETWORK_LOADS = 3;
    private static final int MAX_CONCURRENT_CACHE_LOADS = 1;

    private static final int MAX_PENDING_NETWORK_LOADS = 40;
    private static final int MAX_PENDING_DISK_LOADS = 40;

    private static ThreadFactory daemonFactory(String prefix) {
        AtomicInteger seq = new AtomicInteger(1);
        return r -> {
            Thread t = new Thread(r, prefix + "-" + seq.getAndIncrement());
            t.setDaemon(true);
            return t;
        };
    }

    private final ThreadPoolExecutor cacheExecutor = new ThreadPoolExecutor(
            MAX_CONCURRENT_CACHE_LOADS, MAX_CONCURRENT_CACHE_LOADS,
            30, TimeUnit.SECONDS,
            new LinkedBlockingQueue<Runnable>(),
            daemonFactory("CachedAsset-Cache"),
            new ThreadPoolExecutor.DiscardPolicy());

    private final ThreadPoolExecutor foregroundExecutor = new ThreadPoolExecutor(
            MAX_CONCURRENT_DISK_LOADS, MAX_CONCURRENT_DISK_LOADS,
            30, TimeUnit.SECONDS,
            new LinkedBlockingQueue<Runnable>(MAX_PENDING_DISK_LOADS),
            daemonFactory("CachedAsset-Disk"),
            new ThreadPoolExecutor.DiscardOldestPolicy());

    private final ThreadPoolExecutor networkExecutor = new ThreadPoolExecutor(
            MAX_CONCURRENT_NETWORK_LOADS, MAX_CONCURRENT_NETWORK_LOADS,
            30, TimeUnit.SECONDS,
            new LinkedBlockingQueue<Runnable>(MAX_PENDING_NETWORK_LOADS),
            daemonFactory("CachedAsset-Net"),
            new ThreadPoolExecutor.DiscardOldestPolicy());

    private final ComputerDetails computer;
    private final double scalingDivider;
    private final NetworkAssetLoader networkLoader;
    private final MemoryAssetLoader memoryLoader;
    private final DiskAssetLoader diskLoader;
    private final Bitmap placeholderBitmap;
    private final Bitmap noAppImageBitmap;
    private volatile java.util.function.Consumer<NvApp> artListener;
    private volatile boolean shutdown;
    /** The keys of art that was looked for on disk and on the host and is not there (the host has none to send). */
    private final java.util.Set<String> withoutArt = java.util.concurrent.ConcurrentHashMap.newKeySet();

    public CachedAppAssetLoader(ComputerDetails computer, double scalingDivider,
                                NetworkAssetLoader networkLoader, MemoryAssetLoader memoryLoader,
                                DiskAssetLoader diskLoader, Bitmap noAppImageBitmap) {
        cacheExecutor.allowCoreThreadTimeOut(true);
        foregroundExecutor.allowCoreThreadTimeOut(true);
        networkExecutor.allowCoreThreadTimeOut(true);
        this.computer = computer;
        this.scalingDivider = scalingDivider;
        this.networkLoader = networkLoader;
        this.memoryLoader = memoryLoader;
        this.diskLoader = diskLoader;
        this.noAppImageBitmap = noAppImageBitmap;
        this.placeholderBitmap = Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888);
    }

    /** Told on the main thread each time a game's artwork has been loaded into memory (not when it was already there). */
    public void setArtListener(java.util.function.Consumer<NvApp> listener) {
        this.artListener = listener;
    }

    /** The decoded cover when it is in memory already; nothing is loaded for it. */
    public Bitmap peekCover(NvApp app) {
        return memoryLoader.find(computer.uuid, diskLoader.artKey(computer.uuid, app));
    }

    private LoaderTuple tuple(NvApp app) {
        return new LoaderTuple(computer, app, diskLoader.artKey(computer.uuid, app));
    }

    /** True once the art of this game has been looked for everywhere and is not to be had; false while it may still arrive. */
    public boolean hasNoArt(NvApp app) {
        String key = diskLoader.artKey(computer.uuid, app);
        // Nightjar's own tile was chosen: there is nothing to look for.
        return ChosenPictures.isOwnTile(key) || withoutArt.contains(key);
    }

    /** A disk miss can enqueue a host fetch. Include it until the view has its answer. */
    public boolean coversPending() {
        return busy(cacheExecutor) || busy(networkExecutor) || busy(foregroundExecutor);
    }

    private static boolean busy(ThreadPoolExecutor pool) {
        return !pool.getQueue().isEmpty() || pool.getActiveCount() != 0;
    }

    public void cancelBackgroundLoads() {
        cacheExecutor.getQueue().clear();
    }

    public void cancelForegroundLoads() {
        foregroundExecutor.getQueue().clear();
        networkExecutor.getQueue().clear();
    }

    public void freeCacheMemory() {
        memoryLoader.clearCache();
    }

    /** Cancels pending loads and shuts down this loader's worker pools when its owning screen is torn down. */
    public void shutdown() {
        shutdown = true;
        artListener = null;
        cancelForegroundLoads();
        cancelBackgroundLoads();
        cacheExecutor.shutdownNow();
        foregroundExecutor.shutdownNow();
        networkExecutor.shutdownNow();
    }

    private ScaledBitmap doNetworkAssetLoad(LoaderTuple tuple, LoaderTask task) {
        // Try 3 times
        for (int i = 0; i < 3; i++) {
            // Check again whether we've been cancelled or the image view is gone
            if (shutdown || (task != null && (task.isCancelled() || task.imageViewRef.get() == null))) {
                return null;
            }

            com.limelight.nvstream.AutoRateCheck.libraryRequest(computer.uuid);
            InputStream in = networkLoader.getBitmapStream(tuple);
            if (in != null) {
                // Write the stream straight to disk
                diskLoader.populateCacheWithStream(tuple, in);

                // Close the network input stream
                try {
                    in.close();
                } catch (IOException ignored) {}

                // The host's placeholder: it has no cover for this game, and asking again sends the same
                if (diskLoader.isPlaceholder(tuple)) {
                    if (task != null) task.placeholder = true;
                    return null;
                }

                // If there's a task associated with this load, we should return the bitmap
                if (task != null) {
                    // If the cached bitmap is valid, return it. Otherwise, we'll try the load again
                    ScaledBitmap bmp = diskLoader.loadBitmapFromCache(tuple, (int) scalingDivider);
                    if (bmp != null) {
                        return bmp;
                    }
                }
                else {
                    // Otherwise it's a background load and we return nothing
                    return null;
                }
            }
            // HTTP 404 is definitive for this game cover, and after the last try there is nothing to wait for.
            if (tuple.hostHasNoCover || i == 2) {
                return null;
            }

            // Wait 1 second with a bit of fuzz
            try {
                Thread.sleep((int) (1000 + (Math.random() * 500)));
            } catch (InterruptedException e) {
                e.printStackTrace();

                // InterruptedException clears the thread's interrupt status. Since we can't
                // handle that here, we will re-interrupt the thread to set the interrupt
                // status back to true.
                Thread.currentThread().interrupt();

                return null;
            }
        }

        return null;
    }

    private class LoaderTask extends AsyncTask<LoaderTuple, Void, ScaledBitmap> {
        private final WeakReference<ImageView> imageViewRef;
        private final WeakReference<TextView> textViewRef;
        private final boolean diskOnly;
        // The host sent its placeholder for this game: there is no art, and the title stands in for it.
        volatile boolean placeholder;

        private LoaderTuple tuple;

        public LoaderTask(ImageView imageView, TextView textView, boolean diskOnly) {
            this.imageViewRef = new WeakReference<>(imageView);
            this.textViewRef = new WeakReference<>(textView);
            this.diskOnly = diskOnly;
        }

        @Override
        protected ScaledBitmap doInBackground(LoaderTuple... params) {
            tuple = params[0];

            // Check whether it has been cancelled or the views are gone
            if (shutdown || isCancelled() || imageViewRef.get() == null || textViewRef.get() == null) {
                return null;
            }

            if (diskLoader.isPlaceholder(tuple)) {
                placeholder = true;
                return null;
            }

            ScaledBitmap bmp = diskLoader.loadBitmapFromCache(tuple, (int) scalingDivider);
            if (bmp == null && ChosenPictures.isChosen(tuple.cacheKey)) {
                // Nightjar's own tile was chosen: neither the PC nor the lookup is asked for a picture.
                placeholder = true;
                return null;
            }
            if (bmp == null) {
                if (!diskOnly) {
                    // Try to load the asset from the network
                    bmp = doNetworkAssetLoad(tuple, this);
                } else {
                    // Report progress to display the placeholder and spin
                    // off the network-capable task
                    publishProgress();
                }
            }

            // Cache the bitmap
            if (bmp != null) {
                memoryLoader.populateCache(tuple, bmp);
            }

            return bmp;
        }

        @Override
        protected void onProgressUpdate(Void... nothing) {
            // Do nothing if cancelled
            if (shutdown || isCancelled() || networkExecutor.isShutdown()) {
                return;
            }

            // If the current loader task for this view isn't us, do nothing
            final ImageView imageView = imageViewRef.get();
            final TextView textView = textViewRef.get();
            if (getLoaderTask(imageView) == this && textView != null) {
                // Set off another loader task on the network executor. This time our AsyncDrawable
                // will use the app image placeholder bitmap, rather than an empty bitmap.
                LoaderTask task = new LoaderTask(imageView, textView, false);
                AsyncDrawable asyncDrawable = new AsyncDrawable(imageView.getResources(), noAppImageBitmap, task);
                imageView.setImageDrawable(asyncDrawable);
                imageView.startAnimation(AnimationUtils.loadAnimation(imageView.getContext(), R.anim.boxart_fadein));
                imageView.setVisibility(View.VISIBLE);
                // Nothing on disk: the title stands in for the artwork unless the host sends some.
                textView.setVisibility(View.VISIBLE);
                try {
                    com.limelight.nvstream.AutoRateCheck.libraryRequest(computer.uuid);
                    task.executeOnExecutor(networkExecutor, tuple);
                } catch (RejectedExecutionException ignored) {
                    // Loader shut down concurrently.
                }
            }
        }

        @Override
        protected void onPostExecute(final ScaledBitmap bitmap) {
            // Do nothing if cancelled
            if (shutdown || isCancelled()) {
                return;
            }

            boolean settled = bitmap != null || !diskOnly || placeholder;
            if (bitmap != null) {
                withoutArt.remove(tuple.cacheKey);
            } else if (settled) {
                withoutArt.add(tuple.cacheKey);
            }
            // Art that has arrived, or is known not to exist, settles what the library's backdrop shows.
            if (settled && artListener != null) artListener.accept(tuple.app);

            final ImageView imageView = imageViewRef.get();
            final TextView textView = textViewRef.get();
            // Only the host's 404 or its placeholder; a failed load says nothing about the game's cover.
            if (bitmap == null && (placeholder || tuple.hostHasNoCover) && imageView != null && textView != null) {
                requestCoverFallback(tuple, imageView, textView);
            }
            if (getLoaderTask(imageView) == this && textView != null && bitmap == null && placeholder) {
                // The cached placeholder: the title on the cover's own surface, as for a game without art
                imageView.setImageDrawable(new AsyncDrawable(imageView.getResources(), noAppImageBitmap, this));
                imageView.setVisibility(View.VISIBLE);
                textView.setVisibility(View.VISIBLE);
            }
            if (getLoaderTask(imageView) == this && textView != null) {
                // Fade in the box art, which shows the title itself
                if (bitmap != null) {
                    textView.setVisibility(View.GONE);

                    if (imageView.getVisibility() == View.VISIBLE) {
                        // Fade out the placeholder first
                        Animation fadeOutAnimation = AnimationUtils.loadAnimation(imageView.getContext(), R.anim.boxart_fadeout);
                        fadeOutAnimation.setAnimationListener(new Animation.AnimationListener() {
                            @Override
                            public void onAnimationStart(Animation animation) {}

                            @Override
                            public void onAnimationEnd(Animation animation) {
                                if (getLoaderTask(imageView) != LoaderTask.this || isCancelled()) {
                                    return;
                                }
                                // Fade in the new box art
                                showArt(imageView, bitmap.bitmap);
                                imageView.startAnimation(AnimationUtils.loadAnimation(imageView.getContext(), R.anim.boxart_fadein));
                            }

                            @Override
                            public void onAnimationRepeat(Animation animation) {}
                        });
                        imageView.startAnimation(fadeOutAnimation);
                    }
                    else {
                        // View is invisible already, so just fade in the new art
                        showArt(imageView, bitmap.bitmap);
                        imageView.startAnimation(AnimationUtils.loadAnimation(imageView.getContext(), R.anim.boxart_fadein));
                        imageView.setVisibility(View.VISIBLE);
                    }
                }
            }
        }
    }

    /** Games whose SteamGridDB cover is being looked up through this loader now. */
    private final java.util.Set<Integer> coverFallbackAsked = java.util.concurrent.ConcurrentHashMap.newKeySet();
    /** Clears any cover binding tracked for {@code imageView} when a caller binds non-loader art or clears the view. */
    public static void clearBoundView(ImageView imageView) {
        if (imageView != null) imageView.setTag(R.id.cover_bound_tuple, null);
    }

    /**
     * The host answered 404 for this game's cover or sent its grey placeholder: when a SteamGridDB key is set, the
     * lookup runs off the main thread and its image is shown in place of the title. The host's own box-art cache is
     * never written: the image comes from the game-info cache and lives in memory here, so a real cover the host
     * sends later still wins. Silent when it finds nothing.
     */
    private void requestCoverFallback(LoaderTuple tuple, ImageView imageView, TextView textView) {
        if (ChosenPictures.isChosen(tuple.cacheKey)) return;
        android.content.Context context = imageView.getContext().getApplicationContext();
        if (!com.limelight.console.GameInfo.coverWanted(context)) return;
        if (!coverFallbackAsked.add(tuple.app.getAppId())) return;
        WeakReference<ImageView> imageRef = new WeakReference<>(imageView);
        WeakReference<TextView> textRef = new WeakReference<>(textView);
        android.os.Handler main = new android.os.Handler(android.os.Looper.getMainLooper());
        com.limelight.console.GameInfo.get(context).cover(com.limelight.console.GameInfo.Game.of(tuple.app), file -> {
            if (shutdown) return;
            ScaledBitmap art = file == null ? null : new DiskAssetLoader(context).decodeCover(file);
            main.post(() -> {
                coverFallbackAsked.remove(tuple.app.getAppId());
                if (shutdown || art == null) return;
                memoryLoader.populateCache(tuple, art);
                withoutArt.remove(tuple.cacheKey);
                ImageView view = imageRef.get();
                TextView text = textRef.get();
                LoaderTask current = getLoaderTask(view);
                LoaderTuple bound = view == null ? null : (LoaderTuple) view.getTag(R.id.cover_bound_tuple);
                // A view bound to another game since (or cleared) stays with its newer binding.
                if (view != null && text != null && tuple.equals(bound)
                        && (current == null || current.tuple == null || current.tuple.equals(tuple))) {
                    populateImageView(tuple.app, view, text);
                }
                if (artListener != null) artListener.accept(tuple.app);
            });
        });
    }

    /** A cover frame crops its art to fill it, whatever the art's shape. */
    private static void showArt(ImageView imageView, Bitmap art) {
        if (imageView instanceof com.limelight.ui.PosterImageView) {
            ((com.limelight.ui.PosterImageView) imageView).setArt(art);
        } else {
            imageView.setImageBitmap(art);
        }
    }

    static class AsyncDrawable extends BitmapDrawable {
        private final WeakReference<LoaderTask> loaderTaskReference;

        public AsyncDrawable(Resources res, Bitmap bitmap,
                             LoaderTask loaderTask) {
            super(res, bitmap);
            loaderTaskReference = new WeakReference<>(loaderTask);
        }

        public LoaderTask getLoaderTask() {
            return loaderTaskReference.get();
        }
    }

    private static LoaderTask getLoaderTask(ImageView imageView) {
        if (imageView == null) {
            return null;
        }

        final Drawable drawable = imageView.getDrawable();

        // If our drawable is in play, get the loader task
        if (drawable instanceof AsyncDrawable) {
            final AsyncDrawable asyncDrawable = (AsyncDrawable) drawable;
            return asyncDrawable.getLoaderTask();
        }

        return null;
    }

    private static boolean cancelPendingLoad(LoaderTuple tuple, ImageView imageView) {
        final LoaderTask loaderTask = getLoaderTask(imageView);

        // Check if any task was pending for this image view
        if (loaderTask != null && !loaderTask.isCancelled() && loaderTask.getStatus() != AsyncTask.Status.FINISHED) {
            final LoaderTuple taskTuple = loaderTask.tuple;

            // Cancel the task if it's not already loading the same data
            if (taskTuple == null || !taskTuple.equals(tuple)) {
                loaderTask.cancel(true);
            } else {
                // It's already loading what we want
                return false;
            }
        }

        // Allow the load to proceed
        return true;
    }

    public void queueCacheLoad(NvApp app) {
        if (shutdown || cacheExecutor.isShutdown()) {
            return;
        }
        final LoaderTuple tuple = tuple(app);

        if (ChosenPictures.isChosen(tuple.cacheKey) || memoryLoader.loadBitmapFromCache(tuple) != null) {
            // It's in memory which means it must also be on disk
            return;
        }

        // Queue a fetch in the cache executor
        try {
            cacheExecutor.execute(new Runnable() {
                @Override
                public void run() {
                    if (shutdown) {
                        return;
                    }
                    // Check if the image is cached on disk
                    if (diskLoader.checkCacheExists(tuple)) {
                        return;
                    }

                    // Try to load the asset from the network and cache result on disk
                    doNetworkAssetLoad(tuple, null);
                }
            });
        } catch (RejectedExecutionException ignored) {
            // Loader shut down concurrently.
        }
    }

    /** True when the view shows a game's own artwork, not a placeholder or a load in progress. */
    public static boolean hasArtwork(ImageView imageView) {
        Drawable drawable = imageView.getDrawable();
        return drawable instanceof BitmapDrawable && !(drawable instanceof AsyncDrawable) &&
                ((BitmapDrawable) drawable).getBitmap() != null;
    }

    public boolean populateImageView(NvApp app, ImageView imgView, TextView textView) {
        return populateImageView(app, imgView, textView, false);
    }

    public boolean populateImageView(NvApp app, ImageView imgView, TextView textView, boolean small) {
        if (shutdown || foregroundExecutor.isShutdown()) {
            return false;
        }
        LoaderTuple tuple = new LoaderTuple(computer, app, diskLoader.artKey(computer.uuid, app), small);
        imgView.setTag(R.id.cover_bound_tuple, tuple);

        // Names can change while the same artwork is still loading. Bind the label even
        // when reusing that request, otherwise a renamed game keeps its previous title.
        textView.setText(app.getAppName());

        // If there's already a task in progress for this view,
        // cancel it. If the task is already loading the same image,
        // we return and let that load finish.
        if (!cancelPendingLoad(tuple, imgView)) {
            return true;
        }

        // First, try the memory cache in the current context
        Bitmap bmp = memoryLoader.loadBitmapFromCache(tuple);
        if (bmp != null) {
            // Show the bitmap immediately
            imgView.setVisibility(View.VISIBLE);
            showArt(imgView, bmp);

            textView.setVisibility(View.GONE);
            return true;
        }

        // If it's not in memory, create an async task to load it. This task will be attached
        // via AsyncDrawable to this view.
        final LoaderTask task = new LoaderTask(imgView, textView, true);
        final AsyncDrawable asyncDrawable = new AsyncDrawable(imgView.getResources(), placeholderBitmap, task);
        // Hidden while the disk cache answers, so cached artwork does not flash the title first.
        textView.setVisibility(View.INVISIBLE);
        imgView.setVisibility(View.INVISIBLE);
        imgView.setImageDrawable(asyncDrawable);

        // Run the task on our foreground executor
        try {
            task.executeOnExecutor(foregroundExecutor, tuple);
        } catch (RejectedExecutionException ignored) {
            return false;
        }
        return false;
    }

    public static class LoaderTuple {
        public final ComputerDetails computer;
        public final NvApp app;
        public final String cacheKey;
        /** Set by the last network load: the host answered 404, it has no cover for the game. */
        public volatile boolean hostHasNoCover;

        /** The PC's own cover of {@code app}. */
        public LoaderTuple(ComputerDetails computer, NvApp app) {
            this(computer, app, app.getAssetCacheKey());
        }

        final boolean small;

        LoaderTuple(ComputerDetails computer, NvApp app, String cacheKey) {
            this(computer, app, cacheKey, false);
        }

        LoaderTuple(ComputerDetails computer, NvApp app, String cacheKey, boolean small) {
            this.small = small;
            this.computer = computer;
            this.app = app;
            this.cacheKey = cacheKey;
        }

        @Override
        public boolean equals(Object o) {
            if (!(o instanceof LoaderTuple)) {
                return false;
            }

            LoaderTuple other = (LoaderTuple) o;
            return small == other.small && computer.uuid.equals(other.computer.uuid) && cacheKey.equals(other.cacheKey);
        }

        @Override
        public String toString() {
            return "("+computer.uuid+", "+app.getAppId()+")";
        }
    }
}
