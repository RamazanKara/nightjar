/**
 * One module's page of the Control Center for {@link StreamMenu}: the tiles nightjar-policy's {@code control_center::dock}
 * gives the module, a switch or an action among its rows as one more tile, a slider as a wide tile with its track inside, the rows that say
 * something about the stream with their value, then the rows that lead one level down. Quick starts with what is wrong now, the
 * picture's colours with the PC's remedy as a tile, what a call paused and what the stream had to say when it started,
 * Picture ends with the video encoder's load while the PC reports it, and Clips with Instant Replay's state.
 */
package com.limelight.ui;

import android.app.Activity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.binding.input.KeyboardShortcuts;
import com.limelight.ui.StreamMenu.Entry;
import com.limelight.ui.StreamMenu.Item;
import com.limelight.ui.StreamMenu.Options;
import com.limelight.ui.StreamMenu.Section;

import java.util.ArrayList;
import java.util.EnumMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;

final class StreamMenuModulePage {
    /** What a page needs of the menu it is part of. */
    interface Host {
        Options current();

        void refresh();

        /** A card or row was chosen. */
        void choose(Entry entry);

        /** A card or row now stands for {@code entry}. */
        void put(Entry entry, MaterialButton view);

        /** A saved shortcut's card was chosen. */
        void send(KeyboardShortcuts.Shortcut shortcut);

        /** Add was chosen. */
        void addShortcut();
    }

    private final Activity activity;
    // The Control Center's own context, night whatever the app's theme is: its cards are made in it.
    private final android.content.Context context;
    private final ControlCenterPage view;
    private final Host host;
    private final Map<Item, CharSequence> names = new EnumMap<>(Item.class);
    private TileGrid grid;
    // What each of the model's cards became: a card or a status row. Hotkeys go by the model's order.
    private View[] cells = new View[0];
    private StreamMenuBitrate bitrate;
    private StepSlider volumeSlider;
    private TextView volumeShown, audioNote, launchNotice, problems, encoderLoad, dvrSaveNote, dvrRecordNote;
    private boolean problemsReconnectShown;
    // The lines about the picture's colours and the button under each, null for a line without one.
    private final List<TextView> colourTexts = new ArrayList<>();
    private final List<TileGrid.Tile> colourButtons = new ArrayList<>();
    // What a call paused, on Quick: a line, or the button that turns it on again.
    private TextView callNote;
    private MaterialButton keepPlayingTile;
    private String hostUpdateShown;
    private MenuRow monitorSwitchRow;
    private TileGrid.Tile streamMuteCard, privacyCurtainCard;
    // What Clips shows of Instant Replay's state; null on another page.
    private String dvrShown;
    // What Picture says about generated frames; null without them.
    private String frameGenerationShown;
    // Whether Controller has the row that switches the touch preset (#302).
    private boolean padPresetRowShown;
    private String padPresetNameShown;
    private TextView spatialSoundNote;
    // Who is Player 1, on Controller from two controllers on.
    private PlayerRows players;
    private boolean streamVolumeShown, streamMuteShown, privacyCurtainShown, monitorSwitchShown, screenshotShown;

    StreamMenuModulePage(Activity activity, android.content.Context context, ControlCenterPage view, Host host) {
        this.activity = activity;
        this.context = context;
        this.view = view;
        this.host = host;
    }

    void clear() {
        names.clear();
        grid = null;
        cells = new View[0];
        bitrate = null;
        volumeSlider = null;
        volumeShown = audioNote = launchNotice = problems = encoderLoad = dvrSaveNote = dvrRecordNote = null;
        problemsReconnectShown = false;
        colourTexts.clear();
        colourButtons.clear();
        hostUpdateShown = null;
        callNote = null;
        keepPlayingTile = null;
        monitorSwitchRow = null;
        streamMuteCard = privacyCurtainCard = null;
        dvrShown = frameGenerationShown = null;
        padPresetRowShown = false;
        padPresetNameShown = null;
        players = null;
        spatialSoundNote = null;
        streamVolumeShown = streamMuteShown = privacyCurtainShown = monitorSwitchShown = screenshotShown = false;
    }

    TileGrid grid() {
        return grid;
    }

    /** The view of the model's card at this index on the page, or null for one this client has nothing for. */
    View cell(int index) {
        return index >= 0 && index < cells.length ? cells[index] : null;
    }

    StepSlider bitrateSlider() {
        return bitrate == null ? null : bitrate.slider;
    }

    ChoiceButton bitrateSelection() {
        return bitrate == null ? null : bitrate.selection();
    }

    /** The tile under the slider for a bitrate the player set, gone without one; null on a page without the slider. */
    TileGrid.Tile startBitrateTile() {
        return bitrate == null ? null : bitrate.start;
    }

    StepSlider volumeSlider() {
        return volumeSlider;
    }

    TextView spatialSoundNote() {
        return spatialSoundNote;
    }

    TextView audioNote() {
        return audioNote;
    }

    /** The line with what the stream said when it started, on Quick; null without one. */
    TextView launchNotice() {
        return launchNotice;
    }

    /** The line with what is wrong with the stream now, on Quick; null while nothing is. */
    TextView problems() {
        return problems;
    }

    List<TextView> colourTexts() {
        return colourTexts;
    }

    List<TileGrid.Tile> colourButtons() {
        return colourButtons;
    }

    /** The line with the video encoder's load, on Picture; null while the PC reports none. */
    TextView encoderLoad() {
        return encoderLoad;
    }

    /** Whether the page showing now has the lines this stream calls for: a refresh rebuilds it when it has not. */
    boolean notesMatch(String module, Options o) {
        boolean quick = ControlCenterModel.QUICK.equals(module);
        boolean audio = quick && o.role == com.limelight.nvstream.http.NvApp.Role.STREAM && o.hostAudioUnread;
        boolean notice = quick && o.launchNotice != null && !o.launchNotice.isEmpty();
        String wrong = quick ? o.problems : null;
        boolean encoder = ControlCenterModel.PICTURE.equals(module) && o.encoderLoad != null;
        String dvr = ControlCenterModel.CLIPS.equals(module) && o.dvr != null ? o.dvr.structureKey() : null;
        String update = quick && o.hostUpdateVersion != null && !o.hostUpdateVersion.isEmpty() ? o.hostUpdateVersion : null;
        boolean padPreset = ControlCenterModel.CONTROLLER.equals(module) && o.padPresetSwitch != null;
        String padPresetName = padPreset ? o.activePadPresetName : null;
        String spatial = ControlCenterModel.AUDIO.equals(module) ? o.spatialSound : null;
        boolean volume = ControlCenterModel.AUDIO.equals(module) && o.streamVolumeChange != null;
        boolean mute = ControlCenterModel.AUDIO.equals(module) && o.streamMuteAvailable;
        boolean curtain = ControlCenterModel.PC.equals(module) && o.privacyCurtainOffered;
        boolean monitorSwitch = ControlCenterModel.PICTURE.equals(module)
                && o.monitorDisplays != null && o.monitorDisplays.canSwitch();
        String generated = frameGeneration(module, o);
        boolean screenshot = quick && o.screenshotAvailable;
        boolean keepPlaying = quick && o.keepPlayingOffered;
        boolean call = quick && o.callPaused && !o.keepPlayingOffered;
        return audio == (audioNote != null) && notice == (launchNotice != null) && encoder == (encoderLoad != null)
                && java.util.Objects.equals(wrong, problems == null ? null : problems.getText().toString())
                && (wrong != null && o.problemsReconnect) == problemsReconnectShown
                && coloursMatch(quick ? o.colours : java.util.Collections.emptyList())
                && java.util.Objects.equals(dvr, dvrShown)
                && java.util.Objects.equals(generated, frameGenerationShown)
                && java.util.Objects.equals(update, hostUpdateShown)
                && padPreset == padPresetRowShown
                && (ControlCenterModel.CONTROLLER.equals(module) ? playersMatch(o) : players == null)
                && java.util.Objects.equals(padPresetName, padPresetNameShown)
                && java.util.Objects.equals(spatial, spatialSoundNote == null ? null : spatialSoundNote.getText().toString())
                && volume == streamVolumeShown
                && mute == streamMuteShown
                && curtain == privacyCurtainShown
                && monitorSwitch == monitorSwitchShown
                && screenshot == screenshotShown
                && keepPlaying == (keepPlayingTile != null) && call == (callNote != null);
    }

    private boolean playersMatch(Options o) {
        if (players != null) return o.players != null && players.refresh();
        return o.players == null || o.players.rows().isEmpty();
    }

    private String frameGeneration(String module, Options o) {
        return ControlCenterModel.PICTURE.equals(module)
                ? StreamMenuFrameGeneration.unifiedRowsKey(activity, o) : null;
    }

    // The same number of lines with a button under the same ones: showColours changes them in place.
    private boolean coloursMatch(List<com.limelight.nativeapi.StreamProblems.Colour> colours) {
        if (colours.size() != colourTexts.size()) return false;
        for (int i = 0; i < colours.size(); i++) {
            if ((colours.get(i).button(activity.getResources()) != null) != (colourButtons.get(i) != null)) return false;
        }
        return true;
    }

    /** Pressed, a button stays and becomes its undo, so the focus keeps its place. */
    void showColours(Options o) {
        for (int i = 0; i < colourTexts.size() && i < o.colours.size(); i++) {
            com.limelight.nativeapi.StreamProblems.Colour colour = o.colours.get(i);
            String text = colour.text(activity.getResources());
            if (!text.contentEquals(colourTexts.get(i).getText())) colourTexts.get(i).setText(text);
            TileGrid.Tile button = colourButtons.get(i);
            if (button == null) continue;
            String label = colour.button(activity.getResources());
            if (label != null && !label.contentEquals(button.getText())) ControlCenterCards.write(button, label, null);
            button.setOnClickListener(pressed -> {
                if (o.colourPress != null) o.colourPress.accept(colour);
            });
        }
    }

    /**
     * Whether anything of {@code page} can be shown: a module this client has nothing for is left out, Quick too unless the
     * stream has something to say there.
     */
    static boolean shows(ControlCenterModel.Page page, List<Entry> offered, Options o) {
        if (ControlCenterModel.QUICK.equals(page.module) && (o.problems != null || !o.colours.isEmpty() || (o.launchNotice != null && !o.launchNotice.isEmpty())
                || (o.hostUpdateVersion != null && !o.hostUpdateVersion.isEmpty())
                || (o.role == com.limelight.nvstream.http.NvApp.Role.STREAM && o.hostAudioUnread)
                || o.screenshotAvailable || o.callPaused)) return true;
        if (ControlCenterModel.AUDIO.equals(page.module) && (o.streamVolumeChange != null || o.streamMuteAvailable
                || o.spatialSound != null)) {
            return true;
        }
        if (ControlCenterModel.PICTURE.equals(page.module)
                && o.monitorDisplays != null && o.monitorDisplays.canSwitch()) {
            return true;
        }
        if (ControlCenterModel.PC.equals(page.module) && o.privacyCurtainOffered) return true;
        if (ControlCenterModel.CONTROLLER.equals(page.module) && (o.padPresetSwitch != null
                || (o.players != null && !o.players.rows().isEmpty()))) return true;
        for (StreamMenuModel.Cell card : page.cards) {
            if (card.kind != StreamMenuModel.Cell.Kind.TILE || StreamMenuCatalog.find(offered, card.id) != null) return true;
        }
        for (String id : page.rows) if (StreamMenuCatalog.find(offered, id) != null) return true;
        return false;
    }

    private String name(Entry entry, Map<String, String> labels) {
        String id = StreamMenuCatalog.id(entry.item);
        // A card says it in the short words both apps share; an item the model names no tile for keeps this client's.
        return labels.containsKey(id) ? StreamMenuCatalog.label(activity, labels, id) : activity.getString(entry.label);
    }

    void render(ControlCenterModel.Page page, Options o, List<Entry> offered, Map<String, String> labels,
                List<KeyboardShortcuts.Shortcut> saved, boolean capsShown) {
        boolean quick = ControlCenterModel.QUICK.equals(page.module);
        // What is wrong now comes before what a call or the start had to say.
        if (quick && o.problems != null) problems = view.addProblem(o.problems);
        if (quick) {
            for (com.limelight.nativeapi.StreamProblems.Colour colour : o.colours) {
                String label = colour.button(activity.getResources());
                colourTexts.add(view.addNotice(R.drawable.ic_info, colour.text(activity.getResources())));
                TileGrid.Tile remedy = label == null ? null : view.addPassingTile(label, null);
                if (remedy != null) remedy.setIconResource(R.drawable.ic_monitor);
                colourButtons.add(remedy);
            }
            showColours(o);
        }
        // Above the cards, but not the first one the focus lands on: A pressed too often must not choose it.
        if (quick && o.keepPlayingOffered) {
            Entry keepEntry = StreamMenuCatalog.action(Section.QUICK, Item.KEEP_PLAYING, R.string.during_calls_keep, R.drawable.ic_speaker);
            keepPlayingTile = view.addPassingTile(activity.getString(R.string.during_calls_keep),
                    activity.getString(R.string.call_paused_stream));
            keepPlayingTile.setIconResource(R.drawable.ic_speaker);
            host.put(keepEntry, keepPlayingTile);
            keepPlayingTile.setOnClickListener(pressed -> host.choose(keepEntry));
        } else if (quick && o.callPaused) {
            callNote = view.addNotice(R.drawable.ic_info, activity.getString(R.string.call_paused_stream));
        }
        if (quick && o.launchNotice != null && !o.launchNotice.isEmpty()) {
            launchNotice = view.addNotice(R.drawable.ic_info, o.launchNotice);
        }
        if (quick && o.role == com.limelight.nvstream.http.NvApp.Role.STREAM && o.hostAudioUnread) {
            audioNote = view.addNote(view.addGroup(), activity.getString(R.string.stream_audio_unread), false);
        }
        cells = new View[page.cards.size()];
        if (ControlCenterModel.PICTURE.equals(page.module)) {
            for (int i = 0; i < page.cards.size(); i++) {
                StreamMenuModel.Cell cell = page.cards.get(i);
                Entry entry = StreamMenuCatalog.find(offered, cell.id);
                if (!addBitrate(o, entry, cell.hotkey)) continue;
                cells[i] = bitrate.value;
                break;
            }
        }
        grid = view.addCardGrid();
        List<StreamMenuModel.Cell> status = new ArrayList<>();
        for (int at = 0; at < page.cards.size(); at++) {
            if (cells[at] != null) continue;
            StreamMenuModel.Cell cell = page.cards.get(at);
            TileGrid.Tile card;
            if (cell.kind == StreamMenuModel.Cell.Kind.SHORTCUT) {
                if (saved == null || cell.shortcut >= saved.size()) continue;
                KeyboardShortcuts.Shortcut shortcut = saved.get(cell.shortcut);
                String hostPlatform = o.host != null ? o.host.hostPlatform : null;
                card = ControlCenterCards.card(context, R.drawable.ic_keyboard, shortcut.name,
                        StreamMenuShortcutsPage.keysUnder(shortcut, hostPlatform), null, null, capsShown, view.windowHeightDp());
                card.setOnClickListener(pressed -> host.send(shortcut));
            } else if (cell.kind == StreamMenuModel.Cell.Kind.ADD) {
                card = ControlCenterCards.card(context, R.drawable.ic_plus,
                        StreamMenuCatalog.label(activity, labels, StreamMenuModel.ADD), null, null, null, capsShown,
                        view.windowHeightDp());
                card.setOnClickListener(pressed -> host.addShortcut());
            } else {
                Entry entry = StreamMenuCatalog.find(offered, cell.id);
                // A card of a later feature this client has nothing behind yet.
                if (entry == null) continue;
                if (StreamMenuCatalog.isStatusRow(cell.id)) {
                    status.add(cell);
                    continue;
                }
                card = card(entry, name(entry, labels), cell.on, cell.hotkey, capsShown);
            }
            grid.addView(card);
            cells[at] = card;
            if (grid.getChildCount() == 1) view.setFirstAction(card);
        }
        // A switch or an action among the rows is a tile too: a row always leads on, wherever the model put it.
        List<Entry> below = new ArrayList<>();
        for (String id : page.rows) {
            Entry entry = StreamMenuCatalog.find(offered, id);
            // On a side of a split screen the page has the choices themselves (addSplit).
            // Frame generation draws its unified group (source, sub-choices, notes) in addUnifiedRows.
            if (entry == null || (entry.item == Item.SPLIT_SCREEN && o.split != null)
                    || entry.item == Item.FRAME_GENERATION) continue;
            if (StreamMenuCatalog.isTile(entry)) {
                TileGrid.Tile card = card(entry, activity.getString(entry.label), entry.checked, null, capsShown);
                grid.addView(card);
                if (grid.getChildCount() == 1) view.setFirstAction(card);
            } else {
                below.add(entry);
            }
        }
        // Pure video-surface Screenshot card on Quick (API 26+).
        if (quick && o.screenshotAvailable) {
            screenshotShown = true;
            Entry shotEntry = StreamMenuCatalog.action(Section.QUICK, Item.SCREENSHOT,
                    R.string.stream_screenshot, R.drawable.ic_camera);
            TileGrid.Tile shotCard = card(shotEntry, activity.getString(R.string.stream_screenshot),
                    null, null, capsShown);
            grid.addView(shotCard);
            if (grid.getChildCount() == 1) view.setFirstAction(shotCard);
        }
        // The way out of what the PC reports, right under it; the same action stands on Power. The page still opens
        // on its first card, so a press meant for that never reconnects.
        if (quick && o.problems != null && o.problemsReconnect) {
            problemsReconnectShown = true;
            Entry reconnect = StreamMenuCatalog.find(offered, StreamMenuCatalog.id(Item.RECONNECT));
            if (reconnect != null) {
                TileGrid.Tile card = card(reconnect, activity.getString(reconnect.label), null, null, capsShown);
                grid.addView(card, 0);
            }
        }
        // Client-side local stream quick mute card on Audio (works on every host).
        if (ControlCenterModel.AUDIO.equals(page.module) && o.streamMuteAvailable) {
            streamMuteShown = true;
            Entry muteEntry = StreamMenuCatalog.entry(Section.QUICK, Item.STREAM_MUTE,
                    R.string.stream_audio_mute,
                    o.streamAudioMuted ? R.drawable.ic_volume_off : R.drawable.ic_speaker,
                    o.streamAudioMuted);
            streamMuteCard = card(muteEntry, activity.getString(R.string.stream_audio_mute),
                    o.streamAudioMuted, null, capsShown);
            grid.addView(streamMuteCard);
            if (grid.getChildCount() == 1) view.setFirstAction(streamMuteCard);
        }
        // The PC's own monitors covered or not (Feature.PRIVACY_CURTAIN): each press goes on to the next way.
        if (ControlCenterModel.PC.equals(page.module) && o.privacyCurtainOffered) {
            privacyCurtainShown = true;
            boolean curtainActive = privacyCurtainActive(o);
            Entry curtainEntry = StreamMenuCatalog.entry(Section.HOST, Item.PRIVACY_CURTAIN,
                    R.string.stream_privacy_curtain,
                    curtainActive ? R.drawable.ic_visibility_off : R.drawable.ic_visibility,
                    curtainActive);
            privacyCurtainCard = ControlCenterCards.card(context, curtainEntry.icon,
                    activity.getString(R.string.stream_privacy_curtain),
                    privacyCurtainStateText(activity, o), curtainActive, null, capsShown, view.windowHeightDp());
            privacyCurtainCard.setEnabled(privacyCurtainEnabled(o));
            names.put(curtainEntry.item, activity.getString(R.string.stream_privacy_curtain));
            host.put(curtainEntry, privacyCurtainCard);
            privacyCurtainCard.setOnClickListener(pressed -> host.choose(curtainEntry));
            grid.addView(privacyCurtainCard);
            if (grid.getChildCount() == 1) view.setFirstAction(privacyCurtainCard);
        }
        if (grid.getChildCount() == 0) grid.setVisibility(View.GONE);
        // Client-side local stream volume slider directly on Audio (works on every host).
        if (ControlCenterModel.AUDIO.equals(page.module) && o.streamVolumeChange != null) {
            streamVolumeShown = true;
            addVolumeSlider(o);
        }
        if (ControlCenterModel.AUDIO.equals(page.module)) {
            addSoundDestinationCard();
        }
        if (ControlCenterModel.AUDIO.equals(page.module) && o.spatialSound != null) {
            spatialSoundNote = view.addNote(view.addGroup(), o.spatialSound, false);
        }
        // The PC has an update it can install from here (Feature.HOST_UPDATE).
        if (quick && o.hostUpdateVersion != null && !o.hostUpdateVersion.isEmpty()) {
            hostUpdateShown = o.hostUpdateVersion;
            Entry updateEntry = StreamMenuCatalog.action(Section.HOST, Item.UPDATE_HOST, R.string.host_menu_update, R.drawable.ic_download);
            MaterialButton update = view.addUpdateTile(
                    activity.getString(R.string.host_update_stream_action, o.hostUpdateVersion),
                    activity.getString(R.string.host_update_stream_detail));
            host.put(updateEntry, update);
            update.setOnClickListener(pressed -> host.choose(updateEntry));
        }
        addStatus(page, o, offered, status, labels);
        frameGenerationShown = frameGeneration(page.module, o);
        if (frameGenerationShown != null) StreamMenuFrameGeneration.addUnifiedRows(activity, view, host, o);
        if (ControlCenterModel.SPLIT.equals(page.module) && o.split != null) addSplit(o.split, capsShown);
        if (ControlCenterModel.PICTURE.equals(page.module) && o.encoderLoad != null) {
            encoderLoad = view.addNotice(R.drawable.ic_speed, activity.getString(R.string.hardware_gpu_encoder, o.encoderLoad));
        }
        if (ControlCenterModel.CLIPS.equals(page.module) && o.dvr != null) {
            dvrShown = o.dvr.structureKey();
            TextView[] dvrNotes = o.dvr.addNotes(view);
            dvrSaveNote = dvrNotes[0];
            dvrRecordNote = dvrNotes[1];
        }
        if (ControlCenterModel.CONTROLLER.equals(page.module) && o.players != null) {
            PlayerRows list = new PlayerRows(activity, o.players, new PlayerRows.Look() {
                @Override public void rebuild() { host.refresh(); }

                @Override public MaterialButton add(CharSequence title, CharSequence action) {
                    return view.addWideTile(R.drawable.ic_gamepad, title, action);
                }

                @Override public void write(MaterialButton line, CharSequence title, CharSequence action) {
                    ControlCenterPage.writeWideTile((TileGrid.Tile) line, title, action);
                }
            });
            players = list.count() == 0 ? null : list;
        }
        boolean showMonitorSwitch = ControlCenterModel.PICTURE.equals(page.module)
                && o.monitorDisplays != null && o.monitorDisplays.canSwitch();
        boolean showPadPresetRow = ControlCenterModel.CONTROLLER.equals(page.module) && o.padPresetSwitch != null;
        if (!below.isEmpty() || showPadPresetRow || showMonitorSwitch) {
            LinearLayout group = view.addRowGroup();
            if (showMonitorSwitch) {
                monitorSwitchShown = true;
                Entry displayEntry = StreamMenuCatalog.action(Section.DISPLAY, Item.SWITCH_DISPLAY,
                        R.string.stream_switch_display, R.drawable.ic_monitor);
                com.limelight.nativeapi.NativeDisplays.DisplayInfo active = o.monitorDisplays.current();
                String value = active != null ? active.shortLabel(activity) : null;
                monitorSwitchRow = view.addStatusRow(group,
                        activity.getString(R.string.stream_switch_display), value, null);
                host.put(displayEntry, monitorSwitchRow);
                monitorSwitchRow.setOnClickListener(pressed -> host.choose(displayEntry));
            }
            for (Entry entry : below) {
                MenuRow row = view.addStatusRow(group, activity.getString(entry.label), null, null);
                host.put(entry, row);
                row.setOnClickListener(pressed -> host.choose(entry));
            }
            if (showPadPresetRow) {
                padPresetRowShown = true;
                padPresetNameShown = o.activePadPresetName;
                MenuRow presetRow = view.addStatusRow(group,
                        activity.getString(R.string.pad_preset_switch_title), o.activePadPresetName, null);
                presetRow.setTag(R.string.pad_preset_switch_title);
                presetRow.setOnClickListener(pressed -> o.padPresetSwitch.run());
            }
        }
    }

    /**
     * The selected side shares the regular Leave and Quit game controls in the footer.
     * This keeps the same confirmation when the game is set to quit on leave.
     */
    private void addSplit(StreamMenu.Split split, boolean capsShown) {
        Entry players = StreamMenuCatalog.action(Section.HOST, Item.SPLIT_SELECTOR, R.string.split_screen_who_plays_where, R.drawable.ic_gamepad);
        MenuRow row = view.addStatusRow(view.addRowGroup(), activity.getString(R.string.split_screen_who_plays_where), null, null);
        host.put(players, row);
        row.setOnClickListener(pressed -> host.choose(players));
        StepSlider slider = com.limelight.SplitScreenSetup.shareSlider(context, split.share);
        slider.setPositionText(position -> split.shareText.apply(com.limelight.SplitScreenSetup.shareAt(position)));
        TextView shown = view.addSliderCard(activity.getString(R.string.split_screen_share), split.shareText.apply(split.share), slider);
        slider.setOnPositionChangeListener((bar, position) -> {
            int share = com.limelight.SplitScreenSetup.shareAt(position);
            shown.setText(split.shareText.apply(share));
            split.shareChange.accept(share);
        });
        LinearLayout sound = view.addRowGroup();
        MenuRow above = null;
        if (split.output != null) {
            above = addSplitSound(sound, Item.SPLIT_OUTPUT, R.string.split_screen_sound_output, R.drawable.ic_headphones, split.output);
        }
        MenuRow microphone = addSplitSound(sound, Item.SPLIT_MICROPHONE, R.string.stream_microphone, R.drawable.ic_mic, split.microphone);
        if (split.microphoneOn) above = microphone;
        else microphone.setEnabled(false);
        if (split.layoutLabel != 0) {
            TileGrid tiles = view.addCardGrid();
            Entry layout = StreamMenuCatalog.action(Section.HOST, Item.SPLIT_LAYOUT, split.layoutLabel, R.drawable.ic_split_screen);
            TileGrid.Tile across = card(layout, activity.getString(split.layoutLabel), null, null, capsShown);
            tiles.addView(across);
            // Down from the last active row reaches Layout before the footer.
            across.setId(View.generateViewId());
            (above == null ? slider : above).setNextFocusDownId(across.getId());
        }
    }

    /** The shown side's sound output or microphone, leading on to its choices. */
    private MenuRow addSplitSound(LinearLayout group, Item item, int label, int icon, String value) {
        Entry entry = StreamMenuCatalog.action(Section.HOST, item, label, icon);
        MenuRow row = view.addStatusRow(group, activity.getString(label), value, null);
        host.put(entry, row);
        row.setOnClickListener(pressed -> host.choose(entry));
        return row;
    }

    boolean addBitrate(Options o, Entry entry, String hotkey) {
        if (entry == null || (entry.item != Item.BITRATE && entry.item != Item.RATE_CHANGE)
                || o.bitrateKbps <= 0 || o.bitrateChange == null || bitrate != null) return false;
        bitrate = new StreamMenuBitrate(context, view, host, o, entry, hotkey);
        return true;
    }

    void refreshBitrate(Options o, boolean answered) {
        if (bitrate != null) bitrate.refresh(o, answered);
    }

    void showStartBitrate() {
        if (bitrate != null) bitrate.showStart();
    }

    private void addVolumeSlider(Options o) {
        if (volumeSlider != null || o.streamVolumeChange == null) return;
        StepSlider slider = new StepSlider(context);
        slider.setMax(100);
        slider.setKeyStep(5);
        int pct = Math.max(0, Math.min(100, o.streamVolumePct));
        slider.setPosition(pct);
        slider.setEnabled(o.streamVolumeSupported);
        slider.showValueAboveOnly();
        slider.setPositionText(pos -> activity.getString(R.string.stream_audio_volume_percent, pos));
        slider.setContentDescription(activity.getString(R.string.stream_audio_volume));
        TextView shown = view.addSliderCard(activity.getString(R.string.stream_audio_volume),
                volumeText(pct, o.streamAudioMuted, o.streamVolumeSupported), slider);
        slider.setOnPositionChangeListener((bar, position) -> {
            if (!bar.isEnabled()) return;
            o.streamVolumeChange.accept(position);
            boolean liveMuted = streamMuteCard != null && streamMuteCard.isChecked();
            boolean mutedAfter = position == 0 && liveMuted;
            shown.setText(volumeText(position, mutedAfter, true));
            if (position > 0 && liveMuted) {
                streamMuteCard.setChecked(false);
                streamMuteCard.setIconResource(R.drawable.ic_speaker);
                ControlCenterCards.write(streamMuteCard,
                        activity.getString(R.string.stream_audio_mute),
                        ControlCenterCards.switchState(activity, false));
            }
        });
        volumeSlider = slider;
        volumeShown = shown;
    }

    /**
     * "Next stream" card on Control Center -> Audio: edits the saved sound destination pair for
     * subsequent streams without touching the running stream.
     */
    private void addSoundDestinationCard() {
        view.addSection(R.string.sound_destination_next_stream);
        android.content.SharedPreferences prefs =
                android.preference.PreferenceManager.getDefaultSharedPreferences(context);
        View card = android.view.LayoutInflater.from(context)
                .inflate(R.layout.settings_preference_segments, null);
        android.content.res.Resources res = context.getResources();
        int pad = res.getDimensionPixelSize(R.dimen.nj_space_m);
        card.setPadding(pad, pad, pad, pad);
        TextView title = card.findViewById(android.R.id.title);
        if (title != null) title.setText(R.string.title_sound_destination);
        TextView summary = card.findViewById(android.R.id.summary);
        int current = com.limelight.preferences.SegmentedChoicePreference.readSoundDestination(prefs);
        CharSequence note = com.limelight.preferences.SegmentedChoicePreference.soundDestinationNote(context, prefs, false);
        if (summary != null) {
            if (note != null && note.length() > 0) {
                summary.setText(note);
                summary.setVisibility(View.VISIBLE);
            } else {
                summary.setVisibility(View.GONE);
            }
        }
        LinearLayout track = card.findViewById(R.id.segments_track);
        if (track != null) {
            CharSequence[] labels = res.getTextArray(R.array.sound_destination_names);
            com.limelight.preferences.SegmentedChoicePreference.bindTrack(context, track, labels, current, which -> {
                com.limelight.preferences.SegmentedChoicePreference.saveSoundDestination(prefs, which);
                if (summary != null) summary.setVisibility(View.GONE);
            });
        }
        LinearLayout tile = view.addSliderTile();
        tile.addView(card, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
    }

    private CharSequence volumeText(int pct, boolean muted, boolean gainSupported) {
        if (muted) {
            return activity.getString(R.string.stream_audio_muted);
        }
        if (!gainSupported) {
            return activity.getString(R.string.stream_audio_passthrough_volume);
        }
        return activity.getString(R.string.stream_audio_volume_percent, Math.max(0, Math.min(100, pct)));
    }

    static boolean privacyCurtainActive(Options o) {
        return o.privacyCurtainStatus != null
                && o.privacyCurtainStatus.acknowledged()
                && (o.privacyCurtainStatus.mode == com.limelight.nativeapi.NativePrivacyCurtain.Mode.BLANK
                    || o.privacyCurtainStatus.mode == com.limelight.nativeapi.NativePrivacyCurtain.Mode.POSTER);
    }

    static boolean privacyCurtainEnabled(Options o) {
        return !o.privacyCurtainBusy && (o.privacyCurtainStatus != null || o.privacyCurtainUnread);
    }

    static CharSequence privacyCurtainStateText(android.content.Context activity, Options o) {
        if (o.privacyCurtainStatus == null) {
            return activity.getString(o.privacyCurtainUnread
                    ? R.string.stream_privacy_curtain_unread
                    : R.string.stream_privacy_curtain_checking);
        }
        if (o.privacyCurtainStatus.emergencyDismissed) {
            return activity.getString(R.string.stream_privacy_curtain_dismissed);
        }
        if (o.privacyCurtainStatus.monitorsTotal > 0) {
            if (o.privacyCurtainStatus.monitorsCovered >= o.privacyCurtainStatus.monitorsTotal
                    && !privacyCurtainActive(o)) {
                return activity.getString(R.string.stream_privacy_curtain_unconfirmed);
            }
            return activity.getString(R.string.stream_privacy_curtain_count,
                    o.privacyCurtainStatus.monitorsCovered, o.privacyCurtainStatus.monitorsTotal);
        }
        if (privacyCurtainActive(o)) {
            return privacyCurtainModeLabel(activity, o.privacyCurtainStatus.mode);
        }
        com.limelight.nativeapi.NativePrivacyCurtain.Mode mode = o.privacyCurtainStatus.mode;
        if (mode == com.limelight.nativeapi.NativePrivacyCurtain.Mode.OFF
                && !o.privacyCurtainStatus.active
                && o.privacyCurtainStatus.monitorsCovered == 0) {
            return activity.getString(R.string.stream_privacy_curtain_off);
        }
        String failed = activity.getString(R.string.ws_files_state_failed);
        if (mode == com.limelight.nativeapi.NativePrivacyCurtain.Mode.BLANK
                || mode == com.limelight.nativeapi.NativePrivacyCurtain.Mode.POSTER) {
            return privacyCurtainModeLabel(activity, mode) + " · " + failed;
        }
        return activity.getString(R.string.stream_privacy_curtain_off) + " · " + failed;
    }

    /** Localized label for a {@link com.limelight.nativeapi.NativePrivacyCurtain.Mode}. */
    static String privacyCurtainModeLabel(android.content.Context ctx,
                                          com.limelight.nativeapi.NativePrivacyCurtain.Mode mode) {
        if (mode == null) return ctx.getString(R.string.stream_privacy_curtain_off);
        switch (mode) {
            case BLANK: return ctx.getString(R.string.stream_privacy_curtain_blank);
            case POSTER: return ctx.getString(R.string.stream_privacy_curtain_poster);
            case OFF:
            default:
                return ctx.getString(R.string.stream_privacy_curtain_off);
        }
    }

    /** Refreshes the local stream mute card and volume slider in place without rebuilding the Audio page. */
    void showLocalAudio(Options o, boolean sliding) {
        if (streamMuteCard != null) {
            streamMuteCard.setChecked(o.streamAudioMuted);
            streamMuteCard.setIconResource(o.streamAudioMuted ? R.drawable.ic_volume_off : R.drawable.ic_speaker);
            ControlCenterCards.write(streamMuteCard,
                    activity.getString(R.string.stream_audio_mute),
                    ControlCenterCards.switchState(activity, o.streamAudioMuted));
        }
        int pct = Math.max(0, Math.min(100, o.streamVolumePct));
        if (volumeSlider != null) {
            volumeSlider.setEnabled(o.streamVolumeSupported);
            if (!sliding) {
                volumeSlider.setPosition(pct);
            }
        }
        if (volumeShown != null && !sliding) {
            volumeShown.setText(volumeText(pct, o.streamAudioMuted, o.streamVolumeSupported));
        }
    }

    /** Refreshes the Privacy curtain card in place when the host's async status arrives or cycles. */
    void showPrivacyCurtain(Options o) {
        if (privacyCurtainCard == null) return;
        boolean active = privacyCurtainActive(o);
        privacyCurtainCard.setChecked(active);
        privacyCurtainCard.setEnabled(privacyCurtainEnabled(o));
        privacyCurtainCard.setIconResource(active ? R.drawable.ic_visibility_off : R.drawable.ic_visibility);
        ControlCenterCards.write(privacyCurtainCard,
                activity.getString(R.string.stream_privacy_curtain),
                privacyCurtainStateText(activity, o));
    }

    /** Refreshes the Switch display row value in place after a display switch completes. */
    void showMonitorSwitch(Options o) {
        if (monitorSwitchRow == null || o.monitorDisplays == null) return;
        com.limelight.nativeapi.NativeDisplays.DisplayInfo active = o.monitorDisplays.current();
        monitorSwitchRow.setValue(active != null ? active.shortLabel(activity) : null);
    }

    private TileGrid.Tile card(Entry entry, CharSequence name, Boolean on, String hotkey, boolean capsShown) {
        TileGrid.Tile card = ControlCenterCards.card(context, entry.icon, name,
                on == null ? null : ControlCenterCards.switchState(activity, on), on,
                hotkey == null ? null : hotkey.toUpperCase(Locale.ROOT), capsShown, view.windowHeightDp());
        names.put(entry.item, name);
        host.put(entry, card);
        card.setOnClickListener(pressed -> host.choose(entry));
        return card;
    }

    /** A switch's card shows its new state in place: amber and On, or plain and Off. */
    boolean refresh(Entry entry, MaterialButton button) {
        if (!(button instanceof TileGrid.Tile card) || !names.containsKey(entry.item) || entry.checked == null) return false;
        boolean on = Boolean.TRUE.equals(entry.checked);
        card.setChecked(on);
        card.setIconResource(entry.icon);
        ControlCenterCards.write(card, names.get(entry.item), ControlCenterCards.switchState(activity, on));
        return true;
    }

    // The bitrate's wide card and the rows with their values, under the cards: the same items, in the model's words.
    private void addStatus(ControlCenterModel.Page page, Options o, List<Entry> offered, List<StreamMenuModel.Cell> status,
                           Map<String, String> labels) {
        if (status.isEmpty()) return;
        // Its facts stand on the PC's own row where there is one.
        boolean nativeOffered = StreamMenuCatalog.find(offered, StreamMenuCatalog.id(Item.NATIVE_PAGE)) != null;
        LinearLayout group = view.addRowGroup();
        String facts = o.connection == null ? null : o.connection.summary(activity);
        for (StreamMenuModel.Cell cell : status) {
            Entry entry = StreamMenuCatalog.find(offered, cell.id);
            String value = null;
            // The stream's facts stand on the PC's own row where there is one, else on the overlay's: once in the menu.
            if (entry.item == Item.NATIVE_PAGE || (entry.item == Item.OVERLAY_PAGE && !nativeOffered)) value = facts;
            // The rate-change row opens the frame-rate dialog; a host without it only has the bitrate row (nightjar #134).
            else if (entry.item == Item.RATE_CHANGE && o.streamFps > 0) value = o.streamFps + " fps";
            else if (entry.item == Item.BITRATE && o.bitrateKbps > 0) value = BitrateSlider.text(activity, o.bitrateKbps);
            MenuRow row = view.addStatusRow(group, name(entry, labels), value,
                    cell.hotkey == null ? null : cell.hotkey.toUpperCase(Locale.ROOT));
            host.put(entry, row);
            row.setOnClickListener(pressed -> host.choose(entry));
            cells[page.cards.indexOf(cell)] = row;
        }
    }

    /** The stream's bitrate while the page is open: the slider and the bitrate row show it, without sending anything. */
    void showBitrate(int kbps, boolean usable) {
        if (bitrate != null) bitrate.showRate(kbps, usable);
    }

    /** The encoder's load as the PC says it now. */
    void showEncoderLoad(String percent) {
        if (encoderLoad != null && percent != null) encoderLoad.setText(activity.getString(R.string.hardware_gpu_encoder, percent));
    }

    /** Whether the rendered Clips page already matches {@code dvr}'s structural layout. */
    boolean dvrStructureMatches(StreamMenuDvrSection dvr) {
        String wanted = dvr != null ? dvr.structureKey() : null;
        return java.util.Objects.equals(wanted, dvrShown);
    }

    /** Updates the retained Instant Replay note labels in place without rebuilding the page. */
    void showDvr(StreamMenuDvrSection dvr) {
        if (dvr == null || (dvrSaveNote == null && dvrRecordNote == null)) return;
        StreamMenuDvrSection.Row[] dvrRows = dvr.rows();
        setNoteTextIfChanged(dvrSaveNote, dvrRows[0].detail);
        setNoteTextIfChanged(dvrRecordNote, dvrRows[1].detail);
    }

    private static void setNoteTextIfChanged(TextView view, String text) {
        if (view != null && text != null && !android.text.TextUtils.equals(view.getText(), text)) {
            view.setText(text);
        }
    }
}
