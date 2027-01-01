package com.limelight.grid.assets;

import android.app.ActivityManager;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.ImageDecoder;
import android.os.Build;

import com.limelight.LimeLog;
import com.limelight.utils.CacheHelper;

import java.io.File;
import java.io.BufferedOutputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * On-disk box-art cache storing host cover images under the app cache directory and decoding
 * them downsampled to poster bounds.
 */
public class DiskAssetLoader {
    // 5 MB
    private static final long MAX_ASSET_SIZE = 5 * 1024 * 1024;

    // A cover is decoded to cover this box, a 2:3 poster (a little taller than the old 300x400); its own shape is kept
    private static final int STANDARD_ASSET_WIDTH = 300;
    private static final int STANDARD_ASSET_HEIGHT = 450;
    // At most this many pixels along either side are kept, cut from the middle: the widest frame a cover fills is a 16:9
    // backdrop at the box's 450 px height. A 32:9 banner would otherwise decode at 1600x450, about 2.9 MB.
    static final int MAX_DECODED_SIDE = 800;

    private static final String UUID_SUFFIX_REGEX =
            "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
    private static final String CACHE_KEY_REGEX = "-?[0-9]+(?:-" + UUID_SUFFIX_REGEX + ")?";

    /** True when {@code key} has the shape of {@link com.limelight.nvstream.http.NvApp#getAssetCacheKey()}. */
    public static boolean isValidCacheKey(String key) {
        return key != null && key.matches(CACHE_KEY_REGEX);
    }

    /** Under the cache directory, a folder per PC with the wide artwork the console's hero loader keeps. */
    public static final String WIDE_ART_DIRECTORY = "heroart";

    private final boolean isLowRamDevice;
    private final File cacheDir;
    /** Where the chosen pictures lie, or null without them. */
    private final File filesDir;

    public DiskAssetLoader(Context context) {
        this(context.getCacheDir(), context.getFilesDir(),
                ((ActivityManager) context.getSystemService(Context.ACTIVITY_SERVICE)).isLowRamDevice());
    }

    DiskAssetLoader(File cacheDir, boolean isLowRamDevice) {
        this(cacheDir, null, isLowRamDevice);
    }

    private DiskAssetLoader(File cacheDir, File filesDir, boolean isLowRamDevice) {
        this.cacheDir = cacheDir;
        this.filesDir = filesDir;
        this.isLowRamDevice = isLowRamDevice;
    }

    /** The key of the picture {@code app} shows ({@link ChosenPictures}). */
    String artKey(String computerUuid, com.limelight.nvstream.http.NvApp app) {
        return ChosenPictures.artKey(filesDir, computerUuid, app);
    }

    public boolean checkCacheExists(CachedAppAssetLoader.LoaderTuple tuple) {
        return CacheHelper.cacheFileExists(cacheDir, "boxart", tuple.computer.uuid, tuple.cacheKey + ".png");
    }

    /** True when the cached art is the placeholder a host sends for a game with no cover of its own. */
    public boolean isPlaceholder(CachedAppAssetLoader.LoaderTuple tuple) {
        File file = getFile(tuple.computer.uuid, tuple.cacheKey);
        return file.isFile() && PlaceholderArt.matches(file);
    }

    /**
     * The decoded size of a cover: just large enough to cover the standard box, never larger than the file, and in
     * the file's own shape. A cover is cropped to fill its frame, so a banner or a square keeps the resolution its
     * cropped middle needs; a fixed size would squeeze it into a poster first.
     */
    static int[] targetSize(int width, int height) {
        return targetSize(width, height, false);
    }

    static int[] targetSize(int width, int height, boolean small) {
        int boxWidth = small ? STANDARD_ASSET_WIDTH / 2 : STANDARD_ASSET_WIDTH;
        int boxHeight = small ? STANDARD_ASSET_HEIGHT / 2 : STANDARD_ASSET_HEIGHT;
        if (width <= 0 || height <= 0) return new int[] {boxWidth, boxHeight};
        float scale = Math.min(1f, Math.max((float) boxWidth / width, (float) boxHeight / height));
        return new int[] {Math.max(1, Math.round(width * scale)), Math.max(1, Math.round(height * scale))};
    }

    /**
     * The middle of a cover decoded at {@code width} x {@code height} that is kept, as {left, top, right, bottom}: all of it
     * up to {@link #MAX_DECODED_SIDE} along each side. Every frame crops a cover to its middle, so what is cut away is
     * what no frame shows, and what is kept stays at the resolution the crop needs.
     */
    static int[] keptRegion(int width, int height) {
        int keptWidth = Math.min(width, MAX_DECODED_SIDE);
        int keptHeight = Math.min(height, MAX_DECODED_SIDE);
        int left = (width - keptWidth) / 2;
        int top = (height - keptHeight) / 2;
        return new int[] {left, top, left + keptWidth, top + keptHeight};
    }

    // https://developer.android.com/topic/performance/graphics/load-bitmap.html
    public static int calculateInSampleSize(BitmapFactory.Options options, int reqWidth, int reqHeight) {
        // Raw height and width of image
        final int height = options.outHeight;
        final int width = options.outWidth;
        int inSampleSize = 1;

        if (height > reqHeight || width > reqWidth) {

            final int halfHeight = height / 2;
            final int halfWidth = width / 2;

            // Calculates the largest inSampleSize value that is a power of 2 and keeps both
            // height and width larger than the requested height and width.
            while ((halfHeight / inSampleSize) >= reqHeight && (halfWidth / inSampleSize) >= reqWidth) {
                inSampleSize *= 2;
            }
        }

        return inSampleSize;
    }

    public ScaledBitmap loadBitmapFromCache(CachedAppAssetLoader.LoaderTuple tuple, int sampleSize) {
        File file = getFile(tuple.computer.uuid, tuple.cacheKey);

        // Don't bother with anything if it doesn't exist
        if (!file.exists()) {
            return null;
        }

        // Make sure the cached asset doesn't exceed the maximum size
        if (file.length() > MAX_ASSET_SIZE) {
            LimeLog.warning("Removing cached tuple exceeding size threshold: "+tuple);
            file.delete();
            return null;
        }

        // The host's grey stand-in for a game without a cover is no cover
        if (PlaceholderArt.matches(file)) {
            return null;
        }
        return decode(file, tuple.small ? 2 : sampleSize, tuple, tuple.small);
    }

    /** Any cover file at the size of a PC's own cover, or null when nothing decodes it. */
    public ScaledBitmap decodeCover(File file) {
        return decodeCover(file, false);
    }

    public ScaledBitmap decodeCover(File file, boolean small) {
        ScaledBitmap art = decode(file, small ? 2 : 1, "looked-up cover", small);
        if (art != null) return art;
        // What ImageDecoder refuses the older decoder may still read.
        BitmapFactory.Options bounds = new BitmapFactory.Options();
        bounds.inJustDecodeBounds = true;
        BitmapFactory.decodeFile(file.getAbsolutePath(), bounds);
        BitmapFactory.Options options = new BitmapFactory.Options();
        options.inSampleSize = calculateInSampleSize(bounds, small ? STANDARD_ASSET_WIDTH / 2 : STANDARD_ASSET_WIDTH,
                small ? STANDARD_ASSET_HEIGHT / 2 : STANDARD_ASSET_HEIGHT);
        Bitmap bitmap = BitmapFactory.decodeFile(file.getAbsolutePath(), options);
        return bitmap == null ? null : new ScaledBitmap(bounds.outWidth, bounds.outHeight, bitmap);
    }

    private ScaledBitmap decode(File file, int sampleSize, Object tuple, boolean small) {
        Bitmap bmp;

        // For OSes prior to P, we have to use the ugly BitmapFactory API
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            // Lookup bounds of the downloaded image
            BitmapFactory.Options decodeOnlyOptions = new BitmapFactory.Options();
            decodeOnlyOptions.inJustDecodeBounds = true;
            BitmapFactory.decodeFile(file.getAbsolutePath(), decodeOnlyOptions);
            if (decodeOnlyOptions.outWidth <= 0 || decodeOnlyOptions.outHeight <= 0) {
                // Dimensions set to -1 on error. Return value always null.
                return null;
            }

            LimeLog.info("Tuple "+tuple+" has cached art of size: "+decodeOnlyOptions.outWidth+"x"+decodeOnlyOptions.outHeight);

            // Load the image scaled to the appropriate size
            BitmapFactory.Options options = new BitmapFactory.Options();
            options.inSampleSize = calculateInSampleSize(decodeOnlyOptions,
                    STANDARD_ASSET_WIDTH / sampleSize,
                    STANDARD_ASSET_HEIGHT / sampleSize);
            if (isLowRamDevice) {
                options.inPreferredConfig = Bitmap.Config.RGB_565;
                options.inDither = true;
            }
            else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                options.inPreferredConfig = Bitmap.Config.HARDWARE;
            }

            bmp = BitmapFactory.decodeFile(file.getAbsolutePath(), options);
            if (bmp != null) {
                LimeLog.info("Tuple "+tuple+" decoded from disk cache with sample size: "+options.inSampleSize);
                ArtworkVersions.used(file);
                return new ScaledBitmap(decodeOnlyOptions.outWidth, decodeOnlyOptions.outHeight, bmp);
            }
        }
        else {
            // On P, we can get a bitmap back in one step with ImageDecoder
            final ScaledBitmap scaledBitmap = new ScaledBitmap();
            try {
                scaledBitmap.bitmap = ImageDecoder.decodeBitmap(ImageDecoder.createSource(file), new ImageDecoder.OnHeaderDecodedListener() {
                    @Override
                    public void onHeaderDecoded(ImageDecoder imageDecoder, ImageDecoder.ImageInfo imageInfo, ImageDecoder.Source source) {
                        scaledBitmap.originalWidth = imageInfo.getSize().getWidth();
                        scaledBitmap.originalHeight = imageInfo.getSize().getHeight();

                        int[] target = targetSize(scaledBitmap.originalWidth, scaledBitmap.originalHeight, small);
                        imageDecoder.setTargetSize(target[0], target[1]);
                        int[] kept = keptRegion(target[0], target[1]);
                        if (kept[2] - kept[0] < target[0] || kept[3] - kept[1] < target[1]) {
                            imageDecoder.setCrop(new android.graphics.Rect(kept[0], kept[1], kept[2], kept[3]));
                        }
                        if (isLowRamDevice) {
                            imageDecoder.setMemorySizePolicy(ImageDecoder.MEMORY_POLICY_LOW_RAM);
                        }
                    }
                });
                ArtworkVersions.used(file);
                return scaledBitmap;
            } catch (IOException | RuntimeException e) {
                // A file the decoder rejects shows no cover, like a corrupt one (Robolectric's decoder rejects them all).
                e.printStackTrace();
                return null;
            }
        }

        return null;
    }

    /** The file of a picture by its key, chosen or the PC's; whether it is there is another question. */
    public File getFile(String computerUuid, String cacheKey) {
        if (filesDir != null && ChosenPictures.isChosen(cacheKey)) return ChosenPictures.file(filesDir, cacheKey);
        return CacheHelper.openPath(false, cacheDir, "boxart", computerUuid, cacheKey + ".png");
    }

    /**
     * The newest real cover cached on disk for {@code (computerUuid, appId)} ({@code <appId>.png} or
     * {@code <appId>-<uuid>.png}), skipping the host's grey placeholder, or null when none is cached.
     */
    public String findCachedCoverKey(String computerUuid, int appId) {
        if (computerUuid == null || computerUuid.isEmpty() || appId == 0) {
            return null;
        }
        File dir = CacheHelper.openPath(false, cacheDir, "boxart", computerUuid);
        File[] files = dir.listFiles();
        if (files == null || files.length == 0) {
            return null;
        }
        String exactName = appId + ".png";
        String versionPrefix = appId + "-";
        File best = null;
        String bestKey = null;
        for (File file : files) {
            String name = file.getName();
            if (!name.endsWith(".png")) {
                continue;
            }
            String key;
            if (name.equals(exactName)) {
                key = Integer.toString(appId);
            } else if (name.startsWith(versionPrefix)) {
                String suffix = name.substring(versionPrefix.length(), name.length() - 4);
                if (!suffix.matches(UUID_SUFFIX_REGEX)) {
                    continue;
                }
                key = name.substring(0, name.length() - 4);
            } else {
                continue;
            }
            if (!PlaceholderArt.isCover(file)) {
                continue;
            }
            if (best == null || file.lastModified() > best.lastModified() ||
                    (file.lastModified() == best.lastModified() && key.compareTo(bestKey) > 0)) {
                best = file;
                bestKey = key;
            }
        }
        return bestKey;
    }

    /**
     * The newest cached cover of the game that {@code cacheKey} is a cover of, for a reader that still has the key of a
     * version deleted since ({@link ArtworkVersions}), or null when none is cached.
     */
    public File findCoverOfSameGame(String computerUuid, String cacheKey) {
        String game = ArtworkVersions.gameOf(cacheKey + ".png");
        if (game == null) {
            return null;
        }
        try {
            String newest = findCachedCoverKey(computerUuid, Integer.parseInt(game));
            return newest == null ? null : getFile(computerUuid, newest);
        } catch (NumberFormatException e) {
            // Not an ID a host gave out: the key came with a URI from outside.
            return null;
        }
    }

    /** Deletes the covers and the wide artwork kept for a PC. */
    public void deleteAssetsForComputer(String computerUuid) {
        deleteFolder(CacheHelper.openPath(false, cacheDir, "boxart", computerUuid));
        deleteFolder(CacheHelper.openPath(false, cacheDir, WIDE_ART_DIRECTORY, computerUuid));
    }

    private static void deleteFolder(File dir) {
        File[] files = dir.listFiles();
        if (files != null) {
            for (File f : files) {
                f.delete();
            }
        }
        dir.delete();
    }

    public void populateCacheWithStream(CachedAppAssetLoader.LoaderTuple tuple, InputStream input) {
        File temporary = null;
        try {
            File target = CacheHelper.openPath(true, cacheDir, "boxart", tuple.computer.uuid, tuple.cacheKey + ".png");
            temporary = File.createTempFile("boxart-", ".tmp", target.getParentFile());
            try (OutputStream out = new BufferedOutputStream(new FileOutputStream(temporary))) {
                CacheHelper.writeInputStreamToOutputStream(input, out, MAX_ASSET_SIZE);
            }
            // Readers and concurrent downloads must only see complete files.
            if (!temporary.renameTo(target)) {
                throw new IOException("Unable to publish cached box art");
            }
            ArtworkVersions.deleteUnused(target.getParentFile());
        } catch (IOException e) {
            LimeLog.warning("Unable to populate cache with tuple: "+tuple);
            e.printStackTrace();
        } finally {
            if (temporary != null) {
                temporary.delete();
            }
        }
    }
}
