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

    @Test public void overwriteRecordsBoundedVersionHistoryAndRestoreIsUndoable() {
        SharedPreferences prefsStore = store();
        PadNamedPresets.Entry created = PadNamedPresets.create(prefsStore, "Flight Sim", true, scaledFace(0.90f));
        assertNotNull(created);
        assertNotNull(PadNamedPresets.findByName(prefsStore, "flight sim"));
        assertTrue(PadNamedPresets.listVersions(prefsStore, created.id).isEmpty());

        // Overwrite a non-existent preset returns null.
        assertNull(PadNamedPresets.overwrite(prefsStore, "does-not-exist", true, scaledFace(1.0f)));

        // Overwriting with an identical layout does not create a redundant history entry.
        assertNotNull(PadNamedPresets.overwrite(prefsStore, created.id, true, scaledFace(0.90f)));
        assertTrue(PadNamedPresets.listVersions(prefsStore, created.id).isEmpty());

        // Overwrite 6 distinct times -> history stays capped at MAX_HISTORY_VERSIONS (5), newest first.
        float[] scales = {1.00f, 1.10f, 1.20f, 1.30f, 1.40f, 1.50f};
        for (float s : scales) {
            assertNotNull(PadNamedPresets.overwrite(prefsStore, created.id, true, scaledFace(s)));
        }
        assertEquals(1.50f, PadNamedPresets.readLayout(prefsStore, created.id, true).spec(PadLayout.Control.FACE).scale(), 1e-3);
        List<PadNamedPresets.Version> versions = PadNamedPresets.listVersions(prefsStore, created.id);
        assertEquals(PadNamedPresets.MAX_HISTORY_VERSIONS, versions.size());
        assertEquals(1.40f, PadLayout.parse(versions.get(0).serialized).spec(PadLayout.Control.FACE).scale(), 1e-3);
        assertEquals(1.00f, PadLayout.parse(versions.get(4).serialized).spec(PadLayout.Control.FACE).scale(), 1e-3);

        // Restoring version 0 (1.40) makes 1.40 active and pushes 1.50 onto version 0 so it can be undone again.
        PadNamedPresets.Version restored = PadNamedPresets.restoreVersion(prefsStore, created.id, 0);
        assertNotNull(restored);
        assertEquals(1.40f, PadNamedPresets.readLayout(prefsStore, created.id, true).spec(PadLayout.Control.FACE).scale(), 1e-3);
        List<PadNamedPresets.Version> afterRestore = PadNamedPresets.listVersions(prefsStore, created.id);
        assertEquals(1.50f, PadLayout.parse(afterRestore.get(0).serialized).spec(PadLayout.Control.FACE).scale(), 1e-3);

        // Restoring version 0 a second time toggles cleanly back to 1.50.
        assertNotNull(PadNamedPresets.restoreVersion(prefsStore, created.id, 0));
        assertEquals(1.50f, PadNamedPresets.readLayout(prefsStore, created.id, true).spec(PadLayout.Control.FACE).scale(), 1e-3);

        // Every version key must stay disjoint from PadLayoutKeys.ours().
        for (String key : prefsStore.getAll().keySet()) {
            if (PadNamedPresets.isPresetKey(key)) {
                assertFalse("Preset history key must not collide with PadLayoutKeys.ours: " + key,
                        PadLayoutKeys.ours(key));
            }
        }
    }

    @Test public void deleteUndoRestoresPresetHistoryAndNonConflictingBindings() {
        SharedPreferences prefsStore = store();
        PadNamedPresets.Entry sim = PadNamedPresets.create(prefsStore, "War Thunder", true, scaledFace(1.10f), scaledFace(0.85f));
        assertNotNull(sim);
        assertNotNull(PadNamedPresets.overwrite(prefsStore, sim.id, true, scaledFace(1.30f)));
        assertTrue(PadNamedPresets.bindToGame(prefsStore, GAME, sim.id));
        assertTrue(PadNamedPresets.bindToGame(prefsStore, GAME_OTHER, sim.id));
        assertTrue(PadNamedPresets.bindToGameController(prefsStore, GAME, XBOX[0], sim.id));

        assertTrue(PadNamedPresets.delete(prefsStore, sim.id));
        assertFalse(PadNamedPresets.exists(prefsStore, sim.id));
        PadNamedPresets.DeletedEntry trash = PadNamedPresets.lastDeleted(prefsStore);
        assertNotNull(trash);
        assertEquals("War Thunder", trash.name);

        // Bind GAME_OTHER to a different preset before undoing -> undo must NOT clobber GAME_OTHER's new binding.
        PadNamedPresets.Entry other = PadNamedPresets.create(prefsStore, "Other", true, scaledFace(1.25f));
        assertTrue(PadNamedPresets.bindToGame(prefsStore, GAME_OTHER, other.id));

        PadNamedPresets.Entry restored = PadNamedPresets.restoreLastDeleted(prefsStore);
        assertNotNull(restored);
        assertEquals(sim.id, restored.id);
        assertEquals("War Thunder", restored.name);
        assertEquals(1.30f, PadNamedPresets.readLayout(prefsStore, restored.id, true).spec(PadLayout.Control.FACE).scale(), 1e-3);
        assertEquals(0.85f, PadNamedPresets.readLayout(prefsStore, restored.id, false).spec(PadLayout.Control.FACE).scale(), 1e-3);
        assertEquals(1, PadNamedPresets.listVersions(prefsStore, restored.id).size());
        assertEquals(restored.id, PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertEquals(restored.id, PadNamedPresets.boundPresetForGameController(prefsStore, GAME, XBOX[0]));
        assertEquals("Existing binding must not be overwritten on undo",
                other.id, PadNamedPresets.boundPresetForGame(prefsStore, GAME_OTHER));
        assertNull("Trash is cleared after undo", PadNamedPresets.lastDeleted(prefsStore));
    }

    @Test public void editorOverwritingBoundPresetKeepsGameBindingSynchronized() {
        SharedPreferences prefsStore = store();
        PadNamedPresets.Entry racing = PadNamedPresets.create(prefsStore, "Racing", true, scaledFace(1.20f));
        assertNotNull(racing);
        ModernController mc = controller(GAME);
        mc.bindPresetForThisGame(racing.id);
        mc.refreshLayout();

        mc.startEditing();
        PadEditor ed = findEditor();
        assertEquals(racing.id, ed.boundGamePresetId());
        // Modify draft so it diverges from the original snapshot, then overwrite the bound preset.
        ed.draft().setScale(PadLayout.Control.FACE, 1.45f);
        assertNotNull(PadNamedPresets.overwrite(prefsStore, racing.id, true, ed.draft()));
        ed.onPresetOverwritten(racing.id);
        assertEquals(racing.id, ed.boundGamePresetId());
        mc.finishEditing(true);
        assertEquals(racing.id, PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertEquals(1.45f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        mc.destroy();
    }

    @Test public void layoutWithFortyCustomGamepadButtonsGrowsSlotsAndDispatchesCleanly() {
        PadLayout layout = new PadLayout();
        for (int i = 0; i < 40; i++) {
            layout.addCustomButton(PadCustomButton.gamepad(
                    "g" + i, PadCustomButton.GamepadInput.A, "A" + i, 0.2f + (i % 10) * 0.06f, 0.2f + (i / 10) * 0.15f));
        }
        ModernController mc = controller(GAME);
        mc.save(layout, false);
        assertEquals(40, mc.layout().customButtons().size());
        mc.destroy();
    }

    @Test public void deleteUndoDoesNotHideNewerExplicitGameOrControllerLayout() {
        SharedPreferences prefsStore = store();
        PadNamedPresets.Entry sim = PadNamedPresets.create(prefsStore, "Sim", true, scaledFace(1.25f));
        assertNotNull(sim);
        assertTrue(PadNamedPresets.bindToGame(prefsStore, GAME, sim.id));
        assertTrue(PadNamedPresets.bindToGameController(prefsStore, GAME, XBOX[0], sim.id));

        assertTrue(PadNamedPresets.delete(prefsStore, sim.id));

        // User saves a newer explicit per-game layout and per-(game, controller) layout after deletion.
        ModernController mc = controller(GAME);
        mc.save(scaledFace(0.95f), true);
        mc.save(scaledFace(1.15f), true, XBOX[0]);

        PadNamedPresets.Entry restored = PadNamedPresets.restoreLastDeleted(prefsStore);
        assertNotNull(restored);
        assertEquals("Restored preset must appear in saved list", sim.id, restored.id);
        assertNull("Undo must not restore a binding over a newer explicit per-game layout",
                PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertNull("Undo must not restore a binding over a newer explicit controller-game layout",
                PadNamedPresets.boundPresetForGameController(prefsStore, GAME, XBOX[0]));
        mc.refreshLayout();
        assertEquals(0.95f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        mc.destroy();
    }

    @Test public void editorUndoAfterReopenPreservesRestoredGameBindingOnDone() {
        SharedPreferences prefsStore = store();
        PadNamedPresets.Entry racing = PadNamedPresets.create(prefsStore, "Racing", true, scaledFace(1.35f));
        assertNotNull(racing);
        ModernController mc = controller(GAME);
        mc.save(scaledFace(0.85f), false);
        mc.bindPresetForThisGame(racing.id);
        mc.refreshLayout();
        assertEquals(racing.id, PadNamedPresets.boundPresetForGame(prefsStore, GAME));

        // Delete the bound preset, close editor, reopen editor, undo delete, then press Done.
        mc.startEditing();
        assertTrue(PadNamedPresets.delete(prefsStore, racing.id));
        mc.finishEditing(false);
        assertNull(PadNamedPresets.boundPresetForGame(prefsStore, GAME));

        mc.startEditing();
        PadEditor ed = findEditor();
        assertNull(ed.boundGamePresetId());
        PadNamedPresets.Entry restored = PadNamedPresets.restoreLastDeleted(prefsStore);
        assertNotNull(restored);
        ed.onPresetRestored(restored.id);
        assertEquals(racing.id, ed.boundGamePresetId());
        mc.finishEditing(true);

        assertEquals("Pressing Done after undo must preserve the restored binding",
                racing.id, PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertEquals(1.35f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        mc.destroy();
    }

    @Test public void editorSameSessionUndoDoesNotOverwriteUnsavedDraftEdits() {
        SharedPreferences prefsStore = store();
        PadNamedPresets.Entry racing = PadNamedPresets.create(prefsStore, "Racing", true, scaledFace(1.35f));
        assertNotNull(racing);
        ModernController mc = controller(GAME);
        mc.bindPresetForThisGame(racing.id);
        mc.refreshLayout();

        // Delete the bound preset while editor is open, edit the draft, then Undo Delete.
        mc.startEditing();
        PadEditor ed = findEditor();
        assertTrue(PadNamedPresets.delete(prefsStore, racing.id));
        ed.draft().setScale(PadLayout.Control.FACE, 0.90f);
        PadNamedPresets.Entry restored = PadNamedPresets.restoreLastDeleted(prefsStore);
        assertNotNull(restored);
        ed.onPresetRestored(restored.id);
        assertEquals("Undo must not replace unsaved in-session draft edits",
                0.90f, ed.draft().spec(PadLayout.Control.FACE).scale(), 1e-3);
        mc.finishEditing(true);
        assertEquals(0.90f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        mc.destroy();
    }

    /** nightjar#404: whatever one start saved for a game is found by the start that names it the other way. */
    @Test public void everyKindOfGameLayoutIsFoundUnderEitherNameOfTheGame() {
        Context app = RuntimeEnvironment.getApplication();
        SharedPreferences prefsStore = store();
        String byUuid = com.limelight.binding.input.TouchLayout.profileKey("pc", "uuid", 1);
        String byId = com.limelight.binding.input.TouchLayout.profileKey("pc", null, 1);
        String neighbour = com.limelight.binding.input.TouchLayout.profileKey("pc", null, 12);
        for (String key : List.of(PadLayoutKeys.key(true, byId), PadLayoutKeys.key(false, byId),
                PadLayoutKeys.legacyKey(byId), PadNamedPresets.gamePresetKey(byId),
                PadNamedPresets.padGamePresetKey(byId, "usb:045e:028e"),
                PadControllerLayouts.key(true, "usb:045e:028e", byId),
                PadControllerLayouts.key(false, "usb:045e:028e", byId))) {
            prefsStore.edit().clear().putString(PadLayoutKeys.key(true, null), "all games")
                    .putString(PadLayoutKeys.key(true, neighbour), "app 12").commit();
            assertEquals(byUuid, PadNamedPresets.savedGameKey(app, "pc", "uuid", "uuid", 1));
            assertEquals(byId, PadNamedPresets.savedGameKey(app, "pc", "", "uuid", 1));
            prefsStore.edit().putString(key, "saved").commit();
            assertEquals(key, byId, PadNamedPresets.savedGameKey(app, "pc", "uuid", "uuid", 1));
            prefsStore.edit().putString(key.replace(byId, byUuid).replace(byId.length() + ":" + byUuid,
                    byUuid.length() + ":" + byUuid), "saved").commit();
            assertEquals(key, byUuid, PadNamedPresets.savedGameKey(app, "pc", "uuid", "uuid", 1));
            assertEquals("each start keeps its own", byId, PadNamedPresets.savedGameKey(app, "pc", "", "uuid", 1));
        }
        // A portrait layout made from the PC's list hides no landscape one made from Home.
        prefsStore.edit().clear().putString(PadLayoutKeys.key(true, byId), "landscape")
                .putString(PadLayoutKeys.key(false, byUuid), "portrait").commit();
        assertEquals(byId, PadNamedPresets.savedGameKey(app, "pc", "", "uuid", 1));
        prefsStore.edit().clear().commit();
    }

    /** What a player takes away for a game must not come back from the name the other start saved it under. */
    @Test public void takingAGamesLayoutAwayTakesItFromBothNames() {
        Context app = RuntimeEnvironment.getApplication();
        SharedPreferences prefsStore = store();
        String byUuid = com.limelight.binding.input.TouchLayout.profileKey("pc", "uuid", 1);
        String byId = com.limelight.binding.input.TouchLayout.profileKey("pc", null, 1);
        String model = "usb:045e:028e";
        PadNamedPresets.Entry racing = PadNamedPresets.create(prefsStore, "Racing", true, scaledFace(1.4f));
        String text = scaledFace(1.2f).serialize();
        boolean landscape = app.getResources().getConfiguration().orientation
                == android.content.res.Configuration.ORIENTATION_LANDSCAPE;
        for (String way : List.of("save for all games", "forget")) {
            for (String game : List.of(byUuid, byId)) {
                if (way.equals("forget")) {
                    prefsStore.edit().putString(PadControllerLayouts.key(true, model, game), text)
                            .putString(PadControllerLayouts.key(false, model, game), text)
                            .putString(PadNamedPresets.padGamePresetKey(game, model), racing.id).commit();
                } else {
                    prefsStore.edit().putString(PadLayoutKeys.key(landscape, game), text).commit();
                }
            }
            ModernController mc = new ModernController(frame.getContext(), frame, sink, prefs, byUuid, byId);
            if (way.equals("forget")) {
                mc.setControllers(java.util.Collections.singletonList(new String[] {model, "Pad"}));
                mc.forgetControllerLayout();
            } else {
                mc.save(scaledFace(1f), false);
            }
            for (String key : prefsStore.getAll().keySet()) {
                assertFalse(way + ": " + key, PadNamedPresets.ofGame(key, byUuid) || PadNamedPresets.ofGame(key, byId));
            }
            mc.destroy();
        }
        prefsStore.edit().clear().commit();
    }

    /** Unbinding a preset in a start from the PC's list must not cost the layouts made from Home. */
    @Test public void unbindingAPresetKeepsTheLayoutsUnderTheOtherName() {
        Context app = RuntimeEnvironment.getApplication();
        SharedPreferences prefsStore = store();
        String byUuid = com.limelight.binding.input.TouchLayout.profileKey("pc", "uuid", 1);
        String byId = com.limelight.binding.input.TouchLayout.profileKey("pc", null, 1);
        PadNamedPresets.Entry racing = PadNamedPresets.create(prefsStore, "Racing", true, scaledFace(1.4f));
        String landscape = scaledFace(1.2f).serialize();
        String portrait = scaledFace(0.9f).serialize();
        String single = scaledFace(0.8f).serialize();
        prefsStore.edit().putString(PadLayoutKeys.key(true, byId), landscape)
                .putString(PadLayoutKeys.key(false, byId), portrait)
                .putString(PadLayoutKeys.legacyKey(byId), single).commit();
        assertTrue(PadNamedPresets.bindToGame(prefsStore, byUuid, racing.id));
        assertTrue(PadNamedPresets.bindToGame(prefsStore, byId, racing.id));

        ModernController mc = new ModernController(frame.getContext(), frame, sink, prefs, byUuid, byId);
        mc.startEditing();
        findEditor().toggleGamePresetBinding(racing.id);
        mc.finishEditing(true);
        mc.destroy();

        assertNull(PadNamedPresets.boundPresetForGame(prefsStore, byUuid));
        assertNull(PadNamedPresets.boundPresetForGame(prefsStore, byId));
        assertEquals(landscape, prefsStore.getString(PadLayoutKeys.key(true, byId), null));
        assertEquals(portrait, prefsStore.getString(PadLayoutKeys.key(false, byId), null));
        assertEquals(single, prefsStore.getString(PadLayoutKeys.legacyKey(byId), null));
        assertEquals("the list shows them from now on", byId,
                PadNamedPresets.savedGameKey(app, "pc", "uuid", "uuid", 1));
        prefsStore.edit().clear().commit();
    }

    /** A layout or preset for this game replaces the controller's here; the other name's were never on screen. */
    @Test public void aNewLayoutForThisGameKeepsTheControllersLayoutUnderTheOtherName() {
        SharedPreferences prefsStore = store();
        String byUuid = com.limelight.binding.input.TouchLayout.profileKey("pc", "uuid", 1);
        String byId = com.limelight.binding.input.TouchLayout.profileKey("pc", null, 1);
        String model = XBOX[0];
        String text = scaledFace(1.2f).serialize();
        for (boolean preset : new boolean[] {false, true}) {
            prefsStore.edit().clear().commit();
            PadNamedPresets.Entry racing = PadNamedPresets.create(prefsStore, "Racing", true, scaledFace(1.4f));
            for (String game : List.of(byUuid, byId)) {
                prefsStore.edit().putString(PadControllerLayouts.key(true, model, game), text)
                        .putString(PadControllerLayouts.key(false, model, game), text)
                        .putString(PadNamedPresets.padGamePresetKey(game, model), racing.id).commit();
            }
            ModernController mc = new ModernController(frame.getContext(), frame, sink, prefs, byUuid, byId);
            mc.setControllers(connected(XBOX));
            if (preset) {
                mc.startEditing();
                findEditor().toggleGamePresetBinding(racing.id);
                mc.finishEditing(true);
                assertEquals(racing.id, PadNamedPresets.boundPresetForGame(prefsStore, byUuid));
            } else {
                mc.save(scaledFace(1f), true);
            }
            mc.destroy();
            for (boolean landscape : new boolean[] {true, false}) {
                assertFalse(prefsStore.contains(PadControllerLayouts.key(landscape, model, byUuid)));
                assertEquals(text, prefsStore.getString(PadControllerLayouts.key(landscape, model, byId), null));
            }
            assertFalse(prefsStore.contains(PadNamedPresets.padGamePresetKey(byUuid, model)));
            assertEquals(racing.id, prefsStore.getString(PadNamedPresets.padGamePresetKey(byId, model), null));
        }
        prefsStore.edit().clear().commit();
    }

    @Test public void doneOnAQuickSwitchedPresetLeftAloneKeepsTheGamesOwnOne() {
        SharedPreferences prefsStore = store();
        PadNamedPresets.Entry own = PadNamedPresets.create(prefsStore, "Own", true, scaledFace(1.20f));
        PadNamedPresets.Entry other = PadNamedPresets.create(prefsStore, "Other", true, scaledFace(1.50f));
        ModernController mc = controller(GAME);
        assertTrue(mc.bindPresetForThisGame(own.id));
        mc.refreshLayout();
        assertTrue(mc.switchToPreset(other.id, false));
        mc.startEditing();
        PadEditor editor = findEditor();
        editor.setAutoHideDesktop(true);
        assertTrue("Back asks about a switch too", editor.hasUnsavedChanges());
        mc.finishEditing(true);
        assertEquals(own.id, PadNamedPresets.boundPresetForGame(prefsStore, GAME));
        assertTrue(mc.isAutoHideDesktop());
        mc.destroy();
    }

    @Test public void theEditorsSwitchesFollowUseForGameAndCountAsChanges() {
        SharedPreferences prefsStore = store();
        PadNamedPresets.Entry preset = PadNamedPresets.create(prefsStore, "Racing", true, scaledFace(1.40f));
        ModernController mc = controller(GAME);
        mc.startEditing();
        PadEditor editor = findEditor();
        com.google.android.material.materialswitch.MaterialSwitch game =
                editor.panel().findViewById(com.limelight.R.id.pad_editor_this_game);
        assertFalse(game.isChecked());
        game.setChecked(true);
        assertTrue(mc.hasUnsavedEdits());
        game.setChecked(false);
        assertFalse(mc.hasUnsavedEdits());
        editor.toggleGamePresetBinding(preset.id);
        assertTrue("Done will keep it for the game, so the switch says so", game.isChecked());
        assertTrue(editor.perGame());
        mc.finishEditing(false);

        // A binding one switch took off comes back with it.
        assertTrue(mc.bindPresetForThisGame(preset.id));
        mc.refreshLayout();
        mc.startEditing();
        editor = findEditor();
        game = editor.panel().findViewById(com.limelight.R.id.pad_editor_this_game);
        game.setChecked(false);
        game.setChecked(true);
        assertFalse(editor.hasUnsavedChanges());
        mc.destroy();
    }
}
