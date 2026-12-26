/** PyroWave fallback notices across launches and reconnects. */
package com.limelight;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.widget.Toast;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.ui.StreamMessages;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowToast;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class GameOverlaysPyroWaveTest {
    @Test
    public void hiddenWarningsStillNameTheCodecOncePerStreamIncludingHdr() {
        Context context = RuntimeEnvironment.getApplication();
        Intent launch = new Intent().putExtra(Game.EXTRA_PC_UUID, "pc");
        StreamMessages messages = new StreamMessages(context, () -> true);
        GameOverlays.notePyroWaveFallback(context, launch, messages, false, MoonBridge.VIDEO_FORMAT_H265, 0, 0);
        GameOverlays.notePyroWaveFallback(context, launch, messages, true, MoonBridge.VIDEO_FORMAT_PYROWAVE, 0, 0);
        assertEquals(0, ShadowToast.shownToastCount());

        messages.alert("Metered connection", Toast.LENGTH_LONG);
        Toast alert = ShadowToast.getLatestToast();
        int failure = R.string.pyrowave_hdr_display_refused;
        GameOverlays.notePyroWaveFallback(context, launch, messages, true,
                MoonBridge.VIDEO_FORMAT_H265_MAIN10, failure, failure);
        assertFalse(shadowOf(alert).isCancelled());
        assertEquals("PyroWave → HEVC", ShadowToast.getTextOfLatestToast());

        Toast waiting = ShadowToast.getLatestToast();
        Intent reconnect = new Intent(launch);
        messages.dropWaiting();
        assertTrue(shadowOf(waiting).isCancelled());
        StreamMessages retry = new StreamMessages(context, () -> true);
        GameOverlays.notePyroWaveFallback(context, reconnect, retry, true,
                MoonBridge.VIDEO_FORMAT_H265_MAIN10, failure, failure);
        assertEquals(3, ShadowToast.shownToastCount());
        assertEquals("PyroWave → HEVC", ShadowToast.getTextOfLatestToast());
        assertFalse(shadowOf(ShadowToast.getLatestToast()).isCancelled());
        GameOverlays.notePyroWaveFallback(context, new Intent(reconnect), new StreamMessages(context),
                true, MoonBridge.VIDEO_FORMAT_H265_MAIN10, failure, failure);
        assertEquals("No repeat after delivery", 3, ShadowToast.shownToastCount());
        assertTrue(retry.notes().contains("PyroWave → HEVC"));

        Intent next = new Intent().putExtra(Game.EXTRA_PC_UUID, "pc");
        GameOverlays.notePyroWaveFallback(context, next, new StreamMessages(context, () -> true),
                true, MoonBridge.VIDEO_FORMAT_AV1_MAIN10, 0, 0);
        assertEquals(4, ShadowToast.shownToastCount());
        assertEquals("PyroWave → AV1", ShadowToast.getTextOfLatestToast());
    }
}
