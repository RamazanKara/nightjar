package com.limelight.grid.assets;

import android.graphics.Bitmap;

/**
 * The library's decoded covers, shared by every screen ({@link ArtCache}): a page opens on the cover the one before it decoded.
 */
public class MemoryAssetLoader {
    private static final ArtCache COVERS = new ArtCache(ArtMemory.Kind.COVERS);

    private static String constructKey(String host, String key) {
        return host + "-" + key;
    }

    public Bitmap loadBitmapFromCache(CachedAppAssetLoader.LoaderTuple tuple) {
        return find(tuple.computer.uuid, tuple.cacheKey);
    }

    Bitmap find(String host, String key) {
        // No log here: this runs for every card on every key repeat.
        return COVERS.find(constructKey(host, key));
    }

    public void populateCache(CachedAppAssetLoader.LoaderTuple tuple, ScaledBitmap bitmap) {
        COVERS.put(constructKey(tuple.computer.uuid, tuple.cacheKey), bitmap.bitmap);
    }

    public void clearCache() {
        COVERS.clear();
    }
}
