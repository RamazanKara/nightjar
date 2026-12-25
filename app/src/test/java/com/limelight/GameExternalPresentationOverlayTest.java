/**
 * Tests hosting the performance overlay inside {@link com.limelight.ui.StreamPresentation}
 * when Video output renders on an external HDMI display (nightjar#265).
 */
package com.limelight;

import android.app.Application;
import android.content.Context;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.hardware.display.DisplayManager;
import android.preference.PreferenceManager;
import android.view.Display;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.TextView;

import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.AppTheme;
import com.limelight.ui.GlassPanelDrawable;
import com.limelight.ui.OverlayPlacement;
import com.limelight.ui.StreamPresentation;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDisplayManager;
import org.robolectric.util.ReflectionHelpers;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameExternalPresentationOverlayTest {
    @After
    public void tearDown() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
    }

    private static Display addExternalDisplay(String qualifiers) {
        int id = ShadowDisplayManager.addDisplay(qualifiers);
        DisplayManager dm = (DisplayManager) RuntimeEnvironment.getApplication().getSystemService(Context.DISPLAY_SERVICE);
        Display display = dm.getDisplay(id);
        assertNotNull("external display created", display);
        return display;
    }

    private static Game gameWithExternalPresentation(Display display) {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.setTheme(R.style.StreamTheme);
        game.setContentView(R.layout.activity_game);
        game.streamView = game.findViewById(R.id.surfaceView);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.enablePerfOverlay = true;
        prefs.overlayOpacity = 50;
        game.prefConfig = prefs;
        game.app = new NvApp("Game", 73, false);
        game.externalPresentation = new StreamPresentation(game, display, false);
        game.renderView = game.externalPresentation.videoView();
        game.overlayCorner = OverlayPlacement.Corner.TOP_RIGHT;
        game.overlays.bindPerformanceOverlay();
        game.performanceOverlayScroll.setVisibility(android.view.View.VISIBLE);
        return game;
    }

    private static String manyLines() {
        StringBuilder text = new StringBuilder("Line 0");
        for (int i = 1; i < 120; i++) text.append("\nLine ").append(i);
        return text.toString();
    }

    @Test
    public void externalPresentationHostsOverlayWithPassiveFrameRateNoScrollAndMicroOpacity() {
        Display tv = addExternalDisplay("w1920dp-h1080dp-land-mdpi");
        Game game = gameWithExternalPresentation(tv);
        Shadows.shadowOf(game.getPackageManager()).setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, true);
        Shadows.shadowOf(game.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, false);

        View localScroll = game.findViewById(R.id.performanceOverlayScroll);
        View extScroll = game.externalPresentation.performanceOverlayScroll();
        TextView extView = game.externalPresentation.performanceOverlayView();
        TextView extCol2 = extScroll.findViewById(R.id.performanceOverlayColumn2);
        FrameLayout extRoot = game.externalPresentation.overlayContainer();

        assertSame("overlay scroll binds to StreamPresentation", extScroll, game.performanceOverlayScroll);
        assertSame("overlay text binds to StreamPresentation", extView, game.performanceOverlayView);
        assertEquals("local tablet overlay stays hidden", View.GONE, localScroll.getVisibility());
        assertTrue("long statistics stay inside the rounded panel (nightjar#238)", extScroll.getClipToOutline());
        assertEquals("presentation overlay uses external display density (1.0 mdpi)",
                1.0f, extScroll.getResources().getDisplayMetrics().density, 0.01f);

        // API 35+: passive 1 Hz HUD views on the external presentation must not cast 30/60 Hz votes.
        assertEquals(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE, extScroll.getRequestedFrameRate(), 0f);
        assertEquals(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE, extView.getRequestedFrameRate(), 0f);
        assertEquals(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE, ((View) extView.getParent()).getRequestedFrameRate(), 0f);
        assertEquals(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE, extCol2.getRequestedFrameRate(), 0f);

        // External presentation disables scrolling even on a touchscreen host, so Debug fits on TV via 2 columns.
        extRoot.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
        extRoot.layout(0, 0, 1920, 1080);
        ReflectionHelpers.setField(game.overlays, "debugPerformanceText", manyLines());
        ReflectionHelpers.callInstanceMethod(game.overlays, "setPerformanceOverlayMode",
                ReflectionHelpers.ClassParameter.from(String.class, PerformanceOverlay.MODE_DEBUG));
        assertEquals("Debug overlay fits across two columns on non-touch HDMI display", View.VISIBLE, extCol2.getVisibility());

        // nightjar#271 Micro mode and opacity scaling still apply cleanly on the external presentation's GlassPanelDrawable.
        ReflectionHelpers.setField(game.overlays, "microPerformanceText", "● 60 · 5ms · 0%");
        ReflectionHelpers.callInstanceMethod(game.overlays, "setPerformanceOverlayMode",
                ReflectionHelpers.ClassParameter.from(String.class, PerformanceOverlay.MODE_MICRO));
        assertNull("with a font feature Android shapes the whole text anew in every pass (nightjar#7)", extView.getFontFeatureSettings());
        assertNull(extCol2.getFontFeatureSettings());
        assertEquals("● 60 · 5ms · 0%", extView.getText().toString());
        assertTrue(extScroll.getBackground() instanceof GlassPanelDrawable);
        int alphaAt50 = Color.alpha(ReflectionHelpers.<Integer>callInstanceMethod(extScroll.getBackground(), "fillColor"));
        assertEquals(PerformanceOverlay.textAlpha(50, false), extView.getAlpha(), 0.001f);
        game.overlays.setPerformanceOverlayOpacity(100);
        int alphaAt100 = Color.alpha(ReflectionHelpers.<Integer>callInstanceMethod(extScroll.getBackground(), "fillColor"));
        assertEquals("the panel is as opaque as the slider says", 128, alphaAt50);
        assertEquals("at 100% nothing shines through", 0xFF, alphaAt100);
        assertEquals(1f, extView.getAlpha(), 0.001f);

        // High Contrast remains solid on the external presentation too.
        PreferenceManager.getDefaultSharedPreferences(game).edit().putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        game.overlays.bindPerformanceOverlay();
        game.overlays.setPerformanceOverlayOpacity(20);
        assertEquals(0xFF, Color.alpha(ReflectionHelpers.<Integer>callInstanceMethod(extScroll.getBackground(), "fillColor")));
        assertEquals(1f, extView.getAlpha(), 0.001f);
    }

    @Test
    public void teardownExternalOverlayHidesPresentationOverlayAndDetachesListeners() {
        Display tv = addExternalDisplay("w1920dp-h1080dp-land-mdpi");
        Game game = gameWithExternalPresentation(tv);
        View extScroll = game.externalPresentation.performanceOverlayScroll();
        extScroll.setVisibility(View.VISIBLE);
        assertNotNull("placement listener attached", ReflectionHelpers.getField(game.overlays, "detachOverlayPlacement"));

        game.overlays.teardownExternalOverlay();

        assertEquals("external overlay hidden on HDMI disconnect", View.GONE, extScroll.getVisibility());
        assertNull("placement detach handle cleared", ReflectionHelpers.getField(game.overlays, "detachOverlayPlacement"));
        assertSame("activity reference rebound off dismissed presentation",
                game.findViewById(R.id.performanceOverlayScroll), game.performanceOverlayScroll);
        assertSame(game.findViewById(R.id.performanceOverlay), game.performanceOverlayView);
        assertEquals(View.GONE, game.performanceOverlayScroll.getVisibility());
    }
}
