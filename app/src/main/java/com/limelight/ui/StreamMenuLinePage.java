/**
 * The stream menu's first page for {@link StreamMenu}: which of the stream's controls stand in the Control Center's one row
 * ({@link ControlCenterLine}) and what the line over it says of the stream ({@link ControlCenterPill}). Everything nightjar-policy puts on
 * a first page is there, with the sound, a screenshot and the clipboard beside it where the stream has them; a narrow window leaves the
 * last of them behind More. Its Picture tile turns the row into one slider for the bitrate over the running game, with Auto, the PC's
 * generated frames and an Undo that brings back what was set when it was opened.
 */
package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.os.BatteryManager;
import android.text.TextUtils;
import android.view.View;
import android.widget.TextView;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.console.ConnectionInfo;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.StreamMenu.Entry;
import com.limelight.ui.StreamMenu.Item;
import com.limelight.ui.StreamMenu.Options;
import com.limelight.ui.StreamMenu.Section;
import com.limelight.ui.StreamMenuModel.LiveBitrate;

import java.util.ArrayList;
import java.util.EnumMap;
import java.util.EnumSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

final class StreamMenuLinePage {
    /** How much a tile is needed: what has no place stays behind More, which always has its own. */
    private static final int MORE = 120, RESUME = 110, ALWAYS = 100, MICROPHONE = 90, OVERLAY = 70, SCREENSHOT = 50, KEYBOARD = 40, PAUSE = 35, OTHER = 30, CLIPBOARD = 20;

    private final Activity activity;
    private final Context context;
    private final ControlCenterDock dock;
    private final StreamMenuModulePage.Host host;
    private final Runnable diagnostics, done;
    // The switches of the row and their short names, for a change in place.
    private final Map<Item, TileGrid.Tile> tiles = new EnumMap<>(Item.class);
    private Map<String, String> buttons, labels;
    private Entry reconnect;
    private boolean caps;
    private String shape;
    private TextView problems, launchNotice, audioNote;
    private TileGrid.Tile sound, picture, auto, frames, undo;
    private MaterialButton leave;
    private ControlCenterTrack track;
    private boolean pyroWave;
    // What was set as the slider opened, for Undo.
    private int startKbps;
    private LiveBitrate startMode = LiveBitrate.MANUAL;
    private Boolean startFrames;

    /** {@code diagnostics} opens the overlay's page, {@code done} leaves the slider for the row. */
    StreamMenuLinePage(Activity activity, ControlCenterDock dock, StreamMenuModulePage.Host host, Runnable diagnostics, Runnable done) {
        this.activity = activity;
        this.context = dock.getContext();
        this.dock = dock;
        this.host = host;
        this.diagnostics = diagnostics;
        this.done = done;
    }

    void clear() {
        tiles.clear();
        reconnect = null;
        shape = null;
        problems = launchNotice = audioNote = null;
        sound = picture = auto = frames = undo = null;
        leave = null;
        track = null;
    }

    TextView problems() {
        return problems;
    }

    TextView launchNotice() {
        return launchNotice;
    }

    TextView audioNote() {
        return audioNote;
    }

    /** The bitrate's slider while the row is that; null on the row of tiles. */
    StepSlider slider() {
        return track == null ? null : track.slider;
    }

    /** The slider and its steps; null on the row of tiles. */
    ControlCenterTrack track() {
        return track;
    }

    // What the page was built from besides the items on offer: a refresh draws it again only when this changed.
    private static String shape(Options o) {
        return o.screenshotAvailable + "|" + o.streamMuteAvailable + "|" + unread(o) + "|" + o.problems + "|" + o.launchNotice
                + "|" + editable(o) + "|" + generates(o);
    }

    private static boolean unread(Options o) {
        return o.role == NvApp.Role.STREAM && o.hostAudioUnread;
    }

    /** Whether the bitrate can be set from here: else the Picture tile opens the module's page. */
    static boolean editable(Options o) {
        return o.bitrateKbps > 0 && o.bitrateChange != null;
    }

    private static boolean generates(Options o) {
        return o.role == NvApp.Role.STREAM && o.frameGeneration != null && o.frameGeneration.shown() && o.frameGeneration.canChange();
    }

    /** Whether the page showing now has the tiles and lines this stream calls for. */
    boolean matches(Options o) {
        return shape(o).equals(shape);
    }

    private void begin(Options o, List<Entry> offered, ControlCenterModel.Dock model, Map<String, String> labels, boolean caps) {
        this.buttons = model.buttons;
        this.labels = labels;
        this.caps = caps;
        shape = shape(o);
        reconnect = StreamMenuCatalog.find(offered, StreamMenuCatalog.id(Item.RECONNECT));
        android.widget.LinearLayout notes = dock.line().pill.notes;
        if (o.problems != null) problems = ControlCenterCards.problem(context, notes, o.problems);
        if (!TextUtils.isEmpty(o.launchNotice)) launchNotice = ControlCenterCards.notice(context, notes, R.drawable.ic_info, o.launchNotice);
        if (unread(o)) audioNote = ControlCenterCards.notice(context, notes, R.drawable.ic_info, activity.getString(R.string.stream_audio_unread));
        MaterialButton facts = dock.line().pill.facts;
        if (o.mediaStream()) {
            facts.setOnClickListener(pressed -> {
                Haptics.feedback(pressed, Haptics.Event.CONFIRM);
                diagnostics.run();
            });
        } else {
            facts.setClickable(false);
            facts.setFocusable(false);
        }
    }

    // An entry the policy has a place for in this stream's menu: a later feature the PC does not name has none.
    private static Entry known(List<Entry> offered, ControlCenterModel.Dock model, Item item) {
        String id = StreamMenuCatalog.id(item);
        return model.moduleOf(id) == null ? null : StreamMenuCatalog.find(offered, id);
    }

    private static Entry known(List<Entry> offered, ControlCenterModel.Dock model, Item item, Item other) {
        Entry entry = known(offered, model, item);
        return entry != null ? entry : known(offered, model, other);
    }

    /** The row: what is switched in a moment before Return to stream, what leads on after it. The ways out follow. */
    void render(Options o, List<Entry> offered, ControlCenterModel.Dock model, Map<String, String> labels, boolean caps) {
        begin(o, offered, model, labels, caps);
        Entry keyboard = known(offered, model, Item.KEYBOARD, Item.PC_KEYBOARD), overlay = known(offered, model, Item.OVERLAY),
                microphone = known(offered, model, Item.MICROPHONE), resume = known(offered, model, Item.RESUME_GAME),
                pause = known(offered, model, Item.SUSPEND_GAME), clipboard = known(offered, model, Item.CLIPBOARD_SEND),
                rate = known(offered, model, Item.RATE_CHANGE, Item.BITRATE);
        Set<Item> placed = EnumSet.noneOf(Item.class);
        for (Entry entry : new Entry[] {keyboard, overlay, microphone, resume, pause, rate}) if (entry != null) placed.add(entry.item);
        // A stream with little of its own has what the policy puts there instead.
        for (StreamMenuModel.Cell cell : model.primary) {
            Entry entry = StreamMenuCatalog.find(offered, cell.id);
            if (entry != null && placed.add(entry.item)) before(entry, OTHER);
        }
        if (clipboard != null) before(pause, PAUSE);
        before(keyboard, KEYBOARD);
        if (o.screenshotAvailable) before(StreamMenuCatalog.action(Section.QUICK, Item.SCREENSHOT, R.string.stream_screenshot, R.drawable.ic_camera), SCREENSHOT);
        before(overlay, OVERLAY);
        before(microphone, MICROPHONE);
        if (o.streamMuteAvailable) {
            sound = before(StreamMenuCatalog.entry(Section.QUICK, Item.STREAM_MUTE, R.string.settings_quick_sound, R.drawable.ic_speaker, o.streamAudioMuted), ALWAYS);
        }
        // A game that waits paused comes first, beside the way back to it; the picture and the rest keep their places.
        before(resume, RESUME);
        if (rate != null || model.page(ControlCenterModel.PICTURE) != null) {
            Entry entry = StreamMenuCatalog.action(rate == null ? Section.DISPLAY : rate.section, rate == null ? Item.PICTURE : rate.item,
                    R.string.control_center_picture, R.drawable.ic_picture);
            picture = tile(entry, activity.getString(R.string.control_center_picture));
            dock.line().addEnd(picture, ALWAYS);
        }
        after(clipboard != null ? clipboard : pause, clipboard != null ? CLIPBOARD : PAUSE);
        after(StreamMenuCatalog.action(Section.QUICK, Item.MORE, R.string.stream_tile_more, R.drawable.ic_glass_more), MORE);
        refresh(o);
    }

    private TileGrid.Tile before(Entry entry, int rank) {
        if (entry == null) return null;
        TileGrid.Tile tile = tile(entry, name(entry));
        dock.line().addStart(tile, rank);
        return tile;
    }

    private void after(Entry entry, int rank) {
        if (entry != null) dock.line().addEnd(tile(entry, name(entry)), rank);
    }

    // The short words both apps share, or this client's own where the policy names no tile.
    private CharSequence name(Entry entry) {
        String id = StreamMenuCatalog.id(entry.item);
        return labels.containsKey(id) ? StreamMenuCatalog.label(activity, labels, id) : activity.getString(entry.label);
    }

    private TileGrid.Tile tile(Entry entry, CharSequence name) {
        TileGrid.Tile tile = ControlCenterCards.stacked(context, entry.icon, name,
                entry.checked == null ? null : ControlCenterCards.switchState(activity, entry.checked), entry.checked,
                StreamMenuCatalog.footerHotkey(buttons, entry.item), caps);
        tiles.put(entry.item, tile);
        host.put(entry, tile);
        tile.setOnClickListener(pressed -> host.choose(entry));
        return tile;
    }

    /** A switch's tile shows its new state in place. */
    boolean refresh(Entry entry, MaterialButton button) {
        TileGrid.Tile tile = tiles.get(entry.item);
        if (tile == null || tile != button || entry.checked == null) return false;
        tile.setChecked(entry.checked);
        tile.setIconResource(entry.icon);
        ControlCenterCards.write(tile, tile.label(), ControlCenterCards.switchState(activity, entry.checked));
        return true;
    }

    /** What the stream says now, on the tiles that show a value and in the line over them. */
    void refresh(Options o) {
        if (dock.line() == null) return;
        if (sound != null) {
            CharSequence state = volume(activity, o);
            sound.setChecked(o.streamAudioMuted);
            sound.setIconResource(o.streamAudioMuted ? R.drawable.ic_volume_off : R.drawable.ic_speaker);
            ControlCenterCards.write(sound, sound.label(), state);
            // The switch is the mute: on, the sound is off.
            sound.setSaid(sound.label() + ", " + state + ", " + activity.getString(R.string.stream_audio_mute));
        }
        if (picture != null) ControlCenterCards.write(picture, picture.label(), rate(activity, o));
        if (track != null) showBitrate(o);
        showPill(o);
    }

    /** The volume of the stream on this device, or that it is muted. */
    static CharSequence volume(Context context, Options o) {
        if (o.streamAudioMuted) return context.getString(R.string.stream_audio_muted);
        return context.getString(R.string.stream_audio_volume_percent, Math.max(0, Math.min(100, o.streamVolumePct)));
    }

    /** The bitrate, or that Auto chooses it; null while neither is known. */
    static CharSequence rate(Context context, Options o) {
        return o.automaticBitrateOn ? context.getString(R.string.bitrate_mode_auto) : o.bitrateKbps > 0 ? BitrateSlider.text(context, o.bitrateKbps) : null;
    }

    private void showPill(Options o) {
        ControlCenterPill pill = dock.line().pill;
        String[] header = StreamMenuCatalog.header(activity, o);
        List<String> details = new ArrayList<>(), said = new ArrayList<>();
        ControlCenterPill.Health health;
        String word = header[0];
        said.add(header[0]);
        if (!o.mediaStream()) {
            health = ControlCenterPill.Health.NONE;
            if (header[1] != null) details.add(header[1]);
        } else {
            boolean starting = o.videoFormat == 0 || o.streamWidth <= 0;
            health = o.problems != null ? ControlCenterPill.Health.STRUGGLING : starting ? ControlCenterPill.Health.STARTING : ControlCenterPill.Health.GOOD;
            word = activity.getString(o.problems != null ? R.string.overlay_health_fair : starting ? R.string.overlay_health_unknown : R.string.overlay_health_good);
            said.add(word);
            if (!starting && o.streamFps > 0) details.add(o.streamFps + " fps");
            if (o.connection != null && o.connection.rttMs >= 0) details.add(o.connection.rttMs + " ms");
            if (!starting) details.add(ConnectionInfo.codec(o.videoFormat));
        }
        if (header[1] != null) said.add(header[1]);
        String battery = battery();
        if (battery != null) {
            details.add(battery);
            said.add(battery);
        }
        pill.show(health, word, details, String.join(", ", said));
        showFix(o, pill);
    }

    /** This device's battery, or null for one that has none or does not say. */
    private String battery() {
        if (StreamMenuCatalog.television(context)) return null;
        BatteryManager battery = (BatteryManager) activity.getSystemService(Context.BATTERY_SERVICE);
        int percent = battery == null ? 0 : battery.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY);
        return percent <= 0 || percent > 100 ? null : activity.getString(R.string.control_center_battery, percent);
    }

    // While something is wrong, the one thing that helps: the PC says when that is connecting again, else Auto where it is off.
    private void showFix(Options o, ControlCenterPill pill) {
        boolean again = o.problems != null && o.problemsReconnect && reconnect != null;
        boolean automatic = o.problems != null && !again && StreamMenuCatalog.canAuto(o) && !o.automaticBitrateOn && o.bitrateModeChange != null;
        String label = again ? activity.getString(reconnect.label) : automatic ? activity.getString(R.string.control_center_auto_bitrate) : null;
        MaterialButton shown = pill.fix();
        if (label == null ? shown == null : shown != null && label.contentEquals(shown.getText())) return;
        boolean focused = shown != null && shown.hasFocus();
        MaterialButton fix = pill.setFix(label);
        if (focused && fix == null) (pill.facts.isFocusable() ? pill.facts : dock.line().middle()).requestFocus();
        if (fix != null) {
            Entry way = reconnect;
            fix.setOnClickListener(pressed -> {
                if (again) {
                    host.choose(way);
                    return;
                }
                Haptics.feedback(pressed, Haptics.Event.CONFIRM);
                choose(LiveBitrate.AUTO);
            });
        }
        dock.fitLine();
    }

    // A busy PC can refuse: what is shown is always read back.
    private void choose(LiveBitrate mode) {
        Options now = host.current();
        if (now.bitrateModeChange != null) now.bitrateModeChange.accept(mode);
        refresh(host.current());
    }

    private static LiveBitrate mode(Options o) {
        return o.automaticBitrateOn ? LiveBitrate.AUTO : o.keepBitrateOn ? LiveBitrate.KEEP : LiveBitrate.MANUAL;
    }

    /** Remembers what is set now: Undo brings it back. */
    void remember(Options o) {
        startKbps = o.bitrateKbps;
        startMode = mode(o);
        startFrames = generates(o) ? o.frameGeneration.on() : null;
    }

    /** The row as one slider for the bitrate, with what sets the picture without a page before it, and Undo and Done after it. */
    void renderPicture(Options o, List<Entry> offered, ControlCenterModel.Dock model, Map<String, String> labels, boolean caps) {
        begin(o, offered, model, labels, caps);
        ControlCenterLine line = dock.line();
        pyroWave = o.bitratePyroWave;
        StepSlider slider = BitrateSlider.inline(context, o.bitrateKbps, pyroWave, text -> {
            track.value.setText(text);
            showUndo(host.current());
        }, o.bitrateChange);
        BitrateSlider.limit(slider, o.bitrateLimitKbps);
        track = new ControlCenterTrack(context, activity.getString(R.string.stream_bitrate), slider);
        track.value.setText(BitrateSlider.text(context, o.bitrateKbps));
        line.setMiddle(track, true);
        if (StreamMenuCatalog.canAuto(o) && o.bitrateModeChange != null) {
            // One word beside the bitrate it is for; a screen reader hears what it does.
            auto = chip(StreamMenuCatalog.entry(Section.QUALITY, Item.AUTOMATIC_BITRATE, R.string.bitrate_mode_auto, R.drawable.ic_speed, o.automaticBitrateOn),
                    () -> choose(host.current().automaticBitrateOn ? LiveBitrate.MANUAL : LiveBitrate.AUTO));
            auto.setSaid(activity.getString(R.string.control_center_auto_bitrate));
        }
        if (generates(o)) {
            frames = chip(StreamMenuCatalog.entry(Section.QUALITY, Item.FRAME_GENERATION, R.string.frame_generation_menu_title, R.drawable.ic_view_rows, o.frameGeneration.on()),
                    () -> {
                        host.current().frameGeneration.toggle();
                        refresh(host.current());
                    });
        }
        undo = ControlCenterCards.stacked(context, R.drawable.ic_pad_undo, activity.getString(R.string.stream_tip_undo), null, null, "X", caps);
        undo.setOnClickListener(pressed -> undo());
        line.addExit(undo);
        leave = ControlCenterCards.primary(context, line, activity.getString(R.string.pad_edit_done), caps ? "B" : null);
        leave.setOnClickListener(pressed -> done.run());
        line.addExit(leave);
        dock.page().setFirstAction(leave);
        refresh(o);
        dock.fitLine();
    }

    private TileGrid.Tile chip(Entry entry, Runnable toggle) {
        TileGrid.Tile tile = tile(entry, activity.getString(entry.label));
        tile.setHotkey(null);
        tile.setOnClickListener(pressed -> {
            Haptics.feedback(pressed, Haptics.Event.TOGGLE);
            toggle.run();
        });
        dock.line().addStart(tile, ALWAYS);
        return tile;
    }

    /** The slider where it can be moved, else what decides in its place. */
    void focusSlider() {
        if (track == null || track.isInTouchMode()) return;
        if (track.slider.isEnabled()) track.slider.requestFocus();
        else if (auto != null) auto.requestFocus();
    }

    /** The stream's bitrate while the slider shows, without sending anything. */
    void showBitrate(int kbps, boolean usable) {
        if (kbps <= 0) return;
        if (picture != null && !host.current().automaticBitrateOn) ControlCenterCards.write(picture, picture.label(), BitrateSlider.text(context, kbps));
        if (track == null) return;
        BitrateSlider.moveTo(track.slider, kbps, pyroWave);
        track.value.setText(BitrateSlider.text(context, kbps));
        use(usable && !host.current().automaticBitrateOn);
        showUndo(host.current());
    }

    private void showBitrate(Options o) {
        if (auto != null) write(auto, o.automaticBitrateOn);
        if (frames != null) write(frames, o.frameGeneration != null && o.frameGeneration.on());
        // A step still under the player's finger or waiting to be sent is newer than what the stream says.
        if (o.bitrateKbps > 0 && (o.automaticBitrateOn || !BitrateSlider.editing(track.slider))) {
            BitrateSlider.moveTo(track.slider, o.bitrateKbps, pyroWave);
            track.value.setText(BitrateSlider.text(context, o.bitrateKbps));
        }
        use(!o.automaticBitrateOn && !o.bitrateWaiting);
        showUndo(o);
    }

    private void write(TileGrid.Tile tile, boolean on) {
        tile.setChecked(on);
        ControlCenterCards.write(tile, tile.label(), ControlCenterCards.switchState(activity, on));
    }

    private void use(boolean usable) {
        boolean held = track.hasFocus();
        track.setUsable(usable);
        if (held && !usable && auto != null) auto.requestFocus();
    }

    private boolean changed(Options o) {
        if (startFrames != null && o.frameGeneration != null && o.frameGeneration.on() != startFrames) return true;
        if (mode(o) != startMode) return true;
        return startMode != LiveBitrate.AUTO && track.slider.getPosition() != BitrateSlider.progress(startKbps, pyroWave);
    }

    private void showUndo(Options o) {
        if (undo == null) return;
        boolean now = changed(o);
        if (!now && undo.hasFocus()) focusSlider();
        undo.setEnabled(now);
        // Left and Right are the slider's own, so Down leads on to what stands after it.
        track.slider.setNextFocusDownId((now || leave == null ? undo : leave).getId());
    }

    /** Brings back what was set as the slider opened. False with nothing to bring back. */
    boolean undo() {
        Options o = host.current();
        if (track == null || !changed(o)) return false;
        Haptics.feedback(track, Haptics.Event.CONFIRM);
        if (startFrames != null && o.frameGeneration != null) {
            o.frameGeneration.setEnabled(startFrames);
            if (frames != null) write(frames, o.frameGeneration.on());
        }
        if (startMode == LiveBitrate.AUTO) {
            BitrateSlider.moveTo(track.slider, o.bitrateKbps, pyroWave);
            choose(LiveBitrate.AUTO);
        } else {
            if (o.automaticBitrateOn) choose(LiveBitrate.MANUAL);
            BitrateSlider.moveTo(track.slider, startKbps, pyroWave);
            int kbps = host.current().bitrateKbps == startKbps ? startKbps : host.current().bitrateChange.applyAsInt(startKbps);
            BitrateSlider.moveTo(track.slider, kbps, pyroWave);
            track.value.setText(BitrateSlider.text(context, kbps));
            if (mode(host.current()) != startMode) choose(startMode);
            showUndo(host.current());
        }
        if (!undo.isEnabled()) focusSlider();
        return true;
    }

    /** The first page's tile for an item, only while it has the room to show it. */
    boolean shows(View tile) {
        return tile != null && tile.getVisibility() == View.VISIBLE;
    }
}
