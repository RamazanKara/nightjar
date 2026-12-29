/** Live editor parity, input and late answers on rate-change and older PCs. */
package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;

import com.limelight.R;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.StreamMenuModel.LiveBitrate;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static com.limelight.ui.ControlCenterTest.byKeys;
import static com.limelight.ui.ControlCenterTest.layOut;
import static com.limelight.ui.ControlCenterTest.settle;
import static com.limelight.ui.StreamMenu.Item.*;
import static com.limelight.ui.StreamMenuModel.LiveBitrate.*;
import static com.limelight.ui.StreamMenuTestSupport.options;
import static com.limelight.ui.StreamMenuTestSupport.press;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class StreamMenuBitrateTest {
    private static ChoiceButton mode(StreamMenu menu, LiveBitrate mode) {
        return menu.sheet().getWindow().getDecorView().findViewWithTag(mode);
    }

    private static void tap(View choice) {
        long start = SystemClock.uptimeMillis();
        for (int action : new int[]{MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP}) {
            MotionEvent event = MotionEvent.obtain(start, start + action * 30L, action,
                    choice.getWidth() / 2f, choice.getHeight() / 2f, 0);
            assertTrue(choice.dispatchTouchEvent(event));
            event.recycle();
        }
        ShadowLooper.idleMainLooper(80, TimeUnit.MILLISECONDS);
    }

    private static int sliders(View v) {
        if (v instanceof StepSlider) return 1;
        if (!(v instanceof ViewGroup group)) return 0;
        int count = 0;
        for (int i = 0; i < group.getChildCount(); i++) count += sliders(group.getChildAt(i));
        return count;
    }

    @Test
    public void theOnlyEditorShowsOnlySupportedChoicesIncludingOnLegacyHosts() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            for (String fixture : new String[]{"rubylight-serverinfo.xml", "vibepollo-serverinfo.xml",
                    "sunshine-serverinfo.xml"}) {
                for (boolean nativeRates : new boolean[]{false, true}) {
                    StreamMenu.Options o = options(fixture, NvApp.Role.STREAM);
                    o.rateChange = nativeRates;
                    o.bitrateKbps = 20_000;
                    o.bitrateChange = kbps -> { throw new AssertionError("opening changed the bitrate"); };
                    o.bitrateModeChange = mode -> { throw new AssertionError("opening changed the mode"); };
                    StreamMenu menu = new StreamMenu(activity, () -> o, item -> fail(item.name()));
                    menu.show();
                    menu.select(ControlCenterModel.PICTURE);
                    boolean editor = nativeRates || !fixture.startsWith("sunshine");
                    boolean auto = fixture.startsWith("rubylight");
                    assertEquals(fixture, editor ? 1 : 0, sliders(menu.sheet().panel()));
                    assertNull(menu.row(AUTOMATIC_BITRATE));
                    assertEquals(fixture, auto, mode(menu, AUTO) != null);
                    assertEquals(fixture, nativeRates, mode(menu, KEEP) != null);
                    assertEquals(fixture, nativeRates || auto, mode(menu, MANUAL) != null);
                    assertEquals(fixture, editor, menu.bitrateSlider() != null);
                    menu.sheet().dismiss();
                }
            }
        }
    }

    @Test
    public void anEncoderBudgetWithoutPermissionNeverOffersTheEditor() {
        StreamMenu.Options o = options("rubylight-serverinfo.xml", NvApp.Role.STREAM);
        o.host.permission = 0;
        assertFalse(StreamMenuCatalog.canAuto(o));
        List<StreamMenu.Item> visible = StreamMenuTestSupport.items(StreamMenu.mainPage(o));
        assertFalse(visible.contains(BITRATE));
        assertFalse(visible.contains(RATE_CHANGE));
        assertFalse(visible.contains(AUTOMATIC_BITRATE));
        assertFalse(visible.contains(AUTOMATIC_QUALITY));
    }

    @Test
    public void touchAndDpadSelectOneModeAndAutoCancelsALateStep() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            StreamMenu.Options o = options("rubylight-serverinfo.xml", NvApp.Role.STREAM);
            o.rateChange = true;
            o.automaticBitrateOn = true;
            o.bitrateKbps = 12_345;
            o.bitrateLimitKbps = 15_000;
            o.startBitrateText = () -> activity.getString(R.string.stream_bitrate_keep);
            o.startBitrateKeep = () -> fail("no rate requested for the next stream");
            List<Integer> sent = new ArrayList<>();
            List<LiveBitrate> actions = new ArrayList<>();
            o.bitrateChange = kbps -> { sent.add(kbps); return kbps; };
            o.bitrateModeChange = next -> {
                actions.add(next);
                o.automaticBitrateOn = next == AUTO;
                o.keepBitrateOn = next == KEEP;
            };
            StreamMenu menu = new StreamMenu(activity, () -> o, item -> fail(item.name()));
            menu.show();
            settle();
            byKeys(menu.sheet().panel());
            menu.openQuality(RATE_CHANGE);
            layOut(activity, menu);
            StepSlider slider = menu.bitrateSlider();
            assertEquals(BitrateSlider.progress(o.bitrateLimitKbps), slider.getMax());
            assertFalse(slider.isEnabled());
            assertSame(mode(menu, AUTO), menu.sheet().getCurrentFocus());
            assertTrue(mode(menu, AUTO).createAccessibilityNodeInfo().isChecked());
            assertTrue(mode(menu, MANUAL).getContentDescription().toString().contains("Bitrate"));
            assertTrue("the frame rate is still editable", menu.row(RATE_CHANGE).isEnabled());
            assertTrue(menu.row(RATE_CHANGE).requestFocus());
            o.frameRateAutomatic = true;
            menu.refresh();
            assertFalse("no empty dialog while both rates run automatically", menu.row(RATE_CHANGE).isEnabled());
            assertSame(mode(menu, AUTO), menu.sheet().getCurrentFocus());
            menu.row(RATE_CHANGE).performClick();
            tap(mode(menu, MANUAL));
            assertTrue(menu.row(RATE_CHANGE).isEnabled());
            assertTrue(slider.isEnabled());
            assertTrue(mode(menu, MANUAL).isSelected());
            assertFalse(mode(menu, AUTO).isSelected());
            assertTrue(menu.startBitrateTile().isEnabled());
            assertSame(slider.getParent().getParent().getParent(), menu.startBitrateTile().getParent());
            assertTrue(slider.onKeyDown(KeyEvent.KEYCODE_DPAD_RIGHT,
                    new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_RIGHT)));
            assertFalse("a pending step cannot save the previous rate", menu.startBitrateTile().isEnabled());
            tap(mode(menu, AUTO));
            settle();
            assertTrue(sent.isEmpty());
            assertEquals(View.GONE, menu.startBitrateTile().getVisibility());
            assertEquals(BitrateSlider.progress(12_345), slider.getPosition());
            byKeys(menu.sheet().panel());
            assertTrue(mode(menu, KEEP).requestFocus());
            press(menu, KeyEvent.KEYCODE_DPAD_CENTER);
            settle();
            assertEquals(java.util.Arrays.asList(MANUAL, AUTO, KEEP), actions);
            assertTrue(mode(menu, KEEP).isSelected());
            assertTrue(slider.isEnabled());
            assertSame(mode(menu, KEEP), menu.sheet().getCurrentFocus());
            // Host refusal and refresh update the selection without firing a second action.
            o.keepBitrateOn = false;
            o.bitrateKbps = 11_000;
            menu.refresh();
            assertTrue(mode(menu, MANUAL).isSelected());
            assertFalse(mode(menu, KEEP).isSelected());
            assertSame(slider, menu.bitrateSlider());
            assertEquals(BitrateSlider.progress(11_000), slider.getPosition());
            assertTrue(menu.startBitrateTile().isEnabled());
            assertEquals(3, actions.size());
            menu.back();
            assertSame(menu.row(RATE_CHANGE), menu.sheet().getCurrentFocus());
            menu.sheet().dismiss();
        }
    }
}
