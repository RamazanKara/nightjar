/** Frame generation on this device in a running stream: the stream menu's row, and what a reconnect takes along. */
package com.limelight;

import android.content.Context;
import android.content.Intent;
import android.widget.Toast;

import com.limelight.preferences.FrameGenerationChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.NavigationDialogBuilder;

import java.util.List;
import java.util.function.Predicate;

/**
 * A choice made here holds for this stream and its reconnects, also over a value of the PC's or game's own, so it travels
 * in the stream's intent. It becomes the main setting too, as the menu's other choices do ({@link DualScreen#saveSettings}).
 */
final class GameDeviceFrameGeneration {
    static final String EXTRA_CHOICE = "rubylight.frameGeneration";
    /** The player switched to Balanced pacing for it. */
    static final String EXTRA_BALANCED = "rubylight.frameGenerationBalanced";

    private final Game game;

    GameDeviceFrameGeneration(Game game) {
        this.game = game;
    }

    /** What the player chose in the stream before this one, over every other layer. */
    static void apply(PreferenceConfiguration config, Intent intent) {
        String choice = intent.getStringExtra(EXTRA_CHOICE);
        if (choice != null) config.frameGeneration = FrameGenerationChoice.fromPreference(choice);
        if (intent.getBooleanExtra(EXTRA_BALANCED, false)) config.paceForFrameGeneration();
    }

    /** Unified stream-menu source choices, in menu order (`Off`, `This device`, `The PC`). */
    enum Source { OFF, DEVICE, PC }

    /** Sources offered for a stream: `Off`, `This device` (above `The PC`) when offered, `The PC` when offered. */
    static List<Source> unifiedSources(boolean deviceOffered, boolean pcOffered) {
        List<Source> sources = new java.util.ArrayList<>(3);
        sources.add(Source.OFF);
        if (deviceOffered) sources.add(Source.DEVICE);
        if (pcOffered) sources.add(Source.PC);
        return sources;
    }

    /** Active source in the unified picker (matches {@code nightjar_policy::frame_generation::active_source}). */
    static Source activeSource(boolean deviceOn, boolean pcOn) {
        if (deviceOn) return Source.DEVICE;
        return pcOn ? Source.PC : Source.OFF;
    }

    /** Non-Off sub-choices for `This device` (`Automatic`, `Nightjar's own`, `Graphics chip's own`). */
    static List<FrameGenerationChoice> deviceMethods(Context context, FrameGenerationChoice current) {
        List<FrameGenerationChoice> offered = new java.util.ArrayList<>();
        for (FrameGenerationChoice choice : FrameGenerationChoice.offered(context, current)) {
            if (choice.on()) offered.add(choice);
        }
        return offered;
    }

    /** Unified Frame generation picker (`Off` / `This device` / `The PC`). */
    void showUnifiedDialog() {
        boolean deviceOffered = !(game instanceof GameSplitSide);
        com.limelight.ui.StreamMenuFrameGeneration pc = game.menuActions.hostActions.frameGeneration;
        boolean pcOffered = pc.shown();
        List<Source> sources = unifiedSources(deviceOffered, pcOffered);
        boolean deviceOn = deviceOffered && game.prefConfig.frameGeneration.on();
        boolean pcOn = pcOffered && pc.on();
        Source active = activeSource(deviceOn, pcOn);
        CharSequence[] labels = new CharSequence[sources.size()];
        for (int i = 0; i < sources.size(); i++) {
            switch (sources.get(i)) {
                case OFF: labels[i] = game.getString(R.string.settings_choice_off); break;
                case DEVICE: labels[i] = game.getString(R.string.frame_generation_source_device); break;
                case PC: labels[i] = game.getString(R.string.frame_generation_source_pc); break;
            }
        }
        game.menuActions.showStreamDialog(new NavigationDialogBuilder(game)
                .setTitle(R.string.frame_generation_menu_title)
                .setSingleChoiceItems(labels, sources.indexOf(active), (dialog, which) -> {
                    dialog.dismiss();
                    Source picked = sources.get(which);
                    if (picked == Source.OFF) {
                        if (pcOn) pc.setEnabled(false);
                        if (deviceOn) choose(FrameGenerationChoice.OFF);
                    } else if (picked == Source.DEVICE) {
                        showMethodDialog();
                    } else if (picked == Source.PC) {
                        if (!pcOn) {
                            if (!pc.canChange()) {
                                pc.setEnabled(true);
                                return;
                            }
                            if (deviceOn) choose(FrameGenerationChoice.OFF);
                            pc.setEnabled(true);
                        } else if (deviceOn) {
                            choose(FrameGenerationChoice.OFF);
                        }
                    }
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    /** Sub-choice picker for `This device` (`Automatic`, `Nightjar's own`, `Graphics chip's own`). */
    void showMethodDialog() {
        FrameGenerationChoice now = game.prefConfig.frameGeneration;
        List<FrameGenerationChoice> methods = deviceMethods(game, now);
        CharSequence[] items = items(game, methods,
                choice -> choice != now && game.decoderRenderer != null && game.decoderRenderer.frameGenerationReconnects(choice));
        int current = now.on() ? methods.indexOf(now) : methods.indexOf(FrameGenerationChoice.AUTOMATIC);
        game.menuActions.showStreamDialog(new NavigationDialogBuilder(game)
                .setTitle(R.string.frame_generation_source_device)
                .setSingleChoiceItems(items, current, (dialog, which) -> {
                    dialog.dismiss();
                    com.limelight.ui.StreamMenuFrameGeneration pc = game.menuActions.hostActions.frameGeneration;
                    if (pc.shown() && pc.on() && pc.canChange()) {
                        pc.setEnabled(false);
                    }
                    choose(methods.get(which));
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    /** The choices by name, and which of them connect the stream anew. */
    static CharSequence[] items(Context context, List<FrameGenerationChoice> offered, Predicate<FrameGenerationChoice> reconnects) {
        String[] names = context.getResources().getStringArray(R.array.frame_generation_choice_names);
        CharSequence[] items = new CharSequence[offered.size()];
        for (int i = 0; i < items.length; i++) {
            String name = names[offered.get(i).ordinal()];
            items[i] = reconnects.test(offered.get(i)) ? context.getString(R.string.frame_generation_reconnects, name) : name;
        }
        return items;
    }

    /**
     * The one chosen already asks for the pacing it needs again. Another way to find the motion works at once where the
     * stream has the renderer for it; Off takes a new connection there, as the upscaler, the HDR format and the refresh
     * rate the stream has without it come only with one.
     */
    void choose(FrameGenerationChoice choice) {
        boolean changed = choice != game.prefConfig.frameGeneration;
        if (changed) {
            game.prefConfig.frameGeneration = choice;
            game.getIntent().putExtra(EXTRA_CHOICE, choice.value);
            DualScreen.saveSettings(game, editor -> FrameGenerationChoice.save(editor, choice));
            if (choice.on() && game.menuActions.hostActions.frameGeneration.on()) {
                game.messages.alert(game.getString(R.string.frame_generation_both), Toast.LENGTH_LONG);
            }
        }
        int pacing = game.prefConfig.frameGenerationRestsWith();
        if (pacing != 0) {
            game.menuActions.showStreamDialog(new NavigationDialogBuilder(game).setTitle(R.string.title_frame_generation)
                    .setMessage(game.getString(R.string.frame_generation_pacing_message, game.getString(pacing)))
                    .setPositiveButton(R.string.frame_generation_pacing_switch_reconnect, (dialog, which) -> switchPacing())
                    .setNegativeButton(android.R.string.cancel, null).create());
        } else if (changed && (game.decoderRenderer == null || !game.decoderRenderer.changeFrameGeneration(choice))) {
            game.streamRecovery.reconnectStream();
        }
    }

    private void switchPacing() {
        game.prefConfig.paceForFrameGeneration();
        game.getIntent().putExtra(EXTRA_BALANCED, true);
        DualScreen.saveSettings(game, FrameGenerationChoice::savePacing);
        game.streamRecovery.reconnectStream();
    }
}
