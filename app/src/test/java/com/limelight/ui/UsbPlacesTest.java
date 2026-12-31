package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.content.res.Configuration;
import android.graphics.Rect;
import android.hardware.usb.UsbDevice;
import android.util.DisplayMetrics;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;

import androidx.window.layout.FoldingFeature;
import androidx.window.layout.WindowLayoutInfo;

import com.google.android.material.materialswitch.MaterialSwitch;
import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.UsbDevicesActivity;
import com.limelight.binding.input.HeldInputState;
import com.limelight.binding.input.pad.ModernController;
import com.limelight.binding.usb.UsbAnswers;
import com.limelight.binding.usb.UsbGear;
import com.limelight.binding.usb.UsbTable;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.UsbQuestionCard.Stage;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

/** Where the parts of the page "USB devices" and of its question stand, on phones and folding screens, and what folding does to them. */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni", qualifiers = "w750dp-h832dp-port-night-420dpi")
public class UsbPlacesTest {
    private static final String OPEN = "w750dp-h832dp-port-%s-420dpi", SIDEWAYS = "w832dp-h750dp-land-%s-420dpi", CLOSED = "w411dp-h960dp-port-%s-420dpi",
            COVER = "w344dp-h882dp-port-%s-420dpi", FLIP = "w360dp-h374dp-land-%s-420dpi";
    private static final String WHEEL = "Logitech G29", KEY = "046d:c24f", PC = "Living Room PC";
    private final Context context = RuntimeEnvironment.getApplication();

    /** A wheel that comes along by itself, and one of each other kind. */
    @Before public void plugIn() throws Exception {
        UsbGear.takesUsb(context);
        UsbGear.pcSays("pc", "ready");
        String bus = "/dev/bus/usb/001/00";
        UsbGear.plugIn(context, UsbGear.wheel(bus + 1), true);
        UsbGear.plugIn(context, UsbGear.stick(bus + 2), true);
        UsbGear.plugIn(context, UsbGear.device(bus + 3, "Intuos S", 0x056a, 0x0374, new int[] {3, 1, 2}), true);
        UsbGear.plugIn(context, UsbGear.drive(bus + 4), true);
        UsbGear.plugIn(context, UsbGear.device(bus + 5, "YubiKey OTP+FIDO+CCID", 0x1050, 0x0407, new int[] {3, 1, 1}, new int[] {3, 0, 0}, new int[] {11, 0, 0}), true);
        UsbGear.plugIn(context, UsbGear.keyboard(bus + 6), true);
        answers().answer(KEY, true, true);
    }

    @After public void unplug() {
        KnownCapabilities.clear();
        UsbAnswers.streamStarts(false, "pc");
        answers();
    }

    private UsbAnswers answers() {
        return UsbAnswers.before(context, "pc");
    }

    private static ActivityController<UsbDevicesActivity> page() {
        return Robolectric.buildActivity(UsbDevicesActivity.class, new Intent(RuntimeEnvironment.getApplication(), UsbDevicesActivity.class)
                .putExtra("host_uuid", "pc").putExtra("host_name", PC));
    }

    /** Every row of a list has the same edges, and the actions stand beside the words in all of them or in none. */
    @Test public void theRowsShareTheirEdges() {
        for (String device : new String[] {CLOSED, OPEN, COVER, FLIP}) for (String lang : new String[] {"en-rUS", "de"}) {
            RuntimeEnvironment.setQualifiers(lang + "-" + String.format(device, "night"));
            try (ActivityController<UsbDevicesActivity> controller = page()) {
                controller.setup().visible();
                DisplayMetrics size = controller.get().getResources().getDisplayMetrics();
                ScreenShots.fit(controller.get(), size.widthPixels, size.heightPixels);
                UsbDeviceList list = list(controller.get());
                UsbDeviceList.Row first = list.row(0);
                for (int i = 0; i < list.getChildCount(); i++) {
                    UsbDeviceList.Row row = list.row(i);
                    assertEquals(first.mark.getLeft(), row.mark.getLeft());
                    assertEquals(first.name.getLeft(), row.name.getLeft());
                    assertEquals(row.name.getLeft(), row.state.getLeft());
                    assertEquals(first.more.getRight(), row.more.getRight());
                    if (row.action == null) {
                        assertTrue(row.getHeight() <= first.getHeight());
                        continue;
                    }
                    assertEquals(first.getHeight(), row.getHeight());
                    assertEquals(first.action.getLeft(), row.action.getLeft());
                    assertEquals(first.action.getRight(), row.action.getRight());
                    assertEquals(list.under(), row.action.getTop() >= row.state.getBottom());
                    assertTrue("a cut-off action", row.action.getLayout().getEllipsisCount(0) == 0);
                    assertTrue("a cut-off state line", row.state.getLayout().getEllipsisCount(row.state.getLineCount() - 1) == 0);
                }
            }
        }
    }

    /** Flat or half open, upright or sideways: no part of the question is nearer to the crease than the clear strip, nor behind it. */
    @Test public void theQuestionStandsOnOneSideOfTheCrease() throws Exception {
        for (String device : new String[] {OPEN, SIDEWAYS}) for (boolean half : new boolean[] {false, true}) for (String lang : new String[] {"en-rUS", "de"}) {
            RuntimeEnvironment.setQualifiers(lang + "-" + String.format(device, "night"));
            try (ActivityController<UsbDevicesActivity> controller = page()) {
                controller.setup().visible();
                DisplayMetrics size = controller.get().getResources().getDisplayMetrics();
                UsbQuestionSheet question = new UsbQuestionSheet(controller.get(), WHEEL, PC, Stage.ASK, null, yes -> { });
                question.open();
                settle();
                Rect hinge = middle(size);
                crease(question, hinge, half);
                for (int i = 0; i < 2; i++) {
                    settle();
                    View window = question.sheet().getWindow().getDecorView();
                    window.measure(View.MeasureSpec.makeMeasureSpec(size.widthPixels, View.MeasureSpec.EXACTLY),
                            View.MeasureSpec.makeMeasureSpec(size.heightPixels, View.MeasureSpec.EXACTLY));
                    window.layout(0, 0, size.widthPixels, size.heightPixels);
                }
                Rect panel = at(question.sheet().findViewById(com.google.android.material.R.id.design_bottom_sheet));
                int clear = Math.round(24 * size.density);
                assertTrue(device + " " + panel, hinge.height() > hinge.width() ? panel.left >= hinge.right + clear : panel.top >= hinge.bottom + clear);
                assertTrue(panel.right <= size.widthPixels && panel.bottom <= size.heightPixels);
                question.sheet().dismiss();
            }
        }
    }

    /** Unfolded with a question open and "…" of the third device chosen, then folded: all of it stays, and nothing was answered. */
    @Test public void foldingKeepsTheQuestionTheChosenDeviceAndTheFocus() {
        try (ActivityController<UsbDevicesActivity> controller = page()) {
            controller.setup().visible();
            UsbDevicesActivity screen = controller.get();
            DisplayMetrics open = screen.getResources().getDisplayMetrics();
            ScreenShots.fit(screen, open.widthPixels, open.heightPixels);
            fold(screen, middle(open), false);
            ScreenShots.fit(screen, open.widthPixels, open.heightPixels);
            list(screen).row(2).more.performClick();
            assertTrue(list(screen).row(2).isSelected());
            list(screen).row(2).more.requestFocusFromTouch();
            assertTrue(list(screen).row(2).more.isFocused());

            List<Boolean> answers = new ArrayList<>();
            UsbQuestionSheet question = new UsbQuestionSheet(screen, WHEEL, PC, Stage.ASK, null, answers::add);
            question.open();
            buttons(question).yes.performClick();
            assertTrue("a press that was meant for something else", answers.isEmpty());
            ShadowLooper.idleMainLooper(UsbTable.CARD_STILL_MS, TimeUnit.MILLISECONDS);

            RuntimeEnvironment.setQualifiers(String.format(CLOSED, "night"));
            controller.configurationChange(new Configuration(RuntimeEnvironment.getApplication().getResources().getConfiguration()));
            question.sheet().getWindow().getDecorView().dispatchConfigurationChanged(screen.getResources().getConfiguration());
            fold(screen, null, false);
            crease(question, null, false);
            DisplayMetrics closed = screen.getResources().getDisplayMetrics();
            ScreenShots.fit(screen, closed.widthPixels, closed.heightPixels);
            assertTrue(question.sheet().isShowing());
            assertEquals(Stage.ASK, question.stage());
            buttons(question).yes.performClick();
            buttons(question).no.performClick();
            assertTrue("folding answered it", answers.isEmpty());
            assertTrue(list(screen).row(2).more.isFocused());
            assertFalse("one side has no chosen row", list(screen).row(2).isSelected());
            ShadowLooper.idleMainLooper(UsbTable.CARD_STILL_MS, TimeUnit.MILLISECONDS);
            buttons(question).yes.performClick();
            assertEquals(Collections.singletonList(true), answers);
            question.sheet().dismiss();
        }
    }

    /** What is plugged in may be a keyboard or a gamepad to Android too: the page and what it is busy with stay. */
    @Test public void aKeyboardPluggedInLeavesThePageAsItIs() {
        try (ActivityController<UsbDevicesActivity> controller = page()) {
            controller.setup().visible();
            UsbDevicesActivity screen = controller.get();
            Configuration now = new Configuration(screen.getResources().getConfiguration());
            now.keyboard = Configuration.KEYBOARD_QWERTY;
            now.keyboardHidden = now.hardKeyboardHidden = Configuration.KEYBOARDHIDDEN_NO;
            now.navigation = Configuration.NAVIGATION_DPAD;
            now.touchscreen = Configuration.TOUCHSCREEN_NOTOUCH;
            controller.configurationChange(now);
            assertSame(screen, controller.get());
            assertFalse(screen.isDestroyed());
        }
    }

    /** Dragged or tapped, the switch behind "…" says the same. */
    @Test public void theSwitchCountsHoweverItIsMoved() {
        RuntimeEnvironment.setQualifiers(String.format(CLOSED, "night"));
        try (ActivityController<UsbDevicesActivity> controller = page()) {
            controller.setup().visible();
            list(controller.get()).row(0).more.performClick();
            MaterialSwitch along = find(ShadowDialog.getLatestDialog().getWindow().getDecorView());
            assertTrue(along.isChecked());
            // A drag ends in this call, without a click.
            along.setChecked(false);
            assertFalse(answers().along(KEY));
            along.performClick();
            assertTrue(answers().along(KEY));
        }
    }

    /** The page has Android asked before the switch counts, and says so when a marked device got a no. */
    @Test public void theSwitchWaitsForAndroidAndANoIsInTheList() {
        RuntimeEnvironment.setQualifiers(String.format(CLOSED, "night"));
        UsbDevice stick = UsbGear.stick("/dev/bus/usb/001/002");
        UsbGear.plugIn(context, stick, false);
        try (ActivityController<UsbDevicesActivity> controller = page()) {
            controller.setup().visible();
            list(controller.get()).row(1).more.performClick();
            android.app.Dialog sheet = ShadowDialog.getLatestDialog();
            find(sheet.getWindow().getDecorView()).performClick();
            assertFalse(answers().along("044f:b10a"));
            assertFalse("a switch that is not on yet", sheet.isShowing());
            UsbGear.answered(context, "com.limelight.USB_QUESTION_PERMISSION", stick, true);
            assertTrue(answers().along("044f:b10a"));
            assertEquals(context.getString(R.string.usb_comes_along), list(controller.get()).row(1).state.getText().toString());
        }
        UsbGear.plugIn(context, stick, false);
        context.getSharedPreferences("usb_forwarding", Context.MODE_PRIVATE).edit().putStringSet("refused", Collections.singleton("044f:b10a")).commit();
        try (ActivityController<UsbDevicesActivity> controller = page()) {
            controller.setup().visible();
            UsbDeviceList.Row row = list(controller.get()).row(1);
            assertEquals(context.getString(R.string.usb_android_refused), row.state.getText().toString());
            assertEquals(context.getString(R.string.usb_use), row.action.getText().toString());
        }
    }

    private static MaterialSwitch find(View view) {
        if (view instanceof MaterialSwitch found) return found;
        if (!(view instanceof ViewGroup group)) return null;
        for (int i = 0; i < group.getChildCount(); i++) {
            MaterialSwitch found = find(group.getChildAt(i));
            if (found != null) return found;
        }
        return null;
    }

    /** Over a stream the card stands in the half without the picture, and no touch control looks out from under it. */
    @Test public void overAStreamTheTouchControlsGiveWayToTheCard() throws Exception {
        for (String device : new String[] {OPEN, SIDEWAYS, CLOSED}) for (boolean half : new boolean[] {false, true}) {
            if (half && device.equals(CLOSED)) continue;
            RuntimeEnvironment.setQualifiers(String.format(device, "night"));
            try (ActivityController<ConnectingScreenTest.Stream> controller = Robolectric.buildActivity(ConnectingScreenTest.Stream.class)) {
                controller.setup().visible();
                Activity screen = controller.get();
                DisplayMetrics size = screen.getResources().getDisplayMetrics();
                Rect hinge = device.equals(CLOSED) ? null : new Rect(0, size.heightPixels / 2, size.widthPixels, size.heightPixels / 2);
                int down = half ? size.heightPixels / 2 : 0;
                ModernController controls = controls(screen, size, down);
                UsbQuestionPanel question = new UsbQuestionPanel(screen, WHEEL, PC, yes -> { }, controls::stepAside);
                question.open();
                settle();
                crease(question, hinge, half);
                for (int i = 0; i < 2; i++) {
                    ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
                    settle();
                }
                Rect card = at(ReflectionHelpers.getField(question, "body"));
                List<Rect> shown = new ArrayList<>();
                controls.collectVisibleBounds(shown);
                assertFalse(device, shown.isEmpty());
                if (hinge != null) assertTrue(card + " at the crease", card.top >= hinge.bottom + Math.round(24 * size.density));
                for (Rect control : shown) {
                    control.offset(0, down);
                    assertFalse(control + " under " + card, Rect.intersects(control, card));
                }
                question.close();
            }
        }
    }

    private static ModernController controls(Activity screen, DisplayMetrics size, int down) {
        FrameLayout window = new FrameLayout(screen), pad = new FrameLayout(screen);
        FrameLayout.LayoutParams at = new FrameLayout.LayoutParams(size.widthPixels, size.heightPixels - down);
        at.topMargin = down;
        window.addView(pad, at);
        screen.setContentView(window, new FrameLayout.LayoutParams(size.widthPixels, size.heightPixels));
        ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
        ModernController.clearLayouts(screen);
        ModernController controls = new ModernController(screen, pad, new HeldInputState.Sink() {
            @Override public void key(int key, boolean down) { }
            @Override public void mouse(int button, boolean down) { }
            @Override public void gamepad(int buttons, short lx, short ly, short rx, short ry, byte lt, byte rt) { }
        }, new PreferenceConfiguration(), "pc/app");
        controls.refreshLayout();
        return controls;
    }

    private static UsbQuestionCard.Pair buttons(Object question) {
        return UsbCards.card(question).buttons;
    }

    private static UsbDeviceList list(UsbDevicesActivity screen) {
        return ReflectionHelpers.getField(screen, "list");
    }

    private static Rect middle(DisplayMetrics size) {
        boolean upright = size.heightPixels >= size.widthPixels;
        return upright ? new Rect(size.widthPixels / 2, 0, size.widthPixels / 2, size.heightPixels)
                : new Rect(0, size.heightPixels / 2, size.widthPixels, size.heightPixels / 2);
    }

    private static WindowLayoutInfo info(Rect hinge, boolean half) {
        if (hinge == null) return new WindowLayoutInfo(Collections.emptyList());
        return new WindowLayoutInfo(Collections.singletonList(new FoldingFeature() {
            @Override public Rect getBounds() { return hinge; }
            @Override public boolean isSeparating() { return half; }
            @Override public OcclusionType getOcclusionType() { return OcclusionType.NONE; }
            @Override public Orientation getOrientation() { return hinge.width() > hinge.height() ? Orientation.HORIZONTAL : Orientation.VERTICAL; }
            @Override public State getState() { return half ? State.HALF_OPENED : State.FLAT; }
        }));
    }

    private static void fold(UsbDevicesActivity screen, Rect hinge, boolean half) {
        fold(AdaptiveLayout.attach(screen, screen.findViewById(android.R.id.content)), hinge, half);
    }

    /** What the window says to the layout the question asks. */
    private static void crease(Object question, Rect hinge, boolean half) {
        fold(ReflectionHelpers.<AdaptiveLayout>getField(question, "layout"), hinge, half);
    }

    private static void fold(AdaptiveLayout layout, Rect hinge, boolean half) {
        androidx.core.util.Consumer<WindowLayoutInfo> listener = ReflectionHelpers.getField(layout, "listener");
        listener.accept(info(hinge, half));
    }

    private static Rect at(View view) {
        Rect rect = new Rect(0, 0, view.getWidth(), view.getHeight());
        ((ViewGroup) view.getRootView()).offsetDescendantRectToMyCoords(view, rect);
        // What a view scrolls is inside it and says nothing about where it stands.
        rect.offset(view.getScrollX(), view.getScrollY());
        return rect;
    }

    private static void settle() throws InterruptedException {
        for (int i = 0; i < 10; i++) {
            Thread.sleep(20);
            ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS);
        }
    }
}
