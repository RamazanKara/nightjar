package com.limelight.grid.assets;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;

import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28)
public class DiskAssetLoaderTest {
    @Test public void smallPostersShareTheDiskFileButNotTheFullSizeBitmap() {
        CachedAppAssetLoader.LoaderTuple full = tuple();
        CachedAppAssetLoader.LoaderTuple small = new CachedAppAssetLoader.LoaderTuple(full.computer, full.app, full.cacheKey, true);
        assertEquals(full.cacheKey, small.cacheKey);
        assertNotEquals(full, small);
        assertArrayEquals(new int[] {150, 225}, DiskAssetLoader.targetSize(600, 900, true));
        assertArrayEquals(new int[] {300, 450}, DiskAssetLoader.targetSize(600, 900));
        MemoryAssetLoader cache = new MemoryAssetLoader();
        android.graphics.Bitmap poster = android.graphics.Bitmap.createBitmap(150, 225, android.graphics.Bitmap.Config.ARGB_8888);
        cache.populateCache(small, new ScaledBitmap(600, 900, poster));
        assertSame(poster, cache.loadBitmapFromCache(small));
        assertNotSame(poster, cache.loadBitmapFromCache(full));
    }

    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    private CachedAppAssetLoader.LoaderTuple tuple() {
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = "test-pc";
        return new CachedAppAssetLoader.LoaderTuple(computer, new NvApp("App", 1, false));
    }

    @Test
    public void cacheBecomesVisibleOnlyAfterDownloadCompletes() {
        DiskAssetLoader loader = new DiskAssetLoader(temporary.getRoot(), false);
        CachedAppAssetLoader.LoaderTuple tuple = tuple();
        loader.populateCacheWithStream(tuple, new ByteArrayInputStream(new byte[] {1, 2, 3}) {
            @Override public synchronized int read(byte[] bytes, int offset, int length) {
                assertFalse(loader.checkCacheExists(tuple));
                return super.read(bytes, offset, length);
            }
        });
        assertTrue(loader.checkCacheExists(tuple));
    }

    @Test
    public void failedDownloadDoesNotDestroyAnExistingCachedImage() throws Exception {
        DiskAssetLoader loader = new DiskAssetLoader(temporary.getRoot(), false);
        CachedAppAssetLoader.LoaderTuple tuple = tuple();
        byte[] original = new byte[] {1, 2, 3};
        loader.populateCacheWithStream(tuple, new ByteArrayInputStream(original));
        loader.populateCacheWithStream(tuple, new InputStream() {
            @Override public int read() throws IOException { throw new IOException("Connection reset"); }
        });
        assertArrayEquals(original, Files.readAllBytes(loader.getFile(tuple.computer.uuid, tuple.cacheKey).toPath()));
        assertEquals(1, loader.getFile(tuple.computer.uuid, tuple.cacheKey).getParentFile().list().length);
    }

    /** The PC gives each new cover a new key, and the earlier files stayed until the PC was removed. */
    @Test
    public void savingANewCoverDeletesTheVersionsNobodySawForTwoMonths() {
        DiskAssetLoader loader = new DiskAssetLoader(temporary.getRoot(), false);
        File first = save(loader, "first");
        File second = save(loader, "second");
        assertTrue(first.setLastModified(System.currentTimeMillis() - TimeUnit.DAYS.toMillis(61)));
        assertTrue(second.setLastModified(System.currentTimeMillis() - TimeUnit.DAYS.toMillis(59)));

        File third = save(loader, "third");
        assertFalse(first.exists());
        assertTrue(second.exists());
        assertTrue(third.exists());
    }

    private static File save(DiskAssetLoader loader, String version) {
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = "test-pc";
        NvApp app = new NvApp("App", 1, false);
        app.setArtVersion(version);
        loader.populateCacheWithStream(new CachedAppAssetLoader.LoaderTuple(computer, app),
                new ByteArrayInputStream(new byte[] {1, 2, 3}));
        return loader.getFile(computer.uuid, app.getAssetCacheKey());
    }

    /** A loader thread that threw ended the whole app; a file the decoder rejects just has no cover. */
    @Test
    public void aCoverTheDecoderRejectsLoadsAsNoCover() {
        DiskAssetLoader loader = new DiskAssetLoader(temporary.getRoot(), false);
        CachedAppAssetLoader.LoaderTuple tuple = tuple();
        loader.populateCacheWithStream(tuple, new ByteArrayInputStream(new byte[] {1, 2, 3}));
        assertNull(loader.loadBitmapFromCache(tuple, 1));
    }

    @Test
    public void aCoverIsDecodedInItsOwnShapeLargeEnoughToCoverThePosterItIsCroppedTo() {
        assertArrayEquals("a banner stays a banner, as tall as the poster allows", new int[] {920, 430},
                DiskAssetLoader.targetSize(920, 430));
        assertArrayEquals("a wide banner keeps the poster's height", new int[] {1600, 450},
                DiskAssetLoader.targetSize(3840, 1080));
        assertArrayEquals("a square stays square and covers the box", new int[] {450, 450}, DiskAssetLoader.targetSize(600, 600));
        assertArrayEquals("2:3 fills the box", new int[] {300, 450}, DiskAssetLoader.targetSize(600, 900));
        assertArrayEquals("3:4 is limited by its height", new int[] {338, 450}, DiskAssetLoader.targetSize(600, 800));
        assertArrayEquals("a small cover is not enlarged", new int[] {200, 300}, DiskAssetLoader.targetSize(200, 300));
        assertArrayEquals("unknown sizes fall back to the box", new int[] {300, 450}, DiskAssetLoader.targetSize(0, 0));
    }

    /**
     * A 3840x1080 banner covers the poster box at 1600x450, about 2.9 MB, and shrank the byte-sized memory cache. Only its
     * middle 800x450 is kept: the poster's 300x450 crop and a 16:9 frame's 800x450 crop both stay at full resolution.
     */
    @Test
    public void aWideBannerKeepsOnlyTheMiddleAnyFrameShowsAtFullResolution() {
        int[] target = DiskAssetLoader.targetSize(3840, 1080);
        int[] kept = DiskAssetLoader.keptRegion(target[0], target[1]);
        assertArrayEquals(new int[] {400, 0, 1200, 450}, kept);
        int keptWidth = kept[2] - kept[0];
        int keptHeight = kept[3] - kept[1];
        assertEquals(DiskAssetLoader.MAX_DECODED_SIDE, keptWidth);
        assertTrue("half the bytes or less", keptWidth * keptHeight * 2 <= target[0] * target[1]);
        assertEquals("as sharp as the poster's crop needs", 450, keptHeight);
        assertTrue("a 16:9 frame's crop fits whole", keptWidth >= Math.round(keptHeight * 16f / 9));

        assertArrayEquals("a tall cover keeps its middle too", new int[] {0, 133, 300, 933},
                DiskAssetLoader.keptRegion(300, 1067));
        assertArrayEquals("a poster is kept whole", new int[] {0, 0, 300, 450}, DiskAssetLoader.keptRegion(300, 450));
        assertArrayEquals("a smaller banner is kept whole", new int[] {0, 0, 764, 430}, DiskAssetLoader.keptRegion(764, 430));
    }
}
