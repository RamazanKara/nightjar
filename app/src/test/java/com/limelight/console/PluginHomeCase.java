/** Home and a game's page in every look and size, half open or flat, with a pad's keys: what the tests of the looks share. */
package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.robolectric.Shadows.shadowOf;

import android.app.Activity;
import android.content.Context;
import android.graphics.Rect;
import android.os.Looper;
import android.view.View;
import android.view.ViewGroup;

import androidx.core.util.Consumer;
import androidx.window.layout.FoldingFeature;
import androidx.window.layout.WindowLayoutInfo;

import com.limelight.R;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.GlassHost;
import com.limelight.ui.PluginSession;

import org.json.JSONObject;
import org.junit.After;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

abstract class PluginHomeCase extends HomeShellCase {
    static final String[] LOOKS = {"almanac", "high-score", "ledger", "panorama", "showcase"};

    /** The JVM has no resource tables made at run time: a look keeps Nightjar's colours here, and its own layout. */
    @Implements(className = "com.limelight.ui.PluginContext$Loader", isInAndroidSdk = false)
    public static final class NoTable {
        @Implementation protected static void install(Context context, JSONObject look, boolean controls) { }
    }

    @After public void ownLook() {
        PluginSession.choose(context, "own", "", "");
    }

    static void press(Activity home, int key) {
        // What no page takes for itself is the window's focus search, which has no window here.
        if (!home.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, key))) {
            int way = key == android.view.KeyEvent.KEYCODE_DPAD_DOWN ? View.FOCUS_DOWN : key == android.view.KeyEvent.KEYCODE_DPAD_UP ? View.FOCUS_UP
                    : key == android.view.KeyEvent.KEYCODE_DPAD_LEFT ? View.FOCUS_LEFT : View.FOCUS_RIGHT;
            View next = root(home).findFocus().focusSearch(way);
            if (next != null) next.requestFocus(way);
        }
        home.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_UP, key));
        lay(home);
    }

    static boolean isIn(View parent, View view) {
        for (View at = view; at != null; at = at.getParent() instanceof View ? (View) at.getParent() : null) if (at == parent) return true;
        return false;
    }

    @SuppressWarnings("unchecked")
    ActivityController<HomeShellTest.Home> open(String look, String size) throws Exception {
        return (ActivityController<HomeShellTest.Home>) open(look, size, HomeShellTest.Home.class);
    }

    ActivityController<? extends HomeShellTest.Home> open(String look, String size, Class<? extends HomeShellTest.Home> page) throws Exception {
        // New qualifiers begin with letters of the usual size.
        float letters = RuntimeEnvironment.getFontScale();
        RuntimeEnvironment.setQualifiers(size + "-420dpi");
        RuntimeEnvironment.setFontScale(letters);
        boolean own = "own".equals(look);
        PluginSession.choose(context, own ? "own" : "use", own ? "" : look, "");
        assertEquals(own ? "" : look, PluginSession.id());
        ActivityController<? extends HomeShellTest.Home> controller = org.robolectric.Robolectric.buildActivity(page).setup().visible();
        ComputerDetails pc = NativeApiFixtures.nativeHost("tower", "Tower", true);
        showHosts(controller.get(), 14, pc);
        // Home places its list again when the games are there.
        ReflectionHelpers.<HomeChrome>getField(controller.get(), "chrome").onContent();
        lay(controller.get());
        return controller;
    }

    static View root(Activity home) {
        return home.getWindow().getDecorView();
    }

    static void lay(Activity home) {
        android.content.res.Configuration size = home.getResources().getConfiguration();
        float density = home.getResources().getDisplayMetrics().density;
        int width = Math.round(size.screenWidthDp * density), height = Math.round(size.screenHeightDp * density);
        for (int i = 0; i < 3; i++) {
            root(home).measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
            root(home).layout(0, 0, width, height);
            shadowOf(Looper.getMainLooper()).idle();
        }
    }

    static void fold(Activity home, Rect hinge, boolean book) {
        Object layout = home.findViewById(android.R.id.content).getTag(R.id.adaptive_layout);
        Consumer<WindowLayoutInfo> listener = ReflectionHelpers.getField(layout, "listener");
        listener.accept(new WindowLayoutInfo(hinge == null ? Collections.emptyList() : Collections.singletonList(new FoldingFeature() {
            @Override public Rect getBounds() { return new Rect(hinge); }
            @Override public boolean isSeparating() { return true; }
            @Override public State getState() { return State.HALF_OPENED; }
            @Override public Orientation getOrientation() { return book ? Orientation.VERTICAL : Orientation.HORIZONTAL; }
            @Override public OcclusionType getOcclusionType() { return OcclusionType.NONE; }
        })));
        lay(home);
        assertEquals(hinge == null, ((GlassHost) home.findViewById(R.id.glass_host)).hinge() == null);
    }

    /** The stage Home shows now, in its own half or over the games. */
    static View stage(Activity home) {
        for (View play : all(root(home), R.id.hero_play)) if (play.isShown()) {
            View at = play;
            while (!(at instanceof GameStage)) at = (View) at.getParent();
            return at;
        }
        throw new AssertionError("no stage");
    }

    static List<View> shown(Activity home, List<View> views) {
        List<View> shown = new ArrayList<>();
        for (View view : views) if (view.isShown() && view.getGlobalVisibleRect(new Rect())) shown.add(view);
        return shown;
    }

    static List<View> all(View in, int id) {
        List<View> found = new ArrayList<>();
        if (in.getId() == id) found.add(in);
        if (in instanceof ViewGroup) for (int i = 0; i < ((ViewGroup) in).getChildCount(); i++) found.addAll(all(((ViewGroup) in).getChildAt(i), id));
        return found;
    }

    static Rect bounds(Activity home, View view) {
        Rect at = new Rect(0, 0, view.getWidth(), view.getHeight());
        ((ViewGroup) root(home)).offsetDescendantRectToMyCoords(view, at);
        return at;
    }
}
