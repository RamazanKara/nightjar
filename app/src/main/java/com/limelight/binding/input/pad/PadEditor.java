package com.limelight.binding.input.pad;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Context;
import android.content.ContextWrapper;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.text.TextPaint;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.View;
import android.widget.FrameLayout;

import androidx.appcompat.app.AlertDialog;
import androidx.core.content.ContextCompat;

import com.limelight.R;
import com.limelight.ui.AppTheme;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.StreamGlass;

import java.util.ArrayDeque;

/**
 * Edits the modern controller's layout over a dimmed stream: drag a control to move it, pinch it to resize it, drag a
 * picked control's corner handle to size its width and height on their own up to the whole surface, tap it to pick it.
 * A moved or sized control lands on the grid, or on a line worth sharing when one is near (the screen's centre,
 * another control's edge or centre, its twin's mirror), and a guide shows the line ({@link PadSnapGrid}). With the
 * mirror lock on, a control's left or right twin moves and sizes with it ({@link #setMirror}); {@link #undo} takes
 * changes back one at a time.
 * The dock is a bar of tools ({@link PadStudioInspector}: Add, Preset, the mirror lock, Undo, More, Reset, Cancel and
 * Done) over a tray that shows only when there is something to show ({@link PadEditorPanel}): the picked control (its
 * size, opacity, Split or Join, Hide, and the pointer touchpad's Mouse and Camera), the Add tiles of the controls the
 * layout leaves out, or under More every control's size and opacity, the glyphs and whether Done saves for this game
 * only; it changes between them smoothly. Its grip moves it anywhere, and it reopens where it was left. Done keeps the
 * draft; Cancel and Back drop it. A hidden control leaves the surface for the Add tiles.
 */
@SuppressLint("ViewConstructor") // Created by ModernController.
final class PadEditor extends FrameLayout {
    /** The grid moved controls land on, in dp ({@code nj_pad_studio_grid}), so rows line up without effort. */
    static final float GRID_DP = 8;
    /** How many changes Undo can take back. */
    static final int UNDO_STEPS = 32;
    /** The bits of a corner handle: 0 is the top-left one. */
    static final int RIGHT_CORNER = 1, BOTTOM_CORNER = 2;
    static final float SCALE_STEP = .1f;
    /** An Add tile's size, the gap between tiles and between groups of them, in dp. */
    static final float TILE_WIDTH_DP = 84, TILE_HEIGHT_DP = 68, TILE_GAP_DP = 8, GROUP_GAP_DP = 20;
    /** The Add groups, in the order the panel shows them. */
    static final int GAMEPAD = 0, KEYBOARD_MOUSE = 1, EXTRAS = 2;
    /** Whether the editor animates; tests and previews turn it off to see each state as it settles. */
    static boolean transitions = true;

    private final ModernController controller;
    private final PadPainter painter;
    private final PadLayout draft;
    private final boolean gameAvailable;
    private boolean perGame;
    private boolean autoHideDesktop;
    private final String initialGamePresetId;
    private final boolean initialPerGame, initialForController, initialAutoHideDesktop;
    private String droppedPresetId, droppedPresetSnapshot;
    private final String initialDraftSnapshot;
    private String pendingGamePresetId;
    private String boundPresetSnapshot;
    /** The connected controller the Only with switch names, or null without one; and whether the switch is on. */
    private final String controllerName;
    private boolean forController;
    private PadLayout.Control selected;
    private String selectedZoneId;
    private String selectedButtonId;
    private PadSkin70 skin;
    /** A Touch area drag's Undo step, per control (or the whole layout), apart from an opacity drag's. */
    private final java.util.Map<Object, Object> reachRuns = new java.util.HashMap<>();
    private final PadEditorSurface surface;
    private final PadEditorPanel panel;
    private final float density;
    /** The mirror lock: a control's left or right twin moves and sizes with it. Off whenever the editor opens. */
    private boolean mirror;
    /** Instant Live Test / Play Mode: lets players test-press the draft layout locally without leaving Studio. */
    private boolean testMode;
    /**
     * The twin the change in progress carries, or null: where its centre stands beside the mirror of the changed
     * control's, in pixels, and its size as a multiple of that control's.
     */
    private PadLayout.Control carried;
    private float carriedX, carriedY, carriedWide, carriedHigh;
    private final float[] carryBox = new float[4];
    private static final class HistoryEntry {
        final PadLayout layout;
        String serialized;

        HistoryEntry(PadLayout layout) {
            this.layout = layout;
        }

        String serialized() {
            if (serialized == null) {
                serialized = layout.serialize();
            }
            return serialized;
        }
    }

    /** The layout before each change, the latest last, for {@link #undo}. */
    private final ArrayDeque<HistoryEntry> history = new ArrayDeque<>();
    /** Layouts taken back by {@link #undo}, the latest last, for {@link #redo}. */
    private final ArrayDeque<HistoryEntry> redoHistory = new ArrayDeque<>();
    /** What the latest step in {@link #history} was a run of, or null ({@link #checkpoint}). */
    private Object run;

    PadEditor(Context context, ModernController controller, PadPainter painter, PadLayout draft,
              boolean perGame, boolean gameAvailable) {
        this(context, controller, painter, draft, perGame, gameAvailable, null, false);
    }

    /**
     * @param controllerName the connected controller a layout can be kept for, or null when none is connected
     * @param forController  whether the layout being edited is that controller's own
     */
    PadEditor(Context context, ModernController controller, PadPainter painter, PadLayout draft,
              boolean perGame, boolean gameAvailable, String controllerName, boolean forController) {
        // The stream's dark surfaces whatever theme the activity has, like the stream menu.
        super(new androidx.appcompat.view.ContextThemeWrapper(context, R.style.StreamTheme));
        context = getContext();
        AppTheme.applyFace(context);
        this.controller = controller;
        this.painter = painter;
        this.draft = draft;
        this.perGame = perGame && gameAvailable;
        this.gameAvailable = gameAvailable;
        this.autoHideDesktop = controller.isAutoHideDesktop();
        this.initialAutoHideDesktop = this.autoHideDesktop;
        this.initialPerGame = this.perGame;
        this.initialForController = forController && controllerName != null;
        this.initialDraftSnapshot = draft.serialize();
        // Only the binding of the layout that shows: one a quick-switched preset lies over is not this editor's to drop.
        this.initialGamePresetId = this.perGame && !forController ? controller.boundPresetForThisGame() : null;
        this.pendingGamePresetId = this.initialGamePresetId;
        this.boundPresetSnapshot = this.initialGamePresetId != null ? this.initialDraftSnapshot : null;
        this.controllerName = controllerName;
        this.forController = forController && controllerName != null;
        density = context.getResources().getDisplayMetrics().density;
        surface = new PadEditorSurface(context, this, painter, draft, density);
        addView(surface, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));
        panel = new PadEditorPanel(context, this, surface, density, this.perGame, gameAvailable);
        panel.offerController(controllerName, this.forController);
        setClickable(true);
        panel.update();
        panel.animateEntrance();
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        super.onSizeChanged(w, h, oldw, oldh);
        panel.onEditorSizeChanged(w, h, oldw, oldh);
    }

    /** The panel, for tests. */
    View panel() {
        return panel.view();
    }

    /** What the surface draws a control with at rest, for tests. */
    PadPainter.State previewState(PadLayout.Control control) {
        return surface.previewState(control);
    }

    /** The Add tile for {@code control}, or null when the layout shows it; for tests. */
    View tile(PadLayout.Control control) {
        return panel.tile(control);
    }

    /** How many alignment guides the surface shows now, for tests. */
    int guides() {
        return surface.guides();
    }

    PadLayout draft() {
        return draft;
    }

    boolean perGame() {
        return perGame && gameAvailable;
    }

    void setPerGame(boolean checked) {
        perGame = checked;
        if (!checked) dropBinding();
        else restoreBinding();
    }

    boolean gameAvailable() {
        return gameAvailable;
    }

    boolean autoHideDesktop() {
        return autoHideDesktop;
    }

    void setAutoHideDesktop(boolean checked) {
        autoHideDesktop = checked;
    }

    android.content.SharedPreferences store() {
        return controller.store();
    }

    boolean isLandscape() {
        return controller.isLandscape();
    }

    String boundGamePresetId() {
        return pendingGamePresetId();
    }

    /**
     * Named preset to persist as this game's binding on Done, or null if unbound, edited away from the bound
     * preset, scoped to a controller, or switched to all games.
     */
    String pendingGamePresetId() {
        if (!gameAvailable || pendingGamePresetId == null || !perGame || forController()) return null;
        if (boundPresetSnapshot != null && !boundPresetSnapshot.equals(draft.serialize())) return null;
        return PadNamedPresets.exists(controller.store(), pendingGamePresetId) ? pendingGamePresetId : null;
    }

    /** True when the user explicitly unbound a previously bound game preset without editing the draft. */
    boolean shouldUnbindGamePresetOnSave() {
        return gameAvailable
                && initialGamePresetId != null
                && pendingGamePresetId() == null
                && !forController()
                && initialDraftSnapshot.equals(draft.serialize());
    }

    void toggleGamePresetBinding(String presetId) {
        if (!gameAvailable || presetId == null) return;
        String cleanId = PadNamedPresets.sanitizeId(presetId);
        if (cleanId.equals(pendingGamePresetId())) {
            pendingGamePresetId = null;
            boundPresetSnapshot = null;
            changed();
        } else if (PadNamedPresets.exists(controller.store(), cleanId)) {
            perGame = true;
            forController = false;
            applyNamedPreset(cleanId);
            pendingGamePresetId = cleanId;
            boundPresetSnapshot = draft.serialize();
            changed();
        }
    }

    void applyNamedPreset(String presetId) {
        PadLayout loaded = PadNamedPresets.readLayout(controller.store(), presetId, controller.isLandscape());
        if (loaded == null) return;
        if (!controller.store().contains(PadNamedPresets.layoutKey(presetId, controller.isLandscape()))) {
            PadGyroConfig.select(loaded, null, null);
        }
        checkpoint(null);
        draft.copyFrom(loaded);
        painter.setGlyph(draft.glyph());
        painter.setFacesSwapped(draft.facesSwapped());
        select(null);
        changed();
    }

    /**
     * Keeps a game's active preset binding synchronized when the user edits that bound preset and
     * overwrites it with the current draft (#401).
     */
    void onPresetOverwritten(String presetId) {
        if (pendingGamePresetId == null || presetId == null) return;
        if (pendingGamePresetId.equals(PadNamedPresets.sanitizeId(presetId))) {
            boundPresetSnapshot = draft.serialize();
            changed();
        }
    }

    /**
     * Synchronizes the open editor's draft and pending game-preset binding when Undo Delete
     * restores a preset whose binding for this game was reinstated (#402).
     */
    void onPresetRestored(String presetId) {
        if (!gameAvailable || presetId == null || forController()) return;
        String cleanId = PadNamedPresets.sanitizeId(presetId);
        if (!cleanId.equals(controller.boundPresetForCurrentGame())) return;
        if (pendingGamePresetId != null && !cleanId.equals(pendingGamePresetId)) return;
        String baseline = cleanId.equals(pendingGamePresetId) && boundPresetSnapshot != null
                ? boundPresetSnapshot : initialDraftSnapshot;
        if (!baseline.equals(draft.serialize())) return;
        perGame = true;
        forController = false;
        applyNamedPreset(cleanId);
        pendingGamePresetId = cleanId;
        boundPresetSnapshot = draft.serialize();
        changed();
    }

    void setSelectedControlHaptic(PadHapticStyle style) {
        if (selected == null) return;
        checkpoint(null);
        draft.setHaptic(selected, style);
        changed();
    }

    void setSelectedControlDragAim(boolean dragAim) {
        if (selected == null || !selected.supportsDragAim()) return;
        if (draft.spec(selected).dragAim == dragAim) return;
        checkpoint(null);
        draft.setDragAim(selected, dragAim);
        changed();
    }

    /** Whether Done keeps the layout for the connected controller alone (#154). */
    boolean forController() {
        return forController && controllerName != null;
    }

    void setForController(boolean checked) {
        forController = checked;
        if (checked) dropBinding();
        else restoreBinding();
    }

    private void dropBinding() {
        if (pendingGamePresetId != null) {
            droppedPresetId = pendingGamePresetId;
            droppedPresetSnapshot = boundPresetSnapshot;
        }
        pendingGamePresetId = null;
        boundPresetSnapshot = null;
    }

    /** With both switches back where they were, so is the preset binding one of them took off. */
    private void restoreBinding() {
        if (pendingGamePresetId != null || droppedPresetId == null || perGame != initialPerGame
                || forController() != initialForController) return;
        pendingGamePresetId = droppedPresetId;
        boundPresetSnapshot = droppedPresetSnapshot;
        droppedPresetId = null;
    }

    PadLayout.Control selected() {
        return selected;
    }

    /** The sticks' deadzone setting as a share of their travel, which they draw as a guide. */
    float stickDeadzone() {
        return Math.max(0, Math.min(.9f, controller.prefs().oscStickDeadzone / 100f));
    }

    float baseOpacity() {
        return controller.prefs().oscOpacity / 100f;
    }

    int[] panelPosition() {
        return controller.panelPosition();
    }

    void savePanelPosition(int left, int top) {
        controller.savePanelPosition(left, top);
    }

    int[] barPosition() {
        return controller.barPosition();
    }

    void saveBarPosition(int left, int top) {
        controller.saveBarPosition(left, top);
    }

    void finishEditing(boolean save) {
        if (testMode) {
            testMode = false;
            surface.resetTestPlay();
        }
        controller.finishEditing(save);
    }

    /** Removes the shown controller's own layout and closes, keeping the other layouts (#154). */
    void forgetControllerLayout() {
        controller.forgetControllerLayout();
    }

    void resetDraft() {
        checkpoint(null);
        draft.reset();
        painter.setGlyph(draft.glyph());
        painter.setFacesSwapped(draft.facesSwapped());
        select(null);
        changed();
    }

    boolean mirror() {
        return mirror;
    }

    /** Turns the mirror lock on or off. It moves nothing by itself: a twin follows from the next change on. */
    void setMirror(boolean on) {
        mirror = on;
        carried = null;
        panel.update();
    }

    /** Whether the Studio surface is currently in instant Live Test / Play Mode. */
    boolean isTestMode() {
        return testMode;
    }

    /** Toggles instant Live Test / Play Mode right inside Studio without exiting or sending host inputs. */
    void setTestMode(boolean on) {
        if (on == testMode) return;
        testMode = on;
        carried = null;
        run = null;
        surface.resetTestPlay();
        if (on) {
            selected = null;
            selectedZoneId = null;
            selectedButtonId = null;
        }
        panel.transition();
        panel.update();
        surface.invalidate();
    }

    /** Whether {@code control} is currently pressed in Live Test Mode, for tests. */
    boolean isTestPressed(PadLayout.Control control) {
        return surface.isTestPressed(control);
    }

    /** Current stick test deflection {@code (x, y)} in Live Test Mode, for tests. */
    float[] testStickDeflection(PadLayout.Control control) {
        return surface.testStickDeflection(control);
    }

    /**
     * Keeps the layout as it is now, before a change, for {@link #undo}. Changes that follow each other with the same
     * {@code run} (a slider's values as it is dragged) are one step; null is a step of its own.
     */
    void checkpoint(Object run) {
        if (run != null && run == this.run) return;
        this.run = run;
        redoHistory.clear();
        if (history.size() == UNDO_STEPS) history.removeFirst();
        history.addLast(new HistoryEntry(draft.copy()));
    }

    private boolean hasDistinctTop(ArrayDeque<HistoryEntry> stack) {
        String now = null;
        while (!stack.isEmpty()) {
            HistoryEntry top = stack.peekLast();
            PadLayoutCodec.WireMatch match = PadLayoutCodec.compareWire(draft, top.layout);
            if (match == PadLayoutCodec.WireMatch.SAME) {
                stack.removeLast();
                continue;
            }
            if (match == PadLayoutCodec.WireMatch.MAYBE) {
                if (now == null) now = draft.serialize();
                if (top.serialized().equals(now)) {
                    stack.removeLast();
                    continue;
                }
            }
            return true;
        }
        return false;
    }

    /** Whether {@link #undo} has a change to take back; a step that changed nothing in the end does not count. */
    boolean canUndo() {
        return hasDistinctTop(history);
    }

    /** Whether {@link #redo} has an undone change to re-apply. */
    boolean canRedo() {
        return hasDistinctTop(redoHistory);
    }

    /** Whether closing with Cancel would discard either layout edits or a staged game-preset binding change. */
    boolean hasUnsavedChanges() {
        // Undo forgets the oldest steps: with none left the layout can still differ from the saved one.
        return canUndo() || hasLayoutChanges() || autoHideDesktop != initialAutoHideDesktop;
    }

    /** Whether Done has anything to say about which layout is kept where. */
    boolean hasLayoutChanges() {
        return !initialDraftSnapshot.equals(draft.serialize()) || perGame() != initialPerGame
                || forController() != initialForController
                || !java.util.Objects.equals(initialGamePresetId, pendingGamePresetId());
    }

    private void applySnapshot(PadLayout snapshot) {
        draft.copyFrom(snapshot);
        run = null;
        carried = null;
        painter.setGlyph(draft.glyph());
        painter.setFacesSwapped(draft.facesSwapped());
        // A control the step took off the surface cannot stay picked: its handles would have nothing to hold.
        if (selected != null && !onSurface(selected)) {
            select(null);
        }
        if (selectedZoneId != null && draft.touchZone(selectedZoneId) == null) {
            selectedZoneId = null;
        }
        if (selectedButtonId != null && draft.customButton(selectedButtonId) == null) {
            selectedButtonId = null;
        }
        changed();
    }

    /** Takes the latest change back, a control and the twin it carried together. */
    void undo() {
        if (!canUndo()) return;
        if (redoHistory.size() == UNDO_STEPS) redoHistory.removeFirst();
        redoHistory.addLast(new HistoryEntry(draft.copy()));
        applySnapshot(history.removeLast().layout);
    }

    /** Re-applies the most recently undone change. */
    void redo() {
        if (!canRedo()) return;
        if (history.size() == UNDO_STEPS) history.removeFirst();
        history.addLast(new HistoryEntry(draft.copy()));
        applySnapshot(redoHistory.removeLast().layout);
    }

    /**
     * A gesture or a button is about to change {@code control}: Undo's step, and with the mirror lock on the twin that
     * follows it. The twin keeps where it stands beside the exact mirror place and how large it is beside the
     * control; a pair nearer to mirrored than the snap distance is taken as mirrored and stays so to the pixel.
     */
    void beginChange(PadLayout.Control control) {
        checkpoint(null);
        carried = null;
        PadLayout.Control twin = PadSnapGrid.twin(control);
        if (!mirror || twin == null || !onSurface(control) || !onSurface(twin)) return;
        float width = surfaceWidth(), height = surfaceHeight();
        float near = getResources().getDimension(R.dimen.nj_pad_studio_snap_distance);
        draft.bounds(control, width, height, density, carryBox);
        float mirrorX = width - (carryBox[0] + carryBox[2] / 2), levelY = carryBox[1] + carryBox[3] / 2;
        draft.bounds(twin, width, height, density, carryBox);
        carriedX = carryBox[0] + carryBox[2] / 2 - mirrorX;
        carriedY = carryBox[1] + carryBox[3] / 2 - levelY;
        if (Math.abs(carriedX) <= near) carriedX = 0;
        if (Math.abs(carriedY) <= near) carriedY = 0;
        PadLayout.Spec spec = draft.spec(control), other = draft.spec(twin);
        carriedWide = other.widthScale / spec.widthScale;
        carriedHigh = other.heightScale / spec.heightScale;
        carried = twin;
    }

    /** The twin the change in progress carries, or null: it moves with the control, so it offers it no line. */
    PadLayout.Control carried() {
        return carried;
    }

    /** {@code control} has just moved or changed size: the twin {@link #beginChange} found follows, mirrored. */
    void carryTwin(PadLayout.Control control) {
        if (carried == null || PadSnapGrid.twin(control) != carried) return;
        float width = surfaceWidth(), height = surfaceHeight();
        PadLayout.Spec spec = draft.spec(control);
        draft.setSize(carried, spec.widthScale * carriedWide, spec.heightScale * carriedHigh);
        draft.bounds(control, width, height, density, carryBox);
        draft.moveTo(carried, width - (carryBox[0] + carryBox[2] / 2) + carriedX,
                carryBox[1] + carryBox[3] / 2 + carriedY, width, height, density);
    }

    void select(PadLayout.Control control) {
        if (control != null && testMode) {
            testMode = false;
            surface.resetTestPlay();
        }
        if (control != selected || selectedZoneId != null || selectedButtonId != null) {
            panel.transition();
            // The next slider drag is a change of its own.
            run = null;
        }
        selected = control;
        selectedZoneId = null;
        selectedButtonId = null;
        panel.update();
        surface.invalidate();
        post(panel::keepClear);
    }

    void selectZone(String id) {
        String normalized = id != null && draft.touchZone(id) != null ? id : null;
        if (normalized == null ? hasSelection() : !normalized.equals(selectedZoneId)) {
            panel.transition();
            run = null;
        }
        selected = null;
        selectedButtonId = null;
        selectedZoneId = normalized;
        panel.update();
        surface.invalidate();
        post(panel::keepClear);
    }

    void selectButton(String id) {
        String normalized = id != null && draft.customButton(id) != null ? id : null;
        if (normalized == null ? hasSelection() : !normalized.equals(selectedButtonId)) {
            panel.transition();
            run = null;
        }
        selected = null;
        selectedZoneId = null;
        selectedButtonId = normalized;
        panel.update();
        surface.invalidate();
        post(panel::keepClear);
    }

    String selectedZoneId() {
        return selectedZoneId;
    }

    String selectedButtonId() {
        return selectedButtonId;
    }

    PadTouchZone selectedZone() {
        return selectedZoneId == null ? null : draft.touchZone(selectedZoneId);
    }

    PadCustomButton selectedButton() {
        return selectedButtonId == null ? null : draft.customButton(selectedButtonId);
    }

    boolean hasSelection() {
        return selected != null || selectedZone() != null || selectedButton() != null;
    }

    PadSkin70 skin() {
        if (skin == null) {
            skin = new PadSkin70(getContext());
        }
        return skin;
    }

    void recordCheckpoint() {
        checkpoint(null);
    }

    void notifyEdited() {
        changed();
    }

    void addTouchZone() {
        if (draft.touchZones().size() >= PadTouchZone.MAX_ZONES) return;
        checkpoint(null);
        boolean hasLook = false;
        boolean hasMove = false;
        for (PadTouchZone z : draft.touchZones()) {
            if (z.kind.isLook()) hasLook = true;
            if (z.kind.isMove()) hasMove = true;
        }
        boolean gamepadMode = PadFpsPresets.isGamepadZoneMode(draft);
        PadTouchZone zone;
        if (!hasLook) {
            zone = new PadTouchZone(draft.nextZoneId(),
                    gamepadMode ? PadTouchZone.Kind.LOOK_STICK : PadTouchZone.Kind.LOOK_MOUSE,
                    0.50f, 0f, 1f, 1f);
        } else if (!hasMove) {
            zone = new PadTouchZone(draft.nextZoneId(),
                    gamepadMode ? PadTouchZone.Kind.MOVE_STICK : PadTouchZone.Kind.MOVE_WASD,
                    0f, 0f, 0.50f, 1f);
            zone.autoSprint = !gamepadMode;
        } else {
            zone = new PadTouchZone(draft.nextZoneId(), PadTouchZone.Kind.LOOK_MOUSE,
                    0.25f, 0.25f, 0.75f, 0.75f);
        }
        draft.addTouchZone(zone);
        selectZone(zone.id);
        changed();
    }

    void addCustomButton() {
        if (draft.customButtons().size() >= PadCustomButton.MAX_CUSTOM_BUTTONS) return;
        checkpoint(null);
        int idx = draft.customButtons().size();
        float offsetX = 0.70f + (idx % 3) * 0.07f;
        float offsetY = 0.35f + ((idx / 3) % 4) * 0.13f;
        PadCustomButton button = PadCustomButton.key(draft.nextCustomButtonId(), 0x43, "", offsetX, offsetY);
        draft.addCustomButton(button);
        selectButton(button.id);
        changed();
    }

    void duplicateSelectedButton() {
        PadCustomButton source = selectedButton();
        if (source == null || draft.customButtons().size() >= PadCustomButton.MAX_CUSTOM_BUTTONS) return;
        checkpoint(null);
        PadCustomButton copy = source.duplicate(draft.nextCustomButtonId());
        draft.addCustomButton(copy);
        selectButton(copy.id);
        changed();
    }

    void deleteSelected() {
        if (selectedZoneId != null) {
            checkpoint(null);
            draft.removeTouchZone(selectedZoneId);
            selectZone(null);
            changed();
        } else if (selectedButtonId != null) {
            checkpoint(null);
            draft.removeCustomButton(selectedButtonId);
            selectButton(null);
            changed();
        }
    }

    void applyZoneQuickPreset(PadTouchZone.QuickPreset preset) {
        if (preset == null) return;
        checkpoint(null);
        PadTouchZone.applyQuickPreset(draft.mutableTouchZones(), preset,
                PadFpsPresets.isGamepadZoneMode(draft));
        String nextId = draft.touchZones().isEmpty() ? null : draft.touchZones().get(0).id;
        selectZone(nextId);
        changed();
    }

    /** The controls the editor shows: everything but what the settings keep off. */
    private boolean editable(PadLayout.Control control) {
        return !controller.forcedHidden(control);
    }

    /**
     * Whether the surface draws the control and a tap can pick it: a shown control the settings allow. A cluster and
     * its members never show together: a member is off the surface while its cluster shows.
     */
    boolean onSurface(PadLayout.Control control) {
        if (!editable(control) || draft.spec(control).hidden) return false;
        PadLayout.Control cluster = control.cluster();
        return cluster == null || draft.spec(cluster).hidden;
    }

    /**
     * Whether the Add tiles offer the control: the layout leaves it out and the settings allow it. A split cluster is
     * not offered, its members are; a member only while its cluster is split, so adding never shows a cluster with
     * its members.
     */
    boolean addable(PadLayout.Control control) {
        if (!editable(control) || !draft.spec(control).hidden) return false;
        PadLayout.Control cluster = control.cluster();
        if (cluster != null) return draft.isSplit(cluster);
        return !draft.isSplit(control);
    }

    /** The Add group a control is offered in: the PC's gamepad, keyboard and mouse, or the extras beyond a gamepad. */
    static int addGroup(PadLayout.Control control) {
        if (control == PadLayout.Control.WASD || control == PadLayout.Control.POINTER_PAD) return KEYBOARD_MOUSE;
        if (control.steam || control == PadLayout.Control.TOUCHPAD) return EXTRAS;
        return GAMEPAD;
    }

    /**
     * The plus and minus buttons: the picked control, or every control, grows or shrinks by a step in both directions,
     * keeping its shape, up to the whole surface. A picked control's twin follows under the mirror lock.
     */
    void scaleBy(float step) {
        float width = surfaceWidth(), height = surfaceHeight();
        PadTouchZone zone = selectedZone();
        if (zone != null) {
            // A step of its own, as for a control or a button: the opacity slider's run has the zone's ID.
            checkpoint(null);
            float factor = step > 0 ? 1.10f : 0.90f;
            float cx = (zone.left + zone.right) / 2f;
            float cy = (zone.top + zone.bottom) / 2f;
            float hw = Math.max(PadTouchZone.MIN_SIZE / 2f, Math.min(0.5f, (zone.right - zone.left) * factor / 2f));
            float hh = Math.max(PadTouchZone.MIN_SIZE / 2f, Math.min(0.5f, (zone.bottom - zone.top) * factor / 2f));
            float nl = Math.max(0f, Math.min(1f - 2f * hw, cx - hw));
            float nt = Math.max(0f, Math.min(1f - 2f * hh, cy - hh));
            zone.setBounds(nl, nt, nl + 2f * hw, nt + 2f * hh);
            changed();
            return;
        }
        PadCustomButton button = selectedButton();
        if (button != null) {
            checkpoint(null);
            float from = button.scale();
            float to = Math.max(PadCustomButton.MIN_SCALE, Math.round((from + step) / SCALE_STEP) * SCALE_STEP);
            button.scaleFrom(button.widthScale, button.heightScale, to / Math.max(0.1f, from),
                    width, height, density);
            changed();
            return;
        }
        if (selected != null) {
            beginChange(selected);
        } else {
            checkpoint(null);
        }
        for (PadLayout.Control control : PadLayout.Control.values()) {
            if (!editable(control) || (selected != null && control != selected)) continue;
            PadLayout.Spec spec = draft.spec(control);
            // Round the larger side to the step so repeated taps land on 50 %, 60 %, ... rather than drifting.
            float from = spec.scale(), to = Math.round((from + step) / SCALE_STEP) * SCALE_STEP;
            draft.scaleFrom(control, spec.widthScale, spec.heightScale, to / from, width, height, density);
        }
        if (selected == null) {
            for (PadCustomButton custom : draft.customButtons()) {
                float from = custom.scale();
                float to = Math.max(PadCustomButton.MIN_SCALE, Math.round((from + step) / SCALE_STEP) * SCALE_STEP);
                custom.scaleFrom(custom.widthScale, custom.heightScale, to / Math.max(0.1f, from),
                        width, height, density);
            }
        }
        if (selected != null) carryTwin(selected);
        changed();
    }

    /** The surface's size: the editor's own once laid out, before that the stream frame it fills. */
    private float surfaceWidth() {
        return surface.getWidth() > 0 ? surface.getWidth() : controller.frame().getWidth();
    }

    private float surfaceHeight() {
        return surface.getHeight() > 0 ? surface.getHeight() : controller.frame().getHeight();
    }

    /** The opacity slider: the picked control's, or every control's. A drag through many values is one Undo step. */
    void setOpacity(int value) {
        PadTouchZone zone = selectedZone();
        if (zone != null) {
            checkpoint(zone.id);
            zone.setOpacity(value);
            panel.update();
            surface.invalidate();
            return;
        }
        PadCustomButton button = selectedButton();
        if (button != null) {
            checkpoint(button.id);
            button.setOpacity(value);
            panel.update();
            surface.invalidate();
            return;
        }
        checkpoint(selected != null ? selected : draft);
        for (PadLayout.Control control : PadLayout.Control.values()) {
            if (!editable(control) || (selected != null && control != selected)) continue;
            draft.setOpacity(control, value);
        }
        if (selected == null) {
            for (PadCustomButton custom : draft.customButtons()) {
                custom.setOpacity(value);
            }
            for (PadTouchZone touchZone : draft.touchZones()) {
                touchZone.setOpacity(value);
            }
        }
        panel.update();
        surface.invalidate();
    }

    /**
     * The Touch area slider (#172), in percent of the box: the picked control's, or every control's. A drag through
     * many values is one Undo step.
     */
    void setReach(int percent) {
        // Its own run, so an opacity drag just before it undoes on its own.
        checkpoint(reachRuns.computeIfAbsent(selected != null ? selected : draft, run -> new Object()));
        for (PadLayout.Control control : PadLayout.Control.values()) {
            if (!editable(control) || (selected != null && control != selected)) continue;
            draft.setReach(control, percent / 100f);
        }
        panel.update();
        surface.invalidate();
    }

    /** Hides the picked control, which leaves the surface for the Add tiles but stays picked, so Show undoes it. */
    void toggleHidden() {
        if (selected == null) return;
        checkpoint(null);
        PadLayout.Spec spec = draft.spec(selected);
        spec.hidden = !spec.hidden;
        changed();
    }

    /**
     * Splits the picked face cluster or D-pad into four controls of their own, where its buttons were and at their
     * sizes, and picks the first, so Join is at hand.
     */
    void split() {
        if (selected == null || PadLayout.members(selected).length == 0) return;
        PadLayout.Control cluster = selected;
        checkpoint(null);
        draft.split(cluster, surfaceWidth(), surfaceHeight(), density);
        select(PadLayout.members(cluster)[0]);
        changed();
    }

    /** Joins the picked member's cluster again where its members stand, in their arrangement, and picks it. */
    void join() {
        if (selected == null || selected.cluster() == null) return;
        PadLayout.Control cluster = selected.cluster();
        checkpoint(null);
        draft.join(cluster, surfaceWidth(), surfaceHeight(), density);
        painter.setFacesSwapped(draft.facesSwapped());
        select(cluster);
        changed();
    }

    /** Puts a control the layout leaves out back in, where it was, and picks it, so it can be placed at once. */
    void add(PadLayout.Control control) {
        if (!addable(control)) return;
        checkpoint(null);
        if (control == PadLayout.Control.FACE) {
            // Its members were hidden: it comes back in the arrangement they stood in.
            draft.takeFaceArrangement();
            painter.setFacesSwapped(draft.facesSwapped());
        }
        draft.spec(control).hidden = false;
        select(control);
        changed();
    }

    /** Puts the WASD stick in the layout and picks it. */
    void addWasd() {
        add(PadLayout.Control.WASD);
    }

    /** Puts the pointer touchpad in the layout and picks it, ready to move, resize and set its mode. */
    void addTouchpad() {
        add(PadLayout.Control.POINTER_PAD);
    }

    /** Currently open Studio sub-dialog (preset, glyphs, key picker, or discard confirm), dismissed on teardown. */
    private AlertDialog activeDialog;

    void showSubDialog(AlertDialog dialog) {
        if (dialog == null) return;
        dismissSubDialogs();
        activeDialog = dialog;
        Activity activity = findActivity(getContext());
        if (activity != null) ActionSheet.keepSystemBarsHidden(dialog, activity);
        dialog.setOnDismissListener(d -> {
            if (activeDialog == dialog) activeDialog = null;
        });
        StreamGlass.show(dialog);
    }

    void dismissSubDialogs() {
        AlertDialog dialog = activeDialog;
        activeDialog = null;
        if (dialog != null && dialog.isShowing()) {
            dialog.dismiss();
        }
    }

    void confirmDiscard() {
        if (!hasUnsavedChanges()) {
            finishEditing(false);
            return;
        }
        showSubDialog(new NavigationDialogBuilder(getContext())
                .startOnCancel()
                .setTitle(R.string.layers_unsaved_context)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.host_profile_discard, (dialog, which) -> finishEditing(false))
                .create());
    }

    private static Activity findActivity(Context context) {
        while (context instanceof ContextWrapper) {
            if (context instanceof Activity) return (Activity) context;
            context = ((ContextWrapper) context).getBaseContext();
        }
        return null;
    }

    @Override
    protected void onDetachedFromWindow() {
        dismissSubDialogs();
        super.onDetachedFromWindow();
    }

    /** Opens the upgraded Presets manager (Built-in + Saved reusable presets, Nightjar #302). */
    void choosePreset() {
        showSubDialog(PadPresetDialog.createEditorDialog(getContext(), this));
    }

    void applyPresetChoice(int which) {
        checkpoint(null);
        PadFpsPresets.applyPresetChoice(draft, which);
        painter.setGlyph(draft.glyph());
        painter.setFacesSwapped(draft.facesSwapped());
        select(null);
        changed();
    }

    /** The face letters and shoulder names of one controller family. */
    void chooseGlyphs() {
        showSubDialog(new NavigationDialogBuilder(getContext()).setTitle(R.string.pad_edit_glyphs)
                .setItems(R.array.pad_glyph_names, (dialog, which) -> {
                    checkpoint(null);
                    draft.setGlyph(PadLayout.Glyph.values()[which]);
                    painter.setGlyph(draft.glyph());
                    painter.setFacesSwapped(draft.facesSwapped());
                    changed();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    /** The pointer touchpad's mode, from its Mouse and Camera cards. */
    void setPointerMode(PadLayout.PointerMode mode) {
        if (draft.pointerMode() == mode) return;
        checkpoint(null);
        draft.setPointerMode(mode);
        changed();
    }

    /** Switches the pointer touchpad between moving the pointer and moving the camera. */
    void togglePointerMode() {
        setPointerMode(draft.pointerMode() == PadLayout.PointerMode.MOUSE ?
                PadLayout.PointerMode.CAMERA : PadLayout.PointerMode.MOUSE);
    }

    void changed() {
        panel.update();
        surface.invalidate();
    }

    void updatePanel() {
        panel.update();
    }

    void keepPanelClear() {
        panel.keepClear();
    }

    /** A finger is moving or sizing a control ({@code back}), or has lifted: the dock steps back meanwhile. */
    void stepBack(boolean back) {
        panel.stepBack(back);
    }

    PadLayout.Spec reference() {
        if (selected != null) return draft.spec(selected);
        for (PadLayout.Control control : PadLayout.Control.values()) {
            if (editable(control)) return draft.spec(control);
        }
        return draft.spec(PadLayout.Control.L3);
    }

    /** "120 %", or "150 × 80 %" for a control whose width and height differ. */
    static String sizeLabel(PadLayout.Spec spec) {
        return PadEditorPanel.sizeLabel(spec);
    }

    /** The control's name for people, with Xbox's face letters. */
    static String name(Context context, PadLayout.Control control) {
        return name(context, control, PadLayout.Glyph.XBOX);
    }

    /** The control's name for people: its label, or what it is when it has none; a face button's in its glyph set. */
    static String name(Context context, PadLayout.Control control, PadLayout.Glyph glyph) {
        return PadEditorPanel.name(context, control, glyph);
    }

    Tile newTile(PadLayout.Control control) {
        return new Tile(getContext(), control);
    }

    /** One control the layout leaves out, drawn small as it plays, with its name under it; a tap puts it in. */
    @SuppressLint("ViewConstructor")
    final class Tile extends View {
        final PadLayout.Control control;
        private final TextPaint caption = new TextPaint(Paint.ANTI_ALIAS_FLAG);
        private final float captionSize;
        private String name = "";

        Tile(Context context, PadLayout.Control control) {
            super(context);
            this.control = control;
            setBackgroundResource(R.drawable.bg_pad_editor_tile);
            setFocusable(true);
            setClickable(true);
            setOnClickListener(v -> add(control));
            caption.setTextAlign(Paint.Align.CENTER);
            captionSize = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 11, getResources().getDisplayMetrics());
            caption.setTextSize(captionSize);
            caption.setColor(ContextCompat.getColor(context, R.color.nj_color_label));
            refresh();
        }

        /** Its name follows the glyph set (a face button's letter), its drawing that and the touchpad's mode. */
        void refresh() {
            name = name(getContext(), control, draft.glyph());
            setContentDescription(getContext().getString(R.string.pad_edit_add_control, name));
            invalidate();
        }

        @Override
        protected void onMeasure(int widthSpec, int heightSpec) {
            setMeasuredDimension(Math.round(TILE_WIDTH_DP * density), Math.round(TILE_HEIGHT_DP * density));
        }

        @Override
        protected void onDraw(Canvas canvas) {
            float pad = 6 * density, width = getWidth(), captionHeight = captionSize + 4 * density;
            // The control at its default shape, as large as the tile's picture area allows.
            float most = width - 2 * pad, tall = getHeight() - captionHeight - 2 * pad;
            float ratio = PadLayout.baseWidth(control) / PadLayout.baseHeight(control);
            float w = most, h = most / ratio;
            if (h > tall) {
                h = tall;
                w = tall * ratio;
            }
            painter.draw(canvas, control, (width - w) / 2, pad + (tall - h) / 2, w, h, surface.previewState(control));
            // A long name shrinks to fit, down to 9 sp, before it is cut short.
            float room = width - pad, size = captionSize;
            caption.setTextSize(size);
            float wide = caption.measureText(name);
            if (wide > room) caption.setTextSize(Math.max(captionSize * 9 / 11, size * room / wide));
            CharSequence text = TextUtils.ellipsize(name, caption, room, TextUtils.TruncateAt.END);
            canvas.drawText(text, 0, text.length(), width / 2, getHeight() - pad - caption.descent(), caption);
        }
    }
}
