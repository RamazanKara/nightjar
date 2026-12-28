package com.limelight;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;

import com.limelight.binding.input.capture.InputCaptureProvider;
import com.limelight.binding.video.StreamMagnifier.Support;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.ui.MagnifierView;
import com.limelight.ui.StreamView;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.Collections;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;

/** What the magnifier's tile does where the stream cannot show it, and what a closed lens costs. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "en", application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, com.limelight.ui.MagnifierViewTest.CursorEvent.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameMagnifierTest {
    private final Context context = RuntimeEnvironment.getApplication();

    @Test
    public void theTileNamesTheSettingToChange() {
        String vulkan = context.getString(R.string.title_vulkan_render), front = context.getString(R.string.direct_to_screen_fastest);
        assertTrue(GameMagnifier.explanation(context, Support.DIRECT, true).contains(vulkan));
        String unavailable = GameMagnifier.explanation(context, Support.DIRECT, false);
        assertFalse("not one that is on already, or that this device lacks", unavailable.contains(vulkan));
        assertTrue(GameMagnifier.explanation(context, Support.FRONT_BUFFER, true).contains(front));
        assertEquals(context.getString(R.string.stream_magnifier_starting), GameMagnifier.explanation(context, Support.STARTING, true));
    }

    /** A click on the lens of a stream, let go over the game, through the stream's own input handling. */
    @Test
    public void aClickThatBeganOnTheLensSendsThePcNothing() {
        for (int tool : new int[] {MotionEvent.TOOL_TYPE_MOUSE, MotionEvent.TOOL_TYPE_FINGER}) {
            GameTouchInputTest.RecordingConnection connection = new GameTouchInputTest.RecordingConnection();
            Game game = GameTouchInputTest.game(connection);
            ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {
                @Override public boolean isCapturingActive() { return true; }
            });
            FrameLayout frame = stream(game);
            game.setIntent(new Intent().putExtra(Game.EXTRA_MAGNIFIER_OPEN, true));
            game.magnifier.onStreamReady();
            layOut(frame);
            assertTrue("a reconnect brings the lens back", game.magnifier.isOpen());
            View lens = frame.getChildAt(frame.getChildCount() - 1);
            assertTrue(lens instanceof MagnifierView);
            float x = lens.getX() + 20, y = lens.getY() + lens.getHeight() / 2f;
            int button = MotionEvent.BUTTON_PRIMARY;

            send(frame, tool, MotionEvent.ACTION_DOWN, 0, button, x, y);
            send(frame, tool, MotionEvent.ACTION_BUTTON_PRESS, button, button, x, y);
            send(frame, tool, MotionEvent.ACTION_BUTTON_RELEASE, button, 0, 5, 5);
            send(frame, tool, MotionEvent.ACTION_UP, 0, 0, 5, 5);
            assertEquals("tool " + tool, Collections.emptyList(), connection.buttons);
            assertTrue("the PC's pointer stays", connection.positions.isEmpty());

            // The same click beside it is the game's.
            send(frame, tool, MotionEvent.ACTION_DOWN, 0, button, 5, 5);
            send(frame, tool, MotionEvent.ACTION_BUTTON_PRESS, button, button, 5, 5);
            assertEquals("tool " + tool, Collections.singletonList("down " + MouseButtonPacket.BUTTON_LEFT), connection.buttons);
        }
    }

    private static FrameLayout stream(Game game) {
        FrameLayout frame = new FrameLayout(game);
        game.streamView = new StreamView(game);
        game.streamView.initializeSurface(false);
        game.streamView.setOnTouchListener(game);
        game.streamView.setOnGenericMotionListener(game);
        frame.addView(game.streamView, new FrameLayout.LayoutParams(1600, 720));
        layOut(frame);
        return frame;
    }

    private static void layOut(View frame) {
        frame.measure(View.MeasureSpec.makeMeasureSpec(1600, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(720, View.MeasureSpec.EXACTLY));
        frame.layout(0, 0, 1600, 720);
    }

    private static void send(View frame, int tool, int action, int button, int held, float x, float y) {
        MotionEvent.PointerProperties[] ids = {new MotionEvent.PointerProperties()};
        ids[0].toolType = tool;
        MotionEvent.PointerCoords[] at = {new MotionEvent.PointerCoords()};
        at[0].x = x;
        at[0].y = y;
        MotionEvent event = MotionEvent.obtain(1000, 1010, action, 1, ids, at, 0, held, 1, 1, 0, 0, InputDevice.SOURCE_MOUSE, 0);
        ReflectionHelpers.callInstanceMethod(event, "setActionButton", ReflectionHelpers.ClassParameter.from(int.class, button));
        try {
            if (action == MotionEvent.ACTION_BUTTON_PRESS || action == MotionEvent.ACTION_BUTTON_RELEASE) {
                // What no view takes comes to the activity.
                if (!frame.dispatchGenericMotionEvent(event)) ((Game) frame.getContext()).onGenericMotionEvent(event);
            } else frame.dispatchTouchEvent(event);
        } finally {
            event.recycle();
        }
    }

    @Test
    public void withoutALensNothingIsHeldBackAndAScreenshotDoesNotWait() {
        Game game = Robolectric.buildActivity(Game.class).get();
        assertFalse(game.magnifier.isOpen());
        AtomicInteger captures = new AtomicInteger();
        game.magnifier.withoutLens(restore -> {
            captures.incrementAndGet();
            restore.run();
        });
        assertEquals(1, captures.get());
        game.magnifier.raise();
        game.magnifier.onOverlaysHidden();
        game.setIntent(new Intent());
        game.magnifier.onStreamReady();
        assertFalse("it never opens by itself", game.magnifier.isOpen());
    }
}
