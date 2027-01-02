package com.limelight.update;

import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.NightjarHttpJni;

import java.io.IOException;

/** Asks GitHub for the latest published release via nightjar-core (webpki-roots + rustls). */
public final class UpdateChecker {
    private static final int TARGET_NIGHTJAR = 0;
    private static final int TARGET_RUBYLIGHT = 1;

    private UpdateChecker() {
    }

    /**
     * The latest final release, or with {@code beta} the newest one that has this device's APK, pre-releases included.
     * Blocks on the network; call from a background thread.
     */
    public static ReleaseInfo fetchLatest(boolean beta) throws IOException {
        return beta ? read(NightjarHttpJni.updateFetchBeta()) : fetchTarget(TARGET_NIGHTJAR);
    }

    /**
     * The newest Nightjar beta release that carries a standalone headset alpha APK and its checksums,
     * or {@code null} when no recent release includes one. Never returns an ordinary-only release.
     */
    public static ReleaseInfo fetchLatestHeadsetAlpha() throws IOException {
        return readNullable(NightjarHttpJni.updateFetchHeadsetAlpha());
    }

    static ReleaseInfo fetchLatestHost() throws IOException {
        return fetchTarget(TARGET_RUBYLIGHT);
    }

    private static ReleaseInfo fetchTarget(int target) throws IOException {
        return read(NightjarHttpJni.updateFetchLatest(target));
    }

    private static ReleaseInfo read(String raw) throws IOException {
        ReleaseInfo parsed = readNullable(raw);
        if (parsed == null) {
            throw new IOException("Release check failed");
        }
        return parsed;
    }

    private static ReleaseInfo readNullable(String raw) throws IOException {
        if (raw == null) {
            throw new IOException("Release check failed");
        }
        Json.Obj reply;
        try {
            reply = Json.parseObject(raw);
        } catch (Json.SyntaxException e) {
            throw new IOException("Unreadable release", e);
        }
        if (reply.has("ok")) {
            return reply.isNull("ok") ? null : ReleaseInfo.fromJsonObj(reply.getObject("ok"));
        }
        Json.Obj err = reply.optObject("error");
        if (err != null && "rate_limited".equals(err.optString("kind", ""))) {
            throw new UpdateException.RateLimited();
        }
        String message = err == null ? "Release check failed" : err.optString("message", "Release check failed");
        throw new IOException(message);
    }
}
