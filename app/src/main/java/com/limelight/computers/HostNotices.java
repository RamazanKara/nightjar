package com.limelight.computers;

import android.content.Context;

import com.limelight.nvstream.jni.NightjarHostsJni;

/**
 * Messages about something a PC lacks for good, shown once per PC instead of on every stream.
 * Backed by Rust {@code HostMetaStore} ({@code host_meta.json}) via {@link NightjarHostsJni}.
 */
public final class HostNotices {
    public enum Notice {
        VIRTUAL_DISPLAY_UNAVAILABLE, AUTOMATIC_QUALITY_UNAVAILABLE, PYROWAVE_UNAVAILABLE,
        // HDR on this PC: the screen, Android, the decoder or the PC lacks it.
        HDR_UNAVAILABLE,
        // HDR was turned on and the screen shows it only at a lower refresh rate.
        HDR_LOWERS_REFRESH,
        // The game's sound went down while the assistant or a navigation app spoke.
        SPOKEN_OVER,
        // Experimental full chroma that cannot run in HDR on this device (the stream is 8-bit SDR).
        PACKED_HDR_UNAVAILABLE,
        // PyroWave HDR that this device cannot show although the PC offers it.
        PYROWAVE_HDR_UNAVAILABLE,
        // Dolby Vision the screen has and Render through Vulkan cannot show.
        VULKAN_HDR_LIMIT,
        // Dolby Vision the screen has, left out because Frame Warp draws through the Vulkan renderer.
        FRAME_WARP_HDR_LIMIT,
        // Dolby Vision or HDR10+ the screen has and PyroWave cannot carry.
        PYROWAVE_HDR_LIMIT,
        // A codec forced in settings that this device cannot decode.
        CODEC_UNAVAILABLE,
        // PyroWave chosen, and the stream runs another codec (this device or the PC lacks it).
        PYROWAVE_FALLBACK,
        // Multi-touch the host does not take, so touch drives the mouse.
        NATIVE_TOUCH_UNAVAILABLE,
        // 10-bit SDR is on but this device cannot offer it.
        SDR10_UNAVAILABLE,
        // 10-bit SDR was offered and this PC streams 8-bit.
        SDR10_NOT_ACCEPTED,
        // 10-bit SDR was asked for and the PC sends HDR because its display is in HDR.
        SDR10_HOST_HDR,
        // HDR10+ that Render through Vulkan could not hand to the screen on this Android version.
        VULKAN_HDR10_PLUS_REFUSED,
        // Render through Vulkan presented too few of the stream's frames on this device's display.
        VULKAN_BEHIND,
        // Full chroma is on and this stream starts without it: the PC or this device cannot do it.
        PACKED_UNAVAILABLE,
        // Touchpad gestures on the PC is on and this stream takes no touchpad fingers, so the
        // touchpad moves the mouse.
        NATIVE_TOUCHPAD_UNAVAILABLE
    }

    static final String PREFERENCES = "HostNotices";

    private HostNotices() {
    }

    /** True the first time for this PC, and remembered; false while it stays shown. */
    public static synchronized boolean claim(Context context, String hostUuid, Notice notice) {
        if (context == null || hostUuid == null || notice == null) {
            return true;
        }
        long handle = HostMetaStores.openSource(context, PREFERENCES);
        return NightjarHostsJni.metaClaimNotice(handle, hostUuid, notice.name());
    }

    /** The PC has the feature now; if it loses it again, say so again. */
    public static synchronized void reset(Context context, String hostUuid, Notice notice) {
        if (context == null || hostUuid == null || notice == null) {
            return;
        }
        long handle = HostMetaStores.openSource(context, PREFERENCES);
        NightjarHostsJni.metaResetNotice(handle, hostUuid, notice.name());
    }

    /** The user changed the setting the notice is about: every PC says it again when it applies. */
    public static synchronized void resetEverywhere(Context context, Notice notice) {
        if (context == null || notice == null) {
            return;
        }
        long handle = HostMetaStores.openSource(context, PREFERENCES);
        NightjarHostsJni.metaResetNoticeEverywhere(handle, notice.name());
    }

    public static synchronized void forget(Context context, String hostUuid) {
        if (context != null && hostUuid != null) {
            long handle = HostMetaStores.openSource(context, PREFERENCES);
            NightjarHostsJni.metaForgetNotices(handle, hostUuid);
        }
    }
}
