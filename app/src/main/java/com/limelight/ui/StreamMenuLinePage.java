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
import android.content.Intent;
import android.content.IntentFilter;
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
import com.limelight.utils.UiHelper;

import java.util.ArrayList;
import java.util.EnumMap;
import java.util.EnumSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

final class StreamMenuLinePage {
    /** How much a tile is needed: what has no place stays behind More, which always has its own. */
    private static final int MORE = 120, RESUME = 110, ALWAYS = 100, MICROPHONE = 90, OVERLAY = 70, SCREENSHOT = 50, KEYBOARD = 40, PAUSE = 35, OTHER = 30, CLIPBOARD = 20;

    /** How long a reading of the battery counts: each one asks the system, and the line is drawn again far more often than it changes. */
    static final long BATTERY_MS = 30_000;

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
    private List<String> pinned = List.of();
    private TextView problems, launchNotice, audioNote;
    private TileGrid.Tile sound, picture, auto, frames, undo;
    private MaterialButton leave;
    private ControlCenterTrack track;
    private boolean pyroWave;
    // What was set as the slider opened, for Undo, and whether a rate was sent since.
    private int startKbps;
    private LiveBitrate startMode = LiveBitrate.MANUAL;
    private Boolean startFrames;
    private boolean sent;
    // What was asked for here and is still on its way: shown in place of what the stream still says. 0 and null for nothing.
    private int askedKbps;
    private Boolean askedAuto;
    private int batteryPercent;
    private long batteryRead;
    // The stream as last read: a step under the finger asks for no new reading.
    private Options seen;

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
        if (track != null) BitrateSlider.close(track.slider);
        tiles.clear();
        reconnect = null;
        shape = null;
        pinned = List.of();
        problems = launchNotice = audioNote = null;
        sound = picture = auto = frames = undo = null;
        leave = null;
        track = null;
    }

    /**
     * The slider is left: a step that still waits to settle is sent now, or dropped where the menu goes by itself. Nothing of the slider
     * comes after this. True when something was sent.
     */
    boolean leave(boolean send) {
        if (track == null) return false;
        boolean flushed = send && BitrateSlider.flush(track.slider);
        if (track != null) BitrateSlider.close(track.slider);
        return flushed;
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
    private String shape(Options o) {
        return (pinned.contains("privacy_curtain") && o.privacyCurtainOffered) + "|"
                + (pinned.contains("monitor_switch") && o.monitorDisplays != null && o.monitorDisplays.canSwitch()) + "|"
                + (pinned.contains("record") && o.dvr != null && o.dvr.recording()) + "|" + o.screenshotAvailable + "|" + o.streamMuteAvailable + "|" + unread(o) + "|" + o.problems + "|" + o.launchNotice
                + "|" + editable(o) + "|" + generates(o) + (track == null ? "" : "|" + switchesAuto(o) + "|" + o.bitrateLimitKbps + "|" + o.bitratePyroWave);
    }

    private static boolean switchesAuto(Options o) {
        return StreamMenuCatalog.canAuto(o) && o.bitrateModeChange != null;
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
    void render(Options o, List<Entry> offered, ControlCenterModel.Dock model, Map<String, String> labels, boolean caps,
                ControlCenterFavorites favorites) {
        if (favorites != null && !favorites.automatic) pinned = favorites.pins;
        begin(o, offered, model, labels, caps);
        if (favorites != null && !favorites.automatic) {
            pins(o, offered, model, favorites);
            after(StreamMenuCatalog.action(Section.QUICK, Item.MORE, R.string.stream_tile_more, R.drawable.ic_glass_more), MORE);
            refresh(o);
            return;
        }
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

    private void pins(Options o, List<Entry> offered, ControlCenterModel.Dock model, ControlCenterFavorites favorites) {
        dock.line().ordered = true;
        List<Entry> visible = new ArrayList<>();
        for (String id : favorites.pins) {
            Entry entry = switch (id) {
                case "screenshot" -> o.screenshotAvailable
                        ? StreamMenuCatalog.action(Section.QUICK, Item.SCREENSHOT, R.string.stream_screenshot, R.drawable.ic_camera) : null;
                case "mute_audio" -> o.streamMuteAvailable
                        ? StreamMenuCatalog.entry(Section.QUICK, Item.STREAM_MUTE, R.string.settings_quick_sound, R.drawable.ic_speaker, o.streamAudioMuted) : null;
                case "monitor_switch" -> o.monitorDisplays != null && o.monitorDisplays.canSwitch()
                        ? StreamMenuCatalog.action(Section.DISPLAY, Item.SWITCH_DISPLAY, R.string.stream_switch_display, R.drawable.ic_monitor) : null;
                case "privacy_curtain" -> o.privacyCurtainOffered
                        ? StreamMenuCatalog.entry(Section.HOST, Item.PRIVACY_CURTAIN, R.string.stream_privacy_curtain,
                                R.drawable.ic_visibility, StreamMenuModulePage.privacyCurtainActive(o)) : null;
                case "bitrate" -> known(offered, model, Item.RATE_CHANGE, Item.BITRATE);
                case "picture" -> model.page(ControlCenterModel.PICTURE) != null
                        ? StreamMenuCatalog.action(Section.DISPLAY, Item.PICTURE, R.string.control_center_picture, R.drawable.ic_picture) : null;
                default -> model.moduleOf(id) == null ? null : StreamMenuCatalog.find(offered, id);
            };
            if (entry != null) visible.add(entry);
        }
        int start = Math.min(visible.size(), (visible.size() + model.footer.size() + 1) / 2);
        for (int i = 0; i < visible.size(); i++) {
            Entry entry = visible.get(i);
            TileGrid.Tile tile = tile(entry, name(entry));
            if (entry.item == Item.STREAM_MUTE) sound = tile;
            if (i < start) dock.line().addStart(tile, ALWAYS - i);
            else dock.line().addEnd(tile, ALWAYS - i);
        }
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
        see(o);
        if (sound != null) {
            CharSequence state = volume(activity, o);
            sound.setChecked(o.streamAudioMuted);
            sound.setIconResource(o.streamAudioMuted ? R.drawable.ic_volume_off : R.drawable.ic_speaker);
            ControlCenterCards.write(sound, sound.label(), state);
            // The switch is the mute: on, the sound is off.
            sound.setSaid(sound.label() + ", " + state + ", " + activity.getString(R.string.stream_audio_mute));
        }
        TileGrid.Tile curtain = tiles.get(Item.PRIVACY_CURTAIN);
        if (curtain != null) {
            boolean active = StreamMenuModulePage.privacyCurtainActive(o);
            curtain.setEnabled(StreamMenuModulePage.privacyCurtainEnabled(o));
            curtain.setChecked(active);
            curtain.setIconResource(active ? R.drawable.ic_visibility_off : R.drawable.ic_visibility);
            CharSequence coverage = StreamMenuModulePage.privacyCurtainStateText(activity, o);
            ControlCenterCards.write(curtain, curtain.label(), coverage);
            curtain.setSaid(curtain.label() + ", " + coverage);
        }
        if (picture != null) ControlCenterCards.write(picture, picture.label(), rate(o));
        if (track != null) showBitrate(o);
        showPill(o);
    }

    /** The volume of the stream on this device, or that it is muted. */
    static CharSequence volume(Context context, Options o) {
        if (o.streamAudioMuted) return context.getString(R.string.stream_audio_muted);
        return context.getString(R.string.stream_audio_volume_percent, Math.max(0, Math.min(100, o.streamVolumePct)));
    }

    /** The bitrate, or that Auto chooses it; null while neither is known. */
    CharSequence rate(Options o) {
        return auto(o) ? activity.getString(R.string.bitrate_mode_auto) : kbps(o) > 0 ? BitrateSlider.text(context, kbps(o)) : null;
    }

    /** Reads the stream: once nothing asked for is on its way any more, what it says counts again. */
    void see(Options o) {
        seen = o;
        if (o.bitrateBusy) return;
        askedKbps = 0;
        askedAuto = null;
    }

    private int kbps(Options o) {
        return askedKbps > 0 ? askedKbps : o.bitrateKbps;
    }

    private boolean auto(Options o) {
        return askedAuto != null ? askedAuto : o.automaticBitrateOn;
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
            health = health(o, starting);
            word = activity.getString(switch (health) {
                case GOOD -> R.string.overlay_health_good;
                case FAIR -> R.string.overlay_health_fair;
                case STRUGGLING -> R.string.overlay_health_poor;
                default -> R.string.overlay_health_unknown;
            });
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

    // The overlay's judgement, not the notes over the line: a muted sound or a missing controller is no weak stream.
    private static ControlCenterPill.Health health(Options o, boolean starting) {
        if (o.pictureGone) return ControlCenterPill.Health.STRUGGLING;
        if (starting) return ControlCenterPill.Health.STARTING;
        return switch (o.health) {
            case UNKNOWN -> ControlCenterPill.Health.STARTING;
            case GOOD -> ControlCenterPill.Health.GOOD;
            case FAIR -> ControlCenterPill.Health.FAIR;
            case POOR -> ControlCenterPill.Health.STRUGGLING;
        };
    }

    /** This device's battery, or null for one that has none or does not say. */
    private String battery() {
        if (StreamMenuCatalog.television(context)) return null;
        long now = android.os.SystemClock.elapsedRealtime();
        if (batteryRead == 0 || now - batteryRead >= BATTERY_MS) {
            batteryRead = now;
            batteryPercent = UiHelper.batteryPercent(activity.registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED)));
        }
        return batteryPercent < 0 ? null : activity.getString(R.string.control_center_battery, batteryPercent);
    }

    // The one thing that helps: connecting again where the PC says so, else Auto where it is off and the stream measures poor.
    private void showFix(Options o, ControlCenterPill pill) {
        boolean again = o.problems != null && o.problemsReconnect && reconnect != null;
        boolean automatic = !again && o.mediaStream() && !o.pictureGone
                && o.health == com.limelight.binding.video.PerformanceOverlay.Health.POOR && switchesAuto(o) && !auto(o);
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
                choose(true);
            });
        }
        dock.fitLine();
    }

    // A busy PC can refuse: what is shown is always read back. While an Undo waits for its turn this takes its place instead.
    private void choose(boolean automatic) {
        Options now = host.current();
        if (now.bitrateModeChange != null) now.bitrateModeChange.accept(automatic ? LiveBitrate.AUTO : LiveBitrate.MANUAL);
        if (askedAuto != null) {
            askedAuto = automatic;
            if (automatic) askedKbps = 0;
        }
        refresh(host.current());
    }

    // Answers the rate the slider is to show, as Options.bitrateChange does.
    private int send(int kbps) {
        Options before = host.current();
        int applied = before.bitrateChange.applyAsInt(kbps);
        sent = true;
        Options now = host.current();
        // Refused because one before it is still on its way: that one stays what was asked for.
        boolean refused = before.bitrateBusy && applied != kbps && applied == before.bitrateKbps;
        if (now.bitrateBusy && !refused) askedKbps = applied;
        see(now);
        return askedKbps > 0 ? askedKbps : applied;
    }

    private LiveBitrate mode(Options o) {
        return auto(o) ? LiveBitrate.AUTO : o.keepBitrateOn ? LiveBitrate.KEEP : LiveBitrate.MANUAL;
    }

    /** Remembers what is set now: Undo brings it back. */
    void remember(Options o) {
        see(o);
        startKbps = kbps(o);
        startMode = mode(o);
        startFrames = generates(o) ? o.frameGeneration.on() : null;
        sent = false;
    }

    /** The row as one slider for the bitrate, with what sets the picture without a page before it, and Undo and Done after it. */
    void renderPicture(Options o, List<Entry> offered, ControlCenterModel.Dock model, Map<String, String> labels, boolean caps) {
        begin(o, offered, model, labels, caps);
        ControlCenterLine line = dock.line();
        pyroWave = o.bitratePyroWave;
        StepSlider slider = BitrateSlider.inline(context, kbps(o), pyroWave, text -> {
            if (track == null) return;
            track.show(text);
            showUndo(seen);
        }, this::send);
        BitrateSlider.limit(slider, o.bitrateLimitKbps);
        track = new ControlCenterTrack(context, activity.getString(R.string.stream_bitrate), slider);
        track.reserve(BitrateSlider.text(context, BitrateSlider.kbps(slider.getMax(), pyroWave)));
        track.show(BitrateSlider.text(context, kbps(o)));
        line.setMiddle(track, true);
        shape = shape(o);
        if (switchesAuto(o)) {
            // One word beside the bitrate it is for; a screen reader hears what it does.
            auto = chip(StreamMenuCatalog.entry(Section.QUALITY, Item.AUTOMATIC_BITRATE, R.string.bitrate_mode_auto, R.drawable.ic_speed, auto(o)),
                    () -> choose(!auto(host.current())));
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
        Options o = host.current();
        see(o);
        if (askedKbps > 0) kbps = askedKbps;
        if (picture != null && !auto(o)) ControlCenterCards.write(picture, picture.label(), BitrateSlider.text(context, kbps));
        if (track == null) return;
        BitrateSlider.moveTo(track.slider, kbps, pyroWave);
        track.show(BitrateSlider.text(context, kbps));
        use(usable && !auto(o));
        showUndo(o);
    }

    private void showBitrate(Options o) {
        if (auto != null) write(auto, auto(o));
        if (frames != null) write(frames, o.frameGeneration != null && o.frameGeneration.on());
        // A step still under the player's finger or waiting to be sent is newer than what the stream says.
        if (kbps(o) > 0 && (auto(o) || !BitrateSlider.editing(track.slider))) {
            BitrateSlider.moveTo(track.slider, kbps(o), pyroWave);
            track.show(BitrateSlider.text(context, kbps(o)));
        }
        use(!auto(o) && !o.bitrateWaiting);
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
        return !auto(o) && track.slider.getPosition() != Math.min(track.slider.getMax(), BitrateSlider.progress(startKbps, pyroWave));
    }

    private void showUndo(Options o) {
        if (undo == null) return;
        boolean now = changed(o);
        if (!now && undo.hasFocus()) focusSlider();
        if (undo.isEnabled() != now) undo.setEnabled(now);
        // Left and Right are the slider's own, so Down leads on to what stands after it.
        track.slider.setNextFocusDownId((now || leave == null ? undo : leave).getId());
    }

    /**
     * Brings back what was set as the slider opened, also when a change since is still on its way to the PC. False with nothing to
     * bring back.
     */
    boolean undo() {
        Options o = host.current();
        see(o);
        if (track == null || !changed(o)) return false;
        Haptics.feedback(track, Haptics.Event.CONFIRM);
        if (startFrames != null && o.frameGeneration != null) o.frameGeneration.setEnabled(startFrames);
        boolean automatic = startMode == LiveBitrate.AUTO;
        // Drops a step that has not settled: that one was never sent.
        BitrateSlider.moveTo(track.slider, automatic ? o.bitrateKbps : startKbps, pyroWave);
        if (mode(o) != startMode || (!automatic && kbps(o) != startKbps)) {
            restore(o, startMode, automatic && !sent ? 0 : startKbps);
            // Until the PC has all of it, the slider shows what it goes back to.
            askedKbps = automatic ? 0 : startKbps;
            askedAuto = automatic;
        }
        refresh(host.current());
        if (!undo.isEnabled()) focusSlider();
        return true;
    }

    // Where nobody takes it as a whole it goes out as if set by hand: a rate is taken only while Auto is off.
    private void restore(Options o, LiveBitrate mode, int kbps) {
        if (o.bitrateRestore != null) {
            o.bitrateRestore.accept(mode, kbps);
            return;
        }
        if (mode != LiveBitrate.AUTO && mode(o) != mode && o.bitrateModeChange != null) o.bitrateModeChange.accept(mode);
        if (kbps > 0 && kbps != kbps(o)) o.bitrateChange.applyAsInt(kbps);
        if (mode == LiveBitrate.AUTO && o.bitrateModeChange != null) o.bitrateModeChange.accept(mode);
    }

    /** The first page's tile for an item, only while it has the room to show it. */
    boolean shows(View tile) {
        return tile != null && tile.getVisibility() == View.VISIBLE;
    }
}
