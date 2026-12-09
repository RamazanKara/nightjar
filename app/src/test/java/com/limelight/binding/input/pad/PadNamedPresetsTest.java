package com.limelight.binding.input.pad;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import static org.junit.Assert.*;

/**
 * Tests for {@link PadNamedPresets} and {@link ModernController}'s 4-tier layout precedence
 * (Nightjar #302): CRUD, orientation fallback, key disjointness, per-game/controller bindings,
 * dangling-binding cleanup on delete, and transient runtime preset lifecycle.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class, qualifiers = "w800dp-h360dp-land-xhdpi")
public class PadNamedPresetsTest extends ModernControllerHarness {
    private static final String GAME_OTHER = "pc-1/app-99";
    private static final String[] XBOX = {"usb:045e:0b13", "Xbox Wireless Controller"};

    private static List<String[]> connected(String[]... pads) {
        return new ArrayList<>(Arrays.asList(pads));
    }

    private SharedPreferences store() {
        return RuntimeEnvironment.getApplication().getSharedPreferences(ModernController.PREFS, Context.MODE_PRIVATE);
    }

    private static PadLayout scaledFace(float scale) {
        PadLayout layout = new PadLayout();
        layout.setScale(PadLayout.Control.FACE, scale);
        return layout;
    }

    @Test public void crudRenameDeleteKeyDisjointnessAndDanglingBindingCleanup() {
        SharedPreferences prefsStore = store();
        assertFalse(PadNamedPresets.hasAny(RuntimeEnvironment.getApplication()));
        assertTrue(PadNamedPresets.list(prefsStore).isEmpty());

        PadLayout fpsLand = new PadLayout();
        PadFpsPresets.apply(fpsLand, PadFpsPresets.Preset.FPS_KBM);
        PadLayout fpsPort = scaledFace(0.85f);
        PadNamedPresets.Entry fps = PadNamedPresets.create(prefsStore, "FPS KBM", true, fpsLand, fpsPort);
        assertNotNull(fps);
        assertEquals("FPS KBM", fps.name);
        assertTrue(fps.hasLandscape);
        assertTrue(fps.hasPortrait);

        PadNamedPresets.Entry driving = PadNamedPresets.create(prefsStore, "Driving", true, scaledFace(1.25f));
        assertNotNull(driving);
        assertTrue(PadNamedPresets.hasAny(RuntimeEnvironment.getApplication()));

        // Every stored preset key must be strictly disjoint from PadLayoutKeys.ours() and PadControllerLayouts.
        for (String key : prefsStore.getAll().keySet()) {
            if (PadNamedPresets.isPresetKey(key)) {
                assertFalse("Preset key must not collide with PadLayoutKeys.ours: " + key, PadLayoutKeys.ours(key));
                assertFalse("Preset key must not collide with PadControllerLayouts.ROOT: " + key,
                        key.startsWith(PadControllerLayouts.ROOT));
                assertFalse("Preset key must not collide with PadControllerLayouts.NAME: " + key,
                        key.startsWith(PadControllerLayouts.NAME));
            }
        }

        // Bind both presets to games + controller.
        assertTrue(PadNamedPresets.bindToGame(prefsStore, GAME, fps.id));
        assertTrue(PadNamedPresets.bindToGame(prefsStore, GAME_OTHER, driving.id));
        assertTrue(PadNamedPresets.bindToGameController(prefsStore, GAME, XBOX[0], fps.id));
        assertEquals(fps.id, PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertEquals(fps.id, PadNamedPresets.boundPresetForGameController(prefsStore, GAME, XBOX[0]));

        // Rename preserves id, layouts, and bindings.
        assertTrue(PadNamedPresets.rename(prefsStore, fps.id, "Tactical Shooter"));
        assertEquals("Tactical Shooter", PadNamedPresets.meta(prefsStore, fps.id).name);
        assertEquals(fps.id, PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertNotNull(PadNamedPresets.readLayout(prefsStore, fps.id, true).customButton("fire"));

        List<PadNamedPresets.Entry> list = PadNamedPresets.list(prefsStore);
        assertEquals(2, list.size());
        assertEquals("Driving", list.get(0).name);
        assertEquals("Tactical Shooter", list.get(1).name);

        // Delete removes meta/layouts AND cleans up dangling bindings for the deleted preset only.
        assertTrue(PadNamedPresets.delete(prefsStore, fps.id));
        assertFalse(PadNamedPresets.exists(prefsStore, fps.id));
        assertNull(PadNamedPresets.read(prefsStore, fps.id, true));
        assertNull(PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertNull(PadNamedPresets.boundPresetForGameController(prefsStore, GAME, XBOX[0]));
        assertFalse(prefsStore.contains(PadNamedPresets.gamePresetKey(GAME)));
        assertFalse(prefsStore.contains(PadNamedPresets.padGamePresetKey(GAME, XBOX[0])));

        // Other preset and its game binding stay completely intact.
        assertTrue(PadNamedPresets.exists(prefsStore, driving.id));
        assertEquals(driving.id, PadNamedPresets.boundPresetForGame(prefsStore, GAME_OTHER));
    }

    @Test public void orientationFallbackAndIndependentOrientationStorage() {
        SharedPreferences prefsStore = store();
        PadNamedPresets.Entry entry = PadNamedPresets.create(prefsStore, "PortraitFallback", true, scaledFace(1.3f));
        assertNotNull(entry);
        assertTrue(entry.hasLandscape);
        assertFalse(entry.hasPortrait);

        // Reading portrait gracefully falls back to landscape when only landscape was saved.
        assertEquals(1.3f, PadNamedPresets.readLayout(prefsStore, entry.id, true).spec(PadLayout.Control.FACE).scale(), 1e-3);
        assertEquals(1.3f, PadNamedPresets.readLayout(prefsStore, entry.id, false).spec(PadLayout.Control.FACE).scale(), 1e-3);

        // Saving portrait separately keeps landscape untouched and serves portrait natively.
        PadNamedPresets.Entry updated = PadNamedPresets.save(prefsStore, entry.id, null, false, scaledFace(0.75f));
        assertTrue(updated.hasLandscape);
        assertTrue(updated.hasPortrait);
        assertEquals(1.3f, PadNamedPresets.readLayout(prefsStore, entry.id, true).spec(PadLayout.Control.FACE).scale(), 1e-3);
        assertEquals(0.75f, PadNamedPresets.readLayout(prefsStore, entry.id, false).spec(PadLayout.Control.FACE).scale(), 1e-3);
    }

    @Test public void fourTierLoadPrecedenceAndTransientLifecycle() {
        SharedPreferences prefsStore = store();
        // Tier 4: Shared all-games layout -> FACE scale 0.80.
        ModernController setup = controller(GAME);
        setup.save(scaledFace(0.80f), false);

        // Create two named presets: "Shooter" (1.10) for Tier 3, "Driving" (1.50) for Tier 1.
        PadNamedPresets.Entry shooter = PadNamedPresets.create(prefsStore, "Shooter", true, scaledFace(1.10f));
        PadNamedPresets.Entry driving = PadNamedPresets.create(prefsStore, "Driving", true, scaledFace(1.50f));
        assertNotNull(shooter);
        assertNotNull(driving);
        setup.destroy();

        // Tier 4 active when no preset bound and no controller connected.
        ModernController mc = controller(GAME);
        assertEquals(0.80f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        assertNull(mc.activePresetId());

        // Tier 3: Bind "Shooter" to this game -> beats Tier 4 shared layout.
        assertTrue(mc.bindPresetForThisGame(shooter.id));
        mc.refreshLayout();
        assertEquals(1.10f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        assertEquals(shooter.id, mc.activePresetId());
        assertEquals("Shooter", mc.activePresetName());
        assertFalse(mc.hasTransientPreset());

        // Tier 2: Save a physical Xbox controller layout (1.30) and connect it -> beats Tier 3.
        mc.setControllers(connected(XBOX));
        mc.save(scaledFace(1.30f), false, XBOX[0]);
        assertEquals(1.30f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        assertNull(mc.activePresetId());

        // Tier 1: Transient runtime preset switch to "Driving" (1.50) -> beats Tier 2 controller layout.
        assertTrue(mc.switchToPreset(driving.id, true));
        assertEquals(1.50f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        assertTrue(mc.hasTransientPreset());
        assertEquals(driving.id, mc.activePresetId());
        assertEquals("Driving", mc.activePresetName());

        // Second switchToPreset with toggleBack=true restores Tier 2 cleanly.
        assertTrue(mc.switchToPreset(driving.id, true));
        assertFalse(mc.hasTransientPreset());
        assertEquals(1.30f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);

        // Non-toggle switch followed by clearTransientPreset restores Tier 2.
        assertTrue(mc.switchToPreset(driving.id, false));
        assertEquals(1.50f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        mc.clearTransientPreset();
        assertFalse(mc.hasTransientPreset());
        assertEquals(1.30f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);

        // Transient override must NEVER persist across session end / destroy().
        assertTrue(mc.switchToPreset(driving.id, false));
        assertTrue(mc.hasTransientPreset());
        mc.destroy();

        ModernController nextSession = controller(GAME);
        assertFalse(nextSession.hasTransientPreset());
        assertEquals(shooter.id, nextSession.activePresetId());
        assertEquals(1.10f, nextSession.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        nextSession.destroy();
    }

    @Test public void controllerPerGameNamedPresetAndDeleteFallback() {
        SharedPreferences prefsStore = store();
        ModernController setup = controller(GAME);
        setup.save(scaledFace(0.85f), false);
        setup.destroy();

        PadNamedPresets.Entry padPreset = PadNamedPresets.create(prefsStore, "Handheld Combo", true, scaledFace(1.35f));
        assertNotNull(padPreset);
        assertTrue(PadNamedPresets.bindToGameController(prefsStore, GAME, XBOX[0], padPreset.id));
        assertTrue(ModernController.controllerBringsLayout(RuntimeEnvironment.getApplication(), connected(XBOX), GAME));

        ModernController mc = controller(GAME);
        mc.setControllers(connected(XBOX));
        assertEquals(1.35f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        assertEquals(padPreset.id, mc.activePresetId());

        // Deleting the bound preset cleans up the binding and falls back cleanly to shared layout on reload.
        assertTrue(PadNamedPresets.delete(prefsStore, padPreset.id));
        assertFalse(ModernController.controllerBringsLayout(RuntimeEnvironment.getApplication(), connected(XBOX), GAME));
        mc.refreshLayout();
        assertEquals(0.85f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        assertNull(mc.activePresetId());
        mc.destroy();
    }

    private PadEditor findEditor() {
        for (int i = 0; i < frame.getChildCount(); i++) {
            android.view.View child = frame.getChildAt(i);
            if (child instanceof PadEditor) return (PadEditor) child;
        }
        fail("Expected active PadEditor in frame");
        return null;
    }

    @Test public void editorGamePresetBindingIsDeferredUntilDoneAndSurvivesDoneOrCancel() {
        SharedPreferences prefsStore = store();
        PadNamedPresets.Entry racing = PadNamedPresets.create(prefsStore, "Racing", true, scaledFace(1.40f));
        assertNotNull(racing);

        // Seed distinct shared all-games layout and per-game layout so we can detect unintended overwrites.
        ModernController mc = controller(GAME);
        mc.save(scaledFace(0.85f), false);
        mc.save(scaledFace(1.05f), true);
        assertEquals(1.05f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);

        // 1. Bind in editor, then Cancel -> SharedPreferences and old per-game layout stay untouched.
        mc.startEditing();
        PadEditor ed1 = findEditor();
        ed1.toggleGamePresetBinding(racing.id);
        assertEquals(racing.id, ed1.boundGamePresetId());
        assertNull("Binding must not touch SharedPreferences before Done",
                PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertTrue(ed1.hasUnsavedChanges());
        mc.finishEditing(false);
        assertNull(PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertEquals(1.05f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);

        // 2. Bind in editor, then tap Done -> persists gamepreset without clobbering shared all-games layout.
        mc.startEditing();
        findEditor().toggleGamePresetBinding(racing.id);
        mc.finishEditing(true);
        assertEquals(racing.id, PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertEquals(1.40f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        ModernController otherGame = controller(GAME_OTHER);
        assertEquals("Shared all-games layout must stay intact",
                0.85f, otherGame.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        otherGame.destroy();

        // 3. Re-open editor on bound game, toggle auto-hide Desktop only, tap Done -> binding stays intact.
        mc.startEditing();
        findEditor().setAutoHideDesktop(true);
        mc.finishEditing(true);
        assertEquals(racing.id, PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertTrue(mc.isAutoHideDesktop());

        // 4. Unbind in editor without editing layout, tap Done -> removes binding and restores shared layout.
        mc.startEditing();
        PadEditor ed4 = findEditor();
        ed4.toggleGamePresetBinding(racing.id);
        assertNull(ed4.boundGamePresetId());
        mc.finishEditing(true);
        assertNull(PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertEquals(0.85f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        mc.destroy();
    }

    @Test public void forgetControllerLayoutAndSaveUncheckedRemovePadGamePresetBinding() {
        SharedPreferences prefsStore = store();
        PadNamedPresets.Entry padPreset = PadNamedPresets.create(prefsStore, "Pad Preset", true, scaledFace(1.35f));
        assertNotNull(padPreset);

        ModernController mc = controller(GAME);
        mc.save(scaledFace(0.85f), false);
        assertTrue(PadNamedPresets.bindToGameController(prefsStore, GAME, XBOX[0], padPreset.id));
        mc.setControllers(connected(XBOX));
        assertEquals(padPreset.id, mc.activePresetId());

        // Forget controller layout clears padgamepreset and falls back to shared layout.
        mc.startEditing();
        mc.forgetControllerLayout();
        assertNull(PadNamedPresets.boundPresetForGameController(prefsStore, GAME, XBOX[0]));
        assertEquals(0.85f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);

        // Re-bind and uncheck "Only with <controller>" on Done -> also clears padgamepreset.
        assertTrue(PadNamedPresets.bindToGameController(prefsStore, GAME, XBOX[0], padPreset.id));
        mc.refreshLayout();
        assertEquals(padPreset.id, mc.activePresetId());
        mc.startEditing();
        PadEditor ed = findEditor();
        ed.setForController(false);
        ed.setPerGame(false);
        mc.finishEditing(true);
        assertNull(PadNamedPresets.boundPresetForGameController(prefsStore, GAME, XBOX[0]));
        mc.destroy();
    }
}
