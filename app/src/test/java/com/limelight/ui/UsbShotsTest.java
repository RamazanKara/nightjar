package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.app.Dialog;
import android.content.Context;
import android.content.Intent;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Rect;
import android.os.Build;
import android.preference.PreferenceManager;
import android.util.DisplayMetrics;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.ImageView;

import androidx.window.layout.FoldingFeature;
import androidx.window.layout.WindowLayoutInfo;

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

import org.junit.Assume;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import java.io.File;
import java.io.PrintStream;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/**
 * Draws the page "USB devices" and its question on phones and folding screens, with a file beside each picture that says where every
 * part stands, and checks what folding does to them. A line of scenes.txt:
 * {@code #usb name open show=list|more|ask|working|set_up|failed fold=flat|half over=stream pc=needs_setup look=day lang=de font=1.3}.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni", qualifiers = "w750dp-h832dp-port-night-420dpi")
public class UsbShotsTest {
    private static final String OPEN = "w750dp-h832dp-port-%s-420dpi", SIDEWAYS = "w832dp-h750dp-land-%s-420dpi", CLOSED = "w411dp-h960dp-port-%s-420dpi";
    private static final Map<String, String> DEVICES = Map.of("phone", "w412dp-h915dp-port-%s-420dpi", "closed", CLOSED, "open", OPEN,
            "openland", SIDEWAYS, "cover", "w344dp-h882dp-port-%s-420dpi", "flip", "w360dp-h374dp-land-%s-420dpi",
            "split", "w375dp-h832dp-port-%s-420dpi", "tablet", "w1280dp-h800dp-land-%s-xhdpi", "tv", "w960dp-h540dp-land-television-%s-xhdpi");

    private static final String WHEEL = "Logitech G29", PC = "Living Room PC";

    @Before public void plugIn() throws Exception {
        plugIn("ready");
    }

    /** A wheel that comes along by itself, and one of each other kind. */
    private static void plugIn(String pc) throws Exception {
        Context context = RuntimeEnvironment.getApplication();
        UsbGear.takesUsb(context);
        UsbGear.pcSays("pc", pc);
        String bus = "/dev/bus/usb/001/00";
        UsbGear.plugIn(context, UsbGear.wheel(bus + 1), true);
        UsbGear.plugIn(context, UsbGear.stick(bus + 2), true);
        UsbGear.plugIn(context, UsbGear.device(bus + 3, "Intuos S", 0x056a, 0x0374, new int[] {3, 1, 2}), true);
        UsbGear.plugIn(context, UsbGear.drive(bus + 4), true);
        UsbGear.plugIn(context, UsbGear.device(bus + 5, "YubiKey OTP+FIDO+CCID", 0x1050, 0x0407, new int[] {3, 1, 1}, new int[] {3, 0, 0}, new int[] {11, 0, 0}), true);
        UsbGear.plugIn(context, UsbGear.keyboard(bus + 6), true);
        new UsbAnswers(context).answer("046d:c24f", true, true);
    }

    @After public void unplug() {
        KnownCapabilities.clear();
        UsbAnswers.streamStarts(false);
        UsbAnswers.beforeStream();
    }

    private static ActivityController<UsbDevicesActivity> page() {
        return Robolectric.buildActivity(UsbDevicesActivity.class, new Intent(RuntimeEnvironment.getApplication(), UsbDevicesActivity.class)
                .putExtra("host_uuid", "pc").putExtra("host_name", PC));
    }

    @Test public void scenes() throws Exception {
        String output = System.getenv("NIGHTJAR_PREVIEW_OUTPUT");
        Assume.assumeTrue("previews are an explicitly requested local capture", output != null && !output.isBlank());
        File list = new File(output, "scenes.txt");
        Assume.assumeTrue("no scenes.txt", list.isFile());
        String device = Build.FINGERPRINT;
        // The app leaves its own typeface out under Robolectric. Here it is what the picture is for.
        ReflectionHelpers.setStaticField(Build.class, "FINGERPRINT", "shots");
        int failed = 0;
        try (PrintStream log = new PrintStream(new File(output, "usb-shots.log"))) {
            for (String line : Files.readAllLines(list.toPath())) {
                if (!line.startsWith("#usb ")) continue;
                try {
                    shoot(line.substring(5).trim().split("\\s+"), new File(output));
                    log.println("SHOT " + line);
                } catch (Throwable t) {
                    failed++;
                    log.println("FAILED " + line);
                    t.printStackTrace(log);
                }
            }
        } finally {
            ReflectionHelpers.setStaticField(Build.class, "FINGERPRINT", device);
            RuntimeEnvironment.setFontScale(1f);
        }
        assertEquals("see usb-shots.log", 0, failed);
    }

    private static void shoot(String[] parts, File directory) throws Exception {
        Map<String, String> keys = new HashMap<>();
        for (int i = 2; i < parts.length; i++) keys.put(parts[i].substring(0, parts[i].indexOf('=')), parts[i].substring(parts[i].indexOf('=') + 1));
        String look = keys.getOrDefault("look", "dark"), show = keys.getOrDefault("show", "list"), fold = keys.getOrDefault("fold", "none");
        RuntimeEnvironment.setQualifiers(keys.getOrDefault("lang", "en-rUS") + "-"
                + String.format(DEVICES.get(parts[1]), "day".equals(look) ? "notnight" : "night"));
        RuntimeEnvironment.setFontScale(Float.parseFloat(keys.getOrDefault("font", "1")));
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear()
                .putBoolean(AppTheme.HIGH_CONTRAST, "hc".equals(look)).commit();
        UsbGear.pcSays("pc", keys.getOrDefault("pc", "ready"));
        // Whoever is asked about has not come along yet.
        new UsbAnswers(RuntimeEnvironment.getApplication()).answer("046d:c24f", true, "list".equals(show) || "more".equals(show));
        DisplayMetrics size = RuntimeEnvironment.getApplication().getResources().getDisplayMetrics();
        boolean stream = "stream".equals(keys.get("over"));
        try (ActivityController<? extends Activity> controller = stream ? Robolectric.buildActivity(ConnectingScreenTest.Stream.class) : page()) {
            controller.setup().visible();
            Activity screen = controller.get();
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            Rect hinge = "none".equals(fold) ? null : middle(size);
            boolean half = "half".equals(fold);
            Dialog over = null;
            ModernController controls = null;
            if (stream) {
                // As Game does before it makes its views.
                AppTheme.apply(screen);
                controls = stream(screen, size, half);
            } else {
                fold((UsbDevicesActivity) screen, hinge, half);
                settle();
                if ("tv".equals(parts[1])) TvScreensPreviewTest.leaveTouchMode(screen);
                if ("tv".equals(parts[1])) list((UsbDevicesActivity) screen).row(1).action.requestFocus();
                if ("more".equals(show)) {
                    list((UsbDevicesActivity) screen).row(0).more.performClick();
                    over = org.robolectric.shadows.ShadowDialog.getLatestDialog();
                }
            }
            UsbQuestionSheet question = null;
            UsbQuestionPanel panel = null;
            if (!show.equals("list") && !show.equals("more")) {
                Stage stage = Stage.valueOf(show.toUpperCase(Locale.ROOT));
                String why = stage == Stage.FAILED ? screen.getString(R.string.usb_android_refused) : null;
                if (stream) {
                    panel = new UsbQuestionPanel(screen, WHEEL, PC, yes -> { }, controls::stepAside);
                    panel.open();
                    panel.show(stage, why);
                    settle();
                    crease(panel, hinge, half);
                } else {
                    question = new UsbQuestionSheet(screen, WHEEL, PC, Stage.ASK, yes -> { });
                    question.open();
                    question.show(stage, why);
                    // The window's own word comes first: no crease under Robolectric.
                    settle();
                    crease(question, hinge, half);
                    over = question.sheet();
                }
            }
            File file = new File(directory, parts[0] + ".png");
            settle();
            // They are gone a moment after a page comes up; the picture is taken in that moment.
            withoutScrollBars(screen.getWindow().getDecorView());
            if (over != null) withoutScrollBars(over.getWindow().getDecorView());
            for (int i = 0; i < 2; i++) {
                ScreenShots.capture(screen, over, size.widthPixels, size.heightPixels, file);
                settle();
                if (question == null || !"tv".equals(parts[1])) continue;
                TvScreensPreviewTest.leaveTouchMode(over.getWindow());
                assertTrue(buttons(question).yes.requestFocus());
            }
            ScreenShots.capture(screen, over, size.widthPixels, size.heightPixels, file);
            if (panel != null) {
                // Nothing of a touch control looks out from under the card, and none of it is over the picture's half.
                Rect card = at(ReflectionHelpers.getField(panel, "body"));
                List<Rect> shown = new ArrayList<>();
                controls.collectVisibleBounds(shown);
                assertFalse(shown.isEmpty());
                int down = half ? size.heightPixels / 2 : 0;
                assertTrue(card + " over the picture", card.top >= down);
                for (Rect control : shown) {
                    control.offset(0, down);
                    assertFalse(control + " under " + card, Rect.intersects(control, card));
                }
            }
            try (PrintStream edges = new PrintStream(new File(directory, parts[0] + ".edges.txt"))) {
                if (hinge != null) edge(edges, "crease", hinge, size.density);
                if (!stream) edges(edges, list((UsbDevicesActivity) screen), size.density);
                if (question != null) edges(edges, question, size.density);
                if (panel != null) edges(edges, panel, size.density);
            }
            if (over != null) over.dismiss();
        }
        ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS);
    }

    /** The picture above, the on-screen controller below, as GameModernControlsTouchTest has them on a half-open fold. */
    private static ModernController stream(Activity screen, DisplayMetrics size, boolean half) throws Exception {
        FrameLayout window = new FrameLayout(screen);
        window.setBackgroundColor(0xFF000000);
        int pictureHeight = half ? size.heightPixels / 2 : size.heightPixels;
        ImageView picture = new ImageView(screen);
        try (var in = screen.getAssets().open("demo/wide/2.jpg")) {
            Bitmap still = BitmapFactory.decodeStream(in);
            picture.setImageBitmap(still);
        }
        picture.setScaleType(ImageView.ScaleType.FIT_CENTER);
        window.addView(picture, new FrameLayout.LayoutParams(size.widthPixels, pictureHeight));
        FrameLayout pad = new FrameLayout(screen);
        FrameLayout.LayoutParams at = new FrameLayout.LayoutParams(size.widthPixels, half ? size.heightPixels - pictureHeight : size.heightPixels);
        at.topMargin = half ? pictureHeight : 0;
        window.addView(pad, at);
        screen.setContentView(window, new FrameLayout.LayoutParams(size.widthPixels, size.heightPixels));
        ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
        ModernController.clearLayouts(screen);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.oscOpacity = 90;
        ModernController controls = new ModernController(screen, pad, new HeldInputState.Sink() {
            @Override public void key(int key, boolean down) { }
            @Override public void mouse(int button, boolean down) { }
            @Override public void gamepad(int buttons, short lx, short ly, short rx, short ry, byte lt, byte rt) { }
        }, prefs, "pc/app");
        controls.refreshLayout();
        settle();
        return controls;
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
            UsbQuestionSheet question = new UsbQuestionSheet(screen, WHEEL, PC, Stage.ASK, answers::add);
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

    /** Flat or half open, upright or sideways: no part of the question is nearer to the crease than the clear strip, nor behind it. */
    @Test public void theQuestionStandsOnOneSideOfTheCrease() throws Exception {
        for (String device : new String[] {OPEN, SIDEWAYS}) for (boolean half : new boolean[] {false, true}) for (String lang : new String[] {"en-rUS", "de"}) {
            RuntimeEnvironment.setQualifiers(lang + "-" + String.format(device, "night"));
            try (ActivityController<UsbDevicesActivity> controller = page()) {
                controller.setup().visible();
                DisplayMetrics size = controller.get().getResources().getDisplayMetrics();
                UsbQuestionSheet question = new UsbQuestionSheet(controller.get(), WHEEL, PC, Stage.ASK, yes -> { });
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
                int clear = Math.round(Crease.CLEAR_DP * size.density);
                assertTrue(device + " " + panel, hinge.height() > hinge.width() ? panel.left >= hinge.right + clear : panel.top >= hinge.bottom + clear);
                assertTrue(panel.right <= size.widthPixels && panel.bottom <= size.heightPixels);
                question.sheet().dismiss();
            }
        }
    }

    /** Every row of a list has the same edges, and the actions stand beside the words in all of them or in none. */
    @Test public void theRowsShareTheirEdges() {
        for (String device : new String[] {CLOSED, OPEN, DEVICES.get("cover"), DEVICES.get("flip")}) for (String lang : new String[] {"en-rUS", "de"}) {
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
        crease(screen, hinge, half);
        Object layout = screen.findViewById(android.R.id.content).getTag(R.id.adaptive_layout);
        androidx.core.util.Consumer<WindowLayoutInfo> listener = ReflectionHelpers.getField(layout, "listener");
        listener.accept(info(hinge, half));
    }

    private static void crease(Object owner, Rect hinge, boolean half) {
        Crease crease = ReflectionHelpers.getField(owner, "crease");
        ReflectionHelpers.callInstanceMethod(crease, "accept", ClassParameter.from(WindowLayoutInfo.class, info(hinge, half)));
    }

    private static void edges(PrintStream out, UsbDeviceList list, float density) {
        for (int i = 0; i < list.getChildCount(); i++) {
            UsbDeviceList.Row row = list.row(i);
            edge(out, "row" + i + ".card", at(row), density);
            edge(out, "row" + i + ".icon", at(row.mark), density);
            edge(out, "row" + i + ".name", at(row.name), density);
            edge(out, "row" + i + ".state", at(row.state), density);
            if (row.action != null) edge(out, "row" + i + ".act", at(row.action), density);
            if (row.more != null) edge(out, "row" + i + ".more", at(row.more), density);
        }
    }

    private static void edges(PrintStream out, UsbQuestionSheet question, float density) {
        View sheet = question.sheet().findViewById(com.google.android.material.R.id.design_bottom_sheet);
        edge(out, "card.sheet", at(sheet), density);
        View title = ReflectionHelpers.getField(question.sheet(), "heading");
        Rect words = at(title);
        words.left += title.getPaddingLeft();
        words.top += title.getPaddingTop();
        edge(out, "card.title", words, density);
        parts(out, question, density);
    }

    private static void edges(PrintStream out, UsbQuestionPanel question, float density) {
        ViewGroup body = ReflectionHelpers.getField(question, "body");
        edge(out, "card.sheet", at(body), density);
        edge(out, "card.title", at(((ViewGroup) ((ViewGroup) body.getChildAt(0)).getChildAt(0)).getChildAt(0)), density);
        parts(out, question, density);
    }

    private static void parts(PrintStream out, Object question, float density) {
        edge(out, "card.state", at(UsbCards.card(question).state), density);
        edge(out, "card.text", at(UsbCards.card(question).text), density);
        edge(out, "card.no", at(buttons(question).no), density);
        edge(out, "card.yes", at(buttons(question).yes), density);
    }

    private static void withoutScrollBars(View view) {
        view.setVerticalScrollBarEnabled(false);
        if (!(view instanceof ViewGroup)) return;
        for (int i = 0; i < ((ViewGroup) view).getChildCount(); i++) withoutScrollBars(((ViewGroup) view).getChildAt(i));
    }

    private static Rect at(View view) {
        Rect rect = new Rect(0, 0, view.getWidth(), view.getHeight());
        ((ViewGroup) view.getRootView()).offsetDescendantRectToMyCoords(view, rect);
        // What a view scrolls is inside it and says nothing about where it stands.
        rect.offset(view.getScrollX(), view.getScrollY());
        return rect;
    }

    private static void edge(PrintStream out, String what, Rect at, float density) {
        out.println(String.format(Locale.ROOT, "%s left %.1f right %.1f top %.1f bottom %.1f", what, at.left / density, at.right / density,
                at.top / density, at.bottom / density));
    }

    private static void settle() throws InterruptedException {
        for (int i = 0; i < 10; i++) {
            Thread.sleep(20);
            ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS);
        }
    }
}
