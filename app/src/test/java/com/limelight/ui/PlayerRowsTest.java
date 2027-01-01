package com.limelight.ui;

import static com.limelight.ui.ControlCenterTest.forgetDevice;
import static com.limelight.ui.ControlCenterTest.layOut;
import static com.limelight.ui.ControlCenterTest.open;
import static com.limelight.ui.ControlCenterTest.quietDevice;
import static com.limelight.ui.ControlCenterTest.settle;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.os.Looper;
import android.util.DisplayMetrics;

import com.google.android.material.button.MaterialButton;
import com.limelight.binding.input.PlayerSource;
import com.limelight.nvstream.http.NvApp;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.io.File;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/** Who is Player 1, on the Control Center's Controller page: what a press and a resting focus do. */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, qualifiers = ControlCenterTest.HANDHELD)
public class PlayerRowsTest {
    /** Controllers that only note what they are asked. */
    private static final class Couch implements PlayerSource {
        final List<Integer> order = new ArrayList<>();
        final List<String> asked = new ArrayList<>();
        private static final String[] NAMES = {"DualSense Wireless Controller", "Xbox Wireless Controller", "Pro Controller"};

        Couch(Integer... ids) { order.addAll(Arrays.asList(ids)); }

        @Override public List<Row> rows() {
            List<Row> rows = new ArrayList<>();
            if (order.size() < 2) return rows;
            for (int i = 0; i < order.size(); i++) {
                rows.add(new Row(order.get(i), i, NAMES[order.get(i) - 1], i == 0 ? 1 : i - 1));
            }
            return rows;
        }

        @Override public void change(int id) {
            int from = order.indexOf(id), to = from == 0 ? 1 : from - 1;
            java.util.Collections.swap(order, from, to);
            asked.add("change " + id);
        }

        @Override public void hello(int id) { asked.add("hello " + id); }
    }

    @Before public void before() { quietDevice(); }

    @After public void after() { forgetDevice(); }

    private static StreamMenu show(Activity activity, Couch couch) throws Exception {
        StreamMenu.Options state = ControlCenterTest.everything(NvApp.Role.STREAM);
        state.players = couch;
        StreamMenu menu = open(activity, state, new ArrayList<>(), new StreamMenu.Session());
        menu.select(ControlCenterModel.CONTROLLER);
        layOut(activity, menu);
        return menu;
    }

    private static MaterialButton line(StreamMenu menu, String title) {
        ArrayList<android.view.View> found = new ArrayList<>();
        menu.sheet().getWindow().getDecorView().findViewsWithText(found, title, android.view.View.FIND_VIEWS_WITH_TEXT);
        for (android.view.View view : found) if (view instanceof MaterialButton) return (MaterialButton) view;
        return null;
    }

    @Test public void aPressChangesPlacesAndTheLineSaysSoBefore() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Couch couch = new Couch(1, 2, 3);
            StreamMenu menu = show(controller.get(), couch);
            MaterialButton second = line(menu, "Player 2: Xbox Wireless Controller");
            assertTrue(second.getText().toString(), second.getText().toString().contains("Make Player 1"));
            assertTrue(line(menu, "Player 1: DualSense").getText().toString().contains("Swap with Player 2"));
            second.performClick();
            settle();
            assertEquals(Arrays.asList("change 2", "hello 2"), couch.asked);
            assertTrue(line(menu, "Player 1: Xbox Wireless Controller") != null);
            assertTrue(line(menu, "Player 2: DualSense Wireless Controller") != null);
            menu.sheet().dismiss();
        }
    }

    @Test public void onlyAFocusThatRestsSaysHello() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Couch couch = new Couch(1, 2, 3);
            StreamMenu menu = show(controller.get(), couch);
            for (String title : new String[] {"Player 1:", "Player 2:", "Player 3:"}) {
                line(menu, title).requestFocusFromTouch();
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100));
            }
            assertEquals("the focus ran past", new ArrayList<String>(), couch.asked);
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(900));
            assertEquals(Arrays.asList("hello 3"), couch.asked);
            menu.sheet().dismiss();
        }
    }

    @Test public void oneControllerHasNoList() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            StreamMenu menu = show(controller.get(), new Couch(1));
            assertNull(line(menu, "Player 1:"));
            menu.sheet().dismiss();
        }
    }

    private void picture(String name) throws Exception {
        File directory = ScreenShots.directory("players");
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = show(activity, new Couch(1, 2, 3));
            line(menu, "Player 2:").requestFocusFromTouch();
            settle();
            DisplayMetrics size = activity.getResources().getDisplayMetrics();
            ScreenShots.capture(activity, menu.sheet(), size.widthPixels, size.heightPixels,
                    new File(directory, "android-center-" + name + ".png"));
            menu.sheet().dismiss();
        }
    }

    @Test @Config(qualifiers = ControlCenterTest.PHONE_UPRIGHT) public void picturePhone() throws Exception { picture("phone"); }

    @Test @Config(qualifiers = "w852dp-h393dp-land-xxhdpi") public void picturePhoneOnItsSide() throws Exception { picture("phone-side"); }

    @Test @Config(qualifiers = "w786dp-h884dp-port-xhdpi") public void pictureOpenedFold() throws Exception { picture("fold-open"); }

    @Test @Config(qualifiers = ControlCenterTest.TELEVISION) public void pictureTelevision() throws Exception { picture("tv"); }
}
