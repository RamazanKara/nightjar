package com.limelight.grid.assets;

import android.content.Context;

import com.limelight.LimeLog;
import com.limelight.binding.PlatformBinding;
import com.limelight.nvstream.http.LimelightCryptoProvider;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.utils.ServerHelper;

import java.io.IOException;
import java.io.InputStream;
import java.util.function.Supplier;

/**
 * Fetches app box-art image streams from a paired host over {@link NvHTTP} and records explicit
 * host 404 misses.
 */
public class NetworkAssetLoader {

    private final String uniqueId;
    private final Context context;
    private final Supplier<LimelightCryptoProvider> cryptoFactory;
    private LimelightCryptoProvider crypto;

    public NetworkAssetLoader(Context context, String uniqueId) {
        Context appContext = context != null ? context.getApplicationContext() : null;
        this.context = appContext != null ? appContext : context;
        this.uniqueId = uniqueId;
        this.cryptoFactory = null;
    }

    NetworkAssetLoader(String uniqueId, Supplier<LimelightCryptoProvider> cryptoFactory) {
        this.uniqueId = uniqueId;
        this.context = null;
        this.cryptoFactory = cryptoFactory;
    }

    /** One for all covers: each provider reads the client identity from storage again. */
    private synchronized LimelightCryptoProvider crypto() {
        if (crypto == null) {
            crypto = cryptoFactory == null ? PlatformBinding.getCryptoProvider(context) : cryptoFactory.get();
        }
        return crypto;
    }

    /** True for the host's 404 on /appasset. */
    public static boolean isNotFound(IOException e) {
        // NvHTTP throws FileNotFoundException for a 404; the other codes arrive as HostHttpResponseException.
        return e instanceof java.io.FileNotFoundException
                || (e instanceof com.limelight.nvstream.http.HostHttpResponseException
                && ((com.limelight.nvstream.http.HostHttpResponseException) e).getErrorCode() == 404);
    }

    public InputStream getBitmapStream(CachedAppAssetLoader.LoaderTuple tuple) {
        InputStream in = null;
        tuple.hostHasNoCover = false;
        // The cover comes as bytes, so the client can be closed right away.
        try (NvHTTP http = new NvHTTP(ServerHelper.getCurrentAddressFromComputer(tuple.computer),
                tuple.computer.httpsPort, uniqueId, tuple.computer.serverCert, crypto())) {
            in = http.getBoxArt(tuple.app);
        } catch (IOException e) {
            // Only the host's own "no such cover" counts; a timeout or a closed connection says nothing about the game.
            tuple.hostHasNoCover = isNotFound(e);
        }

        if (in != null) {
            LimeLog.info("Network asset load complete: " + tuple);
        }
        else {
            LimeLog.info("Network asset load failed: " + tuple);
        }

        return in;
    }
}
