/**
 * Regression tests for AAU-31 asset loader lifecycle & cache isolation:
 * daemon bounded pools, {@link CachedAppAssetLoader#shutdown()}, {@link NetworkAssetLoader}
 * application context normalization, and preserving {@link MemoryAssetLoader} across pause.
 */
package com.limelight.grid.assets;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.graphics.Bitmap;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.grid.AppGridAdapter;
import com.limelight.ui.ToolbarIconTintTest;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.ThreadPoolExecutor;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class)
public class AssetLoaderLifecycleTest {
    @After
    public void tearDown() {
        new MemoryAssetLoader().clearCache();
    }

    @Test
    public void networkAssetLoaderRetainsApplicationContextInsteadOfActivity() {
        try (ActivityController<ToolbarIconTintTest.Screen> controller =
                     Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup()) {
            Activity activity = controller.get();
            NetworkAssetLoader loader = new NetworkAssetLoader(activity, "unique-test-id");
            Context stored = ReflectionHelpers.getField(loader, "context");
            assertSame(RuntimeEnvironment.getApplication(), stored);
        }
    }

    @Test
    public void cachedLoaderShutdownTerminatesPoolsClearListenerAndUsesDaemonThreads() {
        Application app = RuntimeEnvironment.getApplication();
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = "aa31-host";
        Bitmap empty = Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888);
        CachedAppAssetLoader loader = new CachedAppAssetLoader(
                computer, 1.0, new NetworkAssetLoader(app, "u"),
                new MemoryAssetLoader(), new DiskAssetLoader(app), empty);

        ThreadPoolExecutor fg = ReflectionHelpers.getField(loader, "foregroundExecutor");
        ThreadPoolExecutor net = ReflectionHelpers.getField(loader, "networkExecutor");
        ThreadPoolExecutor cache = ReflectionHelpers.getField(loader, "cacheExecutor");
        assertTrue(fg.getThreadFactory().newThread(() -> {}).isDaemon());
        assertTrue(net.getThreadFactory().newThread(() -> {}).isDaemon());
        assertTrue(cache.getThreadFactory().newThread(() -> {}).isDaemon());

        loader.setArtListener(ignored -> {});
        assertNotNull(ReflectionHelpers.getField(loader, "artListener"));

        loader.shutdown();
        assertTrue(fg.isShutdown());
        assertTrue(net.isShutdown());
        assertTrue(cache.isShutdown());
        assertNull(ReflectionHelpers.getField(loader, "artListener"));
        assertTrue((boolean) ReflectionHelpers.getField(loader, "shutdown"));
    }

    @Test
    public void appGridAdapterCancelKeepsGlobalMemoryCacheAndDestroyShutsDownLoader() {
        Application app = RuntimeEnvironment.getApplication();
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = "aa31-grid";
        NvApp nvApp = new NvApp("Game", 42, false);
        MemoryAssetLoader globalMem = new MemoryAssetLoader();
        CachedAppAssetLoader.LoaderTuple tuple = new CachedAppAssetLoader.LoaderTuple(computer, nvApp);
        ScaledBitmap sb = new ScaledBitmap();
        sb.originalWidth = 2;
        sb.originalHeight = 2;
        sb.bitmap = Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888);
        globalMem.populateCache(tuple, sb);

        AppGridAdapter adapter = new AppGridAdapter(app, computer, "u", false);
        adapter.cancelQueuedOperations();

        assertSame("The cache returns the same bitmap after pause", sb.bitmap,
                globalMem.loadBitmapFromCache(tuple));

        CachedAppAssetLoader inner = ReflectionHelpers.getField(adapter, "loader");
        ThreadPoolExecutor fg = ReflectionHelpers.getField(inner, "foregroundExecutor");
        adapter.destroy();
        assertTrue("destroy() must shut down adapter's asset loader pools", fg.isShutdown());
    }
}
