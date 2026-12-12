package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Color;

import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.io.ByteArrayOutputStream;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Unit tests for {@link HeroArtLoader} covering Bug #6: bounding tall images by {@code max(outWidth, outHeight)},
 * not caching transient {@link IOException}s as permanent misses, caching 404 {@link FileNotFoundException}s, and
 * coalescing concurrent callers so every caller receives the decoded hero bitmap.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class)
public class HeroArtLoaderTest {
    private Context context;

    @Before
    public void setUp() {
        context = RuntimeEnvironment.getApplication();
        HeroArtLoader.clearMemoryCache();
        GameInfo.keyPrefs(context).edit().clear().commit();
    }

    @After
    public void tearDown() {
        HeroArtLoader.clearMemoryCache();
        GameInfo.keyPrefs(context).edit().clear().commit();
    }

    private static ComputerDetails host() {
        ComputerDetails c = new ComputerDetails();
        c.uuid = "hero-host";
        c.activeAddress = new ComputerDetails.AddressTuple("127.0.0.1", 47989);
        c.httpsPort = 47984;
        return c;
    }

    private static ConsoleSnapshot.Source source(String heroPath) {
        return org.robolectric.util.ReflectionHelpers.callConstructor(ConsoleSnapshot.Source.class,
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "hero-host"),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "Hero Host"),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(int.class, 42),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "inst-1"),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "Cyberpunk 2077"),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "g42"),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, false),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "/cover/1"),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "v1"),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(Boolean.class, Boolean.TRUE),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "uuid-42"),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, false),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "steam"),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "Steam"),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "1091500"),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, true),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(Long.class, null),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(Integer.class, null),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(Boolean.class, Boolean.TRUE),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(java.util.List.class, java.util.Collections.emptyList()),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, false),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, heroPath),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, null),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, null));
    }

    private static byte[] pngBytes(int w, int h) {
        Bitmap bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        bmp.eraseColor(Color.MAGENTA);
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        bmp.compress(Bitmap.CompressFormat.PNG, 100, out);
        return out.toByteArray();
    }

    @Test
    public void sampleSizeBoundsTallAndWideImagesByMaxAxis() {
        assertEquals(1, HeroArtLoader.sampleSize(1280, 720));
        assertEquals("wide 4K downsamples by width", 2, HeroArtLoader.sampleSize(3840, 2160));
        assertEquals("tall 400x3200 downsamples by height, never returning 1", 2, HeroArtLoader.sampleSize(400, 3200));
        assertEquals("very tall 500x6000 downsamples by 4x", 4, HeroArtLoader.sampleSize(500, 6000));
    }

    @Test
    public void transientIoErrorDoesNotPoisonMissingCacheAndAllowsRetry() {
        HeroArtLoader loader = new HeroArtLoader(context, "test-uid");
        AtomicInteger calls = new AtomicInteger();
        byte[] goodPng = pngBytes(64, 36);
        loader.setTestHooks(Runnable::run, (h, a) -> {
            if (calls.incrementAndGet() == 1) {
                throw new IOException("temporary timeout");
            }
            return goodPng;
        });

        ComputerDetails h = host();
        NvApp app = new NvApp("Cyberpunk 2077", 42, false);
        ConsoleSnapshot.Source src = source("/api/native/v1/hero/transient-test");
        String key = HeroArtLoader.keyOf(h, app, src);

        List<Bitmap> received = new ArrayList<>();
        loader.load(h, app, src, received::add);
        assertEquals("first transient error delivers no bitmap", 0, received.size());
        assertFalse("transient IOException must NOT mark key missing", loader.isMarkedMissingForTest(key));

        loader.load(h, app, src, received::add);
        assertEquals("second call retries and succeeds", 2, calls.get());
        assertEquals(1, received.size());
        assertNotNull(received.get(0));
    }

    @Test
    public void fileNotFoundMarksKeyDefinitivelyMissing() {
        HeroArtLoader loader = new HeroArtLoader(context, "test-uid");
        AtomicInteger calls = new AtomicInteger();
        loader.setTestHooks(Runnable::run, (h, a) -> {
            calls.incrementAndGet();
            throw new FileNotFoundException("404 hero not found");
        });

        ComputerDetails h = host();
        NvApp app = new NvApp("Missing Hero", 99, false);
        ConsoleSnapshot.Source src = source("/api/native/v1/hero/not-found-404");
        String key = HeroArtLoader.keyOf(h, app, src);

        loader.load(h, app, src, bmp -> { });
        assertTrue("404 FileNotFoundException marks key missing", loader.isMarkedMissingForTest(key));
        loader.load(h, app, src, bmp -> { });
        assertEquals("subsequent call skips network after 404", 1, calls.get());

        GameInfo.keyPrefs(context).edit().putString(GameInfo.KEY_STEAMGRIDDB, "test").commit();
        List<Runnable> queued = new ArrayList<>();
        loader.setTestHooks(queued::add, null);
        loader.load(h, app, src, bmp -> { });
        assertEquals("a host 404 must still allow a later SteamGridDB lookup", 1, queued.size());
    }

    @Test
    public void concurrentCallersForSameKeyAllReceiveDecodedBitmap() {
        HeroArtLoader loader = new HeroArtLoader(context, "test-uid");
        List<Runnable> queued = new ArrayList<>();
        AtomicInteger fetches = new AtomicInteger();
        byte[] goodPng = pngBytes(80, 45);
        loader.setTestHooks(queued::add, (h, a) -> {
            fetches.incrementAndGet();
            return goodPng;
        });

        ComputerDetails h = host();
        NvApp app = new NvApp("Hades II", 77, false);
        ConsoleSnapshot.Source src = source("/api/native/v1/hero/coalesce-test");

        List<Bitmap> caller1 = new ArrayList<>();
        List<Bitmap> caller2 = new ArrayList<>();
        loader.load(h, app, src, caller1::add);
        loader.load(h, app, src, caller2::add);

        assertEquals("only one in-flight fetch scheduled", 1, queued.size());
        queued.get(0).run();

        assertEquals("fetch executed once", 1, fetches.get());
        assertEquals("first caller received decoded bitmap", 1, caller1.size());
        assertEquals("second concurrent caller ALSO received decoded bitmap", 1, caller2.size());
        assertNotNull(caller1.get(0));
        assertNotNull(caller2.get(0));
    }
}
