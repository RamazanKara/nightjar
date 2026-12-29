/**
 * Unit and Robolectric tests for Android 13+ stylus auto-handwriting isolation, temporary
 * StreamView InputConnection lifecycle, and Android 16.1+ physical keyboard capture gating.
 */
package com.limelight.ui;

import android.app.Application;
import android.content.Context;
import android.view.KeyEvent;
import android.view.View;
import android.view.Window;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;

import com.limelight.binding.input.PhysicalKeyboardCapture;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class StreamViewStylusAndKeyboardCaptureTest {

    @Test
    @Config(sdk = {33, 36})
    public void streamViewAndVideoChildDisableAutoHandwritingOnApi33Plus() {
        Context context = RuntimeEnvironment.getApplication();
        StreamView surfaceStream = new StreamView(context);
        assertFalse("StreamView must opt out of Android 13+ auto-handwriting",
                surfaceStream.isAutoHandwritingEnabled());
        surfaceStream.initializeSurface();
        assertNotNull(surfaceStream.getSurfaceView());
        assertFalse("Child SurfaceView must opt out of auto-handwriting",
                surfaceStream.getSurfaceView().isAutoHandwritingEnabled());
    }

    @Test
    public void inputConnectionIsIsolatedByDefaultAndRevokedCleanly() {
        Context context = RuntimeEnvironment.getApplication();
        StreamView view = new StreamView(context);
        List<String> committed = new ArrayList<>();
        view.setInputCallbacks(new StreamView.InputCallbacks() {
            @Override public boolean handleKeyUp(KeyEvent event) { return true; }
            @Override public boolean handleKeyDown(KeyEvent event) { return true; }
            @Override public boolean handleTextInput(CharSequence text) {
                committed.add(text.toString());
                return true;
            }
        });

        // Default state: not a text editor, no InputConnection even if remote field focus arrives.
        assertFalse(view.isTextInputEnabled());
        assertFalse(view.onCheckIsTextEditor());
        assertNull(view.onCreateInputConnection(new EditorInfo()));

        view.setHostTextField(new HostTextField(HostTextField.TYPE_TEXT, 0));
        assertFalse("Remote text field focus alone must not turn StreamView into a text editor",
                view.onCheckIsTextEditor());
        assertNull(view.onCreateInputConnection(new EditorInfo()));

        // Explicitly enabling text input exposes a working HostFieldConnection.
        view.setTextInputEnabled(true);
        assertTrue(view.onCheckIsTextEditor());
        InputConnection hostConn = view.onCreateInputConnection(new EditorInfo());
        assertNotNull(hostConn);
        assertTrue(hostConn.commitText("hello", 1));
        assertEquals(List.of("hello"), committed);

        // Revoking text input immediately blocks stale InputConnection forwards.
        view.setTextInputEnabled(false);
        assertFalse(view.onCheckIsTextEditor());
        assertNull(view.onCreateInputConnection(new EditorInfo()));
        hostConn.commitText("stale", 1);
        assertEquals("Revoked connection must not forward stale text", List.of("hello"), committed);
    }

    @Test
    public void rawInputConnectionAlsoStopsForwardingAfterRevocation() {
        Context context = RuntimeEnvironment.getApplication();
        StreamView view = new StreamView(context);
        List<String> committed = new ArrayList<>();
        view.setInputCallbacks(new StreamView.InputCallbacks() {
            @Override public boolean handleKeyUp(KeyEvent event) { return true; }
            @Override public boolean handleKeyDown(KeyEvent event) { return true; }
            @Override public boolean handleTextInput(CharSequence text) {
                committed.add(text.toString());
                return true;
            }
        });

        view.setTextInputEnabled(true);
        InputConnection rawConn = view.onCreateInputConnection(new EditorInfo());
        assertNotNull(rawConn);
        assertTrue(rawConn.commitText("abc", 1));
        assertEquals(List.of("abc"), committed);

        view.setTextInputEnabled(false);
        rawConn.commitText("ignored", 1);
        assertEquals(List.of("abc"), committed);
    }

    @Test
    public void physicalKeyboardCaptureApiLevelGate() {
        assertFalse(PhysicalKeyboardCapture.isNativeCaptureSupported(25, 2500000));
        assertFalse(PhysicalKeyboardCapture.isNativeCaptureSupported(35, 3500000));
        assertFalse("Android 16.0 (API 36.0) lacks native keyboard capture",
                PhysicalKeyboardCapture.isNativeCaptureSupported(36, 3600000));
        assertTrue("Android 16.1 (API 36.1) enables native keyboard capture",
                PhysicalKeyboardCapture.isNativeCaptureSupported(36, 3600001));
        assertTrue("Android 17+ (API 37+) enables native keyboard capture",
                PhysicalKeyboardCapture.isNativeCaptureSupported(37, 3700000));
    }

    @Test
    @Config(sdk = 29)
    public void physicalKeyboardCaptureIsSafeNoOpBelowApi36() {
        android.app.Activity activity = Robolectric.buildActivity(android.app.Activity.class).create().get();
        Window window = activity.getWindow();
        assertFalse(PhysicalKeyboardCapture.applyToWindow(window, true));
        assertFalse(PhysicalKeyboardCapture.applyToWindows(window, null, true));
        assertFalse(PhysicalKeyboardCapture.hasKeyboardCapture(window));
    }
}
