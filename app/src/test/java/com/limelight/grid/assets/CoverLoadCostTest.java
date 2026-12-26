/** Regression tests for the Android cover loader. */
package com.limelight.grid.assets;

import android.app.Application;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.LimelightCryptoProvider;
import com.limelight.nvstream.http.NvApp;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.io.InputStream;
import java.security.PrivateKey;
import java.security.cert.X509Certificate;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ThreadPoolExecutor;

import static org.junit.Assert.*;

/** Work that loading covers must not repeat or wait for. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class CoverLoadCostTest {
    private static ComputerDetails pc() {
        ComputerDetails pc = new ComputerDetails();
        pc.uuid = "pc";
        pc.activeAddress = new ComputerDetails.AddressTuple("192.0.2.1", 47989);
        return pc;
    }

    @Test
    public void theIdentityIsLoadedOnceForAllCovers() {
        int[] made = {0};
        NetworkAssetLoader loader = new NetworkAssetLoader("uid", () -> {
            made[0]++;
            return new LimelightCryptoProvider() {
                // Ends the request here, before anything native.
                @Override public X509Certificate getClientCertificate() { throw new IllegalStateException(); }
                @Override public PrivateKey getClientPrivateKey() { return null; }
                @Override public byte[] getPemEncodedClientCertificate() { return null; }
                @Override public String encodeBase64String(byte[] data) { return ""; }
            };
        });
        for (int id = 1; id <= 3; id++) {
            CachedAppAssetLoader.LoaderTuple tuple = new CachedAppAssetLoader.LoaderTuple(pc(), new NvApp("g", id, false), "k" + id);
            assertThrows(IllegalStateException.class, () -> loader.getBitmapStream(tuple));
        }
        assertEquals(1, made[0]);
    }

    private static CachedAppAssetLoader covers(NetworkAssetLoader network) {
        return new CachedAppAssetLoader(pc(), 1, network, new MemoryAssetLoader(), null, null);
    }

    @Test
    public void nothingIsWaitedForAfterTheLastTry() {
        long[] lastTry = {0};
        int[] tries = {0};
        NetworkAssetLoader failing = new NetworkAssetLoader("uid", () -> null) {
            @Override public InputStream getBitmapStream(CachedAppAssetLoader.LoaderTuple tuple) {
                tries[0]++;
                lastTry[0] = System.nanoTime();
                return null;
            }
        };
        CachedAppAssetLoader loader = covers(failing);
        ReflectionHelpers.callInstanceMethod(loader, "doNetworkAssetLoad",
                ReflectionHelpers.ClassParameter.from(CachedAppAssetLoader.LoaderTuple.class,
                        new CachedAppAssetLoader.LoaderTuple(pc(), new NvApp("g", 1, false), "k")),
                ReflectionHelpers.ClassParameter.from(taskClass(), null));
        long after = (System.nanoTime() - lastTry[0]) / 1_000_000;
        assertEquals(3, tries[0]);
        assertTrue("returned " + after + " ms after the last try", after < 500);
        loader.shutdown();
    }

    private static Class<?> taskClass() {
        try {
            return Class.forName(CachedAppAssetLoader.class.getName() + "$LoaderTask");
        } catch (ClassNotFoundException e) {
            throw new AssertionError(e);
        }
    }

    /** Removing each taken task searched the rest of the queue for it: quadratic on the way out of the grid. */
    @Test
    public void leavingTheGridDoesNotSearchTheQueue() throws Exception {
        CachedAppAssetLoader loader = covers(null);
        ThreadPoolExecutor cache = ReflectionHelpers.getField(loader, "cacheExecutor");
        CountDownLatch blocked = new CountDownLatch(1);
        CountDownLatch release = new CountDownLatch(1);
        cache.execute(() -> {
            blocked.countDown();
            try {
                release.await();
            } catch (InterruptedException ignored) {
            }
        });
        blocked.await();
        int[] compared = {0};
        for (int i = 0; i < 100; i++) {
            cache.execute(new Runnable() {
                @Override public void run() { }
                @Override public boolean equals(Object other) {
                    compared[0]++;
                    return this == other;
                }
                @Override public int hashCode() { return 0; }
            });
        }
        loader.cancelBackgroundLoads();
        assertTrue(cache.getQueue().isEmpty());
        assertEquals(0, compared[0]);
        release.countDown();
        loader.shutdown();
    }
}
