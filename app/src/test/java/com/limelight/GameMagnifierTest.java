package com.limelight;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;

import com.limelight.binding.input.capture.InputCaptureProvider;
import com.limelight.binding.video.MagnifierLens;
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
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;

/** The magnifier tile, input handling and suppression while a screenshot is being copied. */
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
        game.streamView.initializeSurface();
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

    private static MagnifierLens drawn(Game game) {
        return ReflectionHelpers.getField(game.decoderRenderer.getMagnifier(), "lens");
    }

    private static Game openLens(Activity window) {
        Game game = GameRecoveryTestSupport.establishedGame();
        FrameLayout frame = stream(game);
        window.setContentView(frame);
        game.setIntent(new Intent().putExtra(Game.EXTRA_MAGNIFIER_OPEN, true));
        game.magnifier.onStreamReady();
        layOut(frame);
        assertNotSame(MagnifierLens.CLOSED, drawn(game));
        return game;
    }

    @Test
    @Config(qualifiers = "en-w800dp-h360dp-land-xhdpi")
    public void onlyThePrimaryStreamPersistsTheLens() {
        try (var window = Robolectric.buildActivity(Activity.class).setup()) {
            Game game = openLens(window.get());
            var store = game.getSharedPreferences(GameMagnifier.PREFS, Context.MODE_PRIVATE);
            store.edit().clear().commit();
            for (Intent intent : new Intent[]{new Intent().putExtra(DualScreen.EXTRA_SECOND_SCREEN, true),
                    new Intent().putExtra(SplitScreen.EXTRA_SIDE, 0), new Intent().putExtra(SplitScreen.EXTRA_SIDE, 1)}) {
                game.setIntent(intent);
                game.magnifier.settled();
                assertTrue(store.getAll().isEmpty());
            }
            game.setIntent(new Intent());
            game.magnifier.settled();
            assertEquals(5, store.getAll().size());
            assertTrue(store.getFloat("zoom", 0) > 0);
        }
    }

    @Test
    @Config(qualifiers = "en-w800dp-h360dp-land-xhdpi")
    public void theFirstScreenshotCannotRestoreTheLensWhileTheSecondIsWaitingToDraw() {
        try (var window = Robolectric.buildActivity(Activity.class).setup()) {
            Game game = openLens(window.get());
            List<Runnable> copied = new ArrayList<>();
            game.magnifier.withoutLens(copied::add);
            ShadowLooper.idleMainLooper(200, TimeUnit.MILLISECONDS);
            game.magnifier.withoutLens(copied::add);
            ShadowLooper.idleMainLooper(200, TimeUnit.MILLISECONDS);
            assertEquals(2, copied.size());
            assertSame(MagnifierLens.CLOSED, drawn(game));

            copied.get(0).run();
            game.magnifier.changed();  // A new picture while the second worker is still waiting.
            assertSame(MagnifierLens.CLOSED, drawn(game));
            copied.get(1).run();
            assertNotSame(MagnifierLens.CLOSED, drawn(game));
        }
    }

    @Test
    @Config(qualifiers = "en-w800dp-h360dp-land-xhdpi")
    public void reopeningTheLensAndCancellingTheNewerCaptureCannotExposeTheEarlierOne() {
        try (var window = Robolectric.buildActivity(Activity.class).setup()) {
            Game game = openLens(window.get());
            game.magnifier.closed();
            List<Runnable> restore = new ArrayList<>();
            game.magnifier.withoutLens(restore::add);
            assertEquals(1, restore.size());  // The lens was closed, so there is no settling delay.
            game.getIntent().putExtra(Game.EXTRA_MAGNIFIER_OPEN, true);
            game.magnifier.onStreamReady();
            assertTrue(game.magnifier.isOpen());
            assertSame(MagnifierLens.CLOSED, drawn(game));

            game.magnifier.withoutLens(restore::add);
            assertEquals(1, restore.size());
            ShadowLooper.idleMainLooper(200, TimeUnit.MILLISECONDS);
            restore.get(1).run();
            assertSame(MagnifierLens.CLOSED, drawn(game));
            restore.get(0).run();
            assertNotSame(MagnifierLens.CLOSED, drawn(game));
        }
    }

    @Test
    @Config(qualifiers = "en-w800dp-h360dp-land-xhdpi")
    public void aCancelledCaptureDoesNotRestoreTheLensInTheBackgroundOrReopenAClosedLens() {
        try (var window = Robolectric.buildActivity(Activity.class).setup()) {
            Game game = openLens(window.get());
            List<Runnable> restore = new ArrayList<>();
            game.magnifier.withoutLens(restore::add);
            ShadowLooper.idleMainLooper(200, TimeUnit.MILLISECONDS);
            game.foreground = false;
            game.foregroundGeneration++;
            restore.get(0).run();
            assertSame(MagnifierLens.CLOSED, drawn(game));
            game.foreground = true;
            game.streamView.getViewTreeObserver().dispatchOnPreDraw();
            assertNotSame(MagnifierLens.CLOSED, drawn(game));

            game.magnifier.withoutLens(restore::add);
            ShadowLooper.idleMainLooper(200, TimeUnit.MILLISECONDS);
            game.magnifier.closed();
            restore.get(1).run();
            assertFalse(game.magnifier.isOpen());
            assertSame(MagnifierLens.CLOSED, drawn(game));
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
