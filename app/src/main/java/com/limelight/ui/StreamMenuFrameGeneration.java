package com.limelight.ui;

import android.content.Context;
import android.widget.LinearLayout;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeFrameGeneration;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.StreamMenu.Entry;
import com.limelight.ui.StreamMenu.Item;
import com.limelight.ui.StreamMenu.Options;
import com.limelight.ui.StreamMenu.Section;

import java.util.ArrayList;
import java.util.List;
import java.util.function.IntConsumer;

/**
 * Generated frames on the Control Center's Picture page, as on the desktop and the TV: a switch for Lossless Scaling on the
 * PC, how it stands, and the frame rate the PC holds the game at. The PC decides and keeps the choice for the game
 * ({@link NativeFrameGeneration}). Reads and requests run on the stream's native menu thread; while Lossless Scaling starts
 * the PC is asked again, so the menu shows how that ended.
 */
public final class StreamMenuFrameGeneration {
    /** Lossless Scaling waits for the game's window, which can take a while to come: looked at this often, for this long. */
    static final long LOOK_MS = 1000;
    static final int LOOKS = 120;

    /** What the section needs from the stream. */
    public interface Host {
        /** The PC has Lossless Scaling and this device streams a game of its own. */
        boolean offered();

        /** The stream's native API client; null when there is none. */
        NativeApiClient client();

        /** Runs {@code task} on the native menu thread after {@code delayMs}; false once the stream is over. */
        boolean background(Runnable task, long delayMs);

        /** Runs {@code task} on the UI thread unless the stream's screen is closing. */
        void ui(Runnable task);

        /** Shows a line over the stream. */
        void say(CharSequence text);

        /** An open stream menu shows the new state. */
        void refreshMenu();

        /** Lets the player pick one of {@code names}, {@code current} chosen now. */
        void pick(CharSequence title, CharSequence[] names, int current, IntConsumer picked);
    }

    private final Context context;
    private final Host host;
    // What the PC last said, null until it answered. UI thread, like all below.
    private NativeFrameGeneration state;
    // The switch as asked for, until the PC answers.
    private Boolean asked;
    // What it is to be once that answer is there, where Undo or the switch was pressed before it.
    private Boolean next;
    // The newest question: an older one's answer, or another stream's, is not heard any more.
    private long newest;

    public StreamMenuFrameGeneration(Context context, Host host) {
        this.context = context;
        this.host = host;
    }

    /** Another stream, or none. */
    public void reset() {
        newest++;
        state = null;
        asked = next = null;
    }

    /** The menu has the switch. */
    public boolean shown() {
        return state != null && state.shown;
    }

    /** The PC generates frames, or was asked to. */
    public boolean on() {
        return next != null ? next : asked != null ? asked : state != null && state.on;
    }

    /** Whether the PC allows toggling Lossless Scaling from this device. */
    public boolean canChange() {
        return state != null && state.canChange;
    }

    // A device-only choice changes local display output, even on hosts without quality controls.
    private static Entry entry(boolean pcOffered) {
        return StreamMenuCatalog.action(pcOffered ? Section.QUALITY : Section.DISPLAY, Item.FRAME_GENERATION,
                R.string.frame_generation_menu_title, R.drawable.ic_view_rows);
    }

    /** Adds the unified Frame generation entry when either this device or the PC can generate frames. */
    static void addTo(List<Entry> entries, Options o) {
        if (o.role != NvApp.Role.STREAM) return;
        boolean pcOffered = o.frameGeneration != null && o.frameGeneration.shown();
        if (!o.deviceFrameGeneration && !pcOffered) return;
        entries.add(entry(pcOffered));
    }

    /** What stands under the page's unified Frame generation group; a page showing something else is drawn again. */
    static String unifiedRowsKey(Context context, Options o) {
        if (o.role != NvApp.Role.STREAM) return null;
        boolean pcOffered = o.frameGeneration != null && o.frameGeneration.shown();
        if (!o.deviceFrameGeneration && !pcOffered) return null;
        com.limelight.preferences.FrameGenerationChoice deviceChoice = o.deviceFrameGenerationChoice != null
                ? o.deviceFrameGenerationChoice : com.limelight.preferences.FrameGenerationChoice.OFF;
        String deviceKey = o.deviceFrameGeneration ? deviceChoice.value : "-";
        String pcKey = pcOffered ? (o.frameGeneration.on() + ":" + o.frameGeneration.rowsKey()) : "-";
        return deviceKey + "||" + pcKey;
    }

    /** What stands under the PC part of the section. */
    String rowsKey() {
        return shown() ? note() + '|' + base() : null;
    }

    private String note() {
        List<String> lines = new ArrayList<>();
        if (state.failed()) {
            lines.add(context.getString(R.string.frame_generation_failed));
            if (state.why != null) lines.add(why());
        } else {
            if (state.on) lines.add(how());
            if (!state.canChange) lines.add(context.getString(R.string.frame_generation_not_allowed));
        }
        if (state.replaces) lines.add(context.getString(R.string.frame_generation_replaces));
        lines.removeIf(String::isEmpty);
        return String.join("\n", lines);
    }

    private String how() {
        switch (state.note) {
            case "starting": return context.getString(R.string.frame_generation_starting);
            case "on": return context.getString(R.string.frame_generation_on, state.targetFps);
            case "next_start": return context.getString(R.string.frame_generation_next_start);
            default: return "";
        }
    }

    private String why() {
        switch (state.why) {
            case "never_opened": return context.getString(R.string.frame_generation_never_opened);
            case "no_hotkey": return context.getString(R.string.frame_generation_no_hotkey);
            case "closed": return context.getString(R.string.frame_generation_closed);
            case "not_in_front": return context.getString(R.string.frame_generation_not_in_front);
            default: return "";
        }
    }

    private String base() {
        return state.bases().length == 0 ? "" : name(state.baseFps);
    }

    private String name(int base) {
        return base == NativeFrameGeneration.HALF ? context.getString(R.string.frame_generation_half, state.half)
                : context.getString(R.string.stream_tip_fps, String.valueOf(base));
    }

    /** The row that lets the player pick the game's own frame rate; null while there is none to pick. */
    Entry baseRow() {
        return !shown() || base().isEmpty() ? null : StreamMenuCatalog.action(Section.QUALITY, Item.GAME_FRAME_RATE,
                R.string.frame_generation_base, R.drawable.ic_speed);
    }

    /** Draws the unified Frame generation row, sub-choices and notes; {@code page} runs the rows. */
    static void addUnifiedRows(Context context, ControlCenterPage view, StreamMenuModulePage.Host page, Options o) {
        if (o.role != NvApp.Role.STREAM) return;
        StreamMenuFrameGeneration pc = o.frameGeneration;
        boolean pcOffered = pc != null && pc.shown();
        if (!o.deviceFrameGeneration && !pcOffered) return;
        com.limelight.preferences.FrameGenerationChoice deviceChoice = o.deviceFrameGenerationChoice != null
                ? o.deviceFrameGenerationChoice : com.limelight.preferences.FrameGenerationChoice.OFF;
        boolean deviceOn = o.deviceFrameGeneration && deviceChoice.on();
        boolean pcOn = pcOffered && pc.on();
        String sourceLabel = deviceOn
                ? context.getString(R.string.frame_generation_source_device)
                : pcOn
                        ? context.getString(R.string.frame_generation_source_pc)
                        : context.getString(R.string.settings_choice_off);
        LinearLayout group = view.addRowGroup();
        Entry topEntry = entry(pcOffered);
        MenuRow topRow = view.addStatusRow(group, context.getString(R.string.frame_generation_menu_title), sourceLabel, null);
        page.put(topEntry, topRow);
        topRow.setOnClickListener(pressed -> page.choose(topEntry));
        if (deviceOn) {
            String[] names = context.getResources().getStringArray(R.array.frame_generation_choice_names);
            String methodName = deviceChoice.ordinal() < names.length ? names[deviceChoice.ordinal()] : deviceChoice.value;
            Entry methodEntry = StreamMenuCatalog.action(Section.DISPLAY, Item.DEVICE_FRAME_GENERATION,
                    R.string.frame_generation_source_device, R.drawable.ic_view_rows);
            MenuRow methodRow = view.addStatusRow(group, context.getString(R.string.frame_generation_source_device), methodName, null);
            page.put(methodEntry, methodRow);
            methodRow.setOnClickListener(pressed -> page.choose(methodEntry));
        }
        if (pcOffered) {
            Entry baseEntry = pcOn ? pc.baseRow() : null;
            if (baseEntry != null) {
                MenuRow row = view.addStatusRow(group, context.getString(R.string.frame_generation_base), pc.base(), null);
                // Half says what it is half of: too long to stand beside the name on a phone.
                if (pc.state.baseFps == NativeFrameGeneration.HALF) {
                    row.setDetail(context.getString(R.string.frame_generation_base), pc.base());
                }
                page.put(baseEntry, row);
                row.setOnClickListener(pressed -> page.choose(baseEntry));
                view.addNote(group, context.getString(R.string.frame_generation_base_hint), false);
            }
            if (deviceOn && pcOn) {
                view.addNote(group, context.getString(R.string.frame_generation_both), false);
            }
            String note = pc.note();
            if (!note.isEmpty()) view.addNote(group, note, pc.state.failed());
        }
    }

    /** Reads how it stands, as the menu opens. Not while a change is on its way: its answer comes. */
    public void refresh() {
        if (host.offered() && asked == null) ask(null, 0, LOOKS);
    }

    /** Sets Lossless Scaling on the PC on or off, after a change that is still on its way. */
    public void setEnabled(boolean on) {
        if (!shown() || on == on()) return;
        if (asked != null) {
            next = on == asked ? null : on;
            host.refreshMenu();
            return;
        }
        change(on, state.baseFps);
    }

    /** The switch, pressed: the other way from what it shows, also while the PC still has to answer. */
    public void toggle() {
        setEnabled(!on());
    }

    /** The game's own frame rate, pressed. */
    public void chooseBase() {
        if (!shown() || asked != null) return;
        int[] bases = state.bases();
        if (bases.length == 0) return;
        CharSequence[] names = new CharSequence[bases.length];
        int current = -1;
        for (int i = 0; i < bases.length; i++) {
            names[i] = name(bases[i]);
            if (bases[i] == state.baseFps) current = i;
        }
        int chosen = current;
        host.pick(context.getString(R.string.frame_generation_base), names, current, picked -> {
            if (picked != chosen && asked == null && shown()) change(true, bases[picked]);
        });
    }

    private void change(boolean on, int baseFps) {
        if (!state.canChange) {
            host.say(context.getString(R.string.frame_generation_not_allowed));
            return;
        }
        asked = on;
        if (!ask(client -> client.setFrameGeneration(on, baseFps), 0, LOOKS)) asked = null;
        host.refreshMenu();
    }

    private interface Change {
        NativeFrameGeneration send(NativeApiClient client) throws NativeApiException;
    }

    // Without a change it only reads.
    private boolean ask(Change change, long delayMs, int looks) {
        NativeApiClient client = host.client();
        if (client == null) return false;
        long question = ++newest;
        return host.background(() -> {
            NativeFrameGeneration answer = null;
            String failure = null;
            try {
                answer = change != null ? change.send(client) : client.frameGeneration();
            } catch (NativeApiException | RuntimeException e) {
                failure = e.getMessage() != null ? e.getMessage() : e.toString();
            }
            NativeFrameGeneration heard = answer;
            String failed = failure;
            host.ui(() -> {
                if (question == newest) answered(heard, failed, looks);
            });
        }, delayMs);
    }

    private void answered(NativeFrameGeneration answer, String failure, int looks) {
        boolean changed = asked != null;
        Boolean then = next;
        asked = next = null;
        if (answer == null) {
            LimeLog.warning("Generated frames: " + failure);
            // The menu stays as it was last known.
            if (changed) host.say(context.getString(R.string.stream_host_action_failed, failure));
        } else {
            boolean waited = changed || state != null && state.starting();
            state = answer;
            if (waited && answer.failed()) host.say(context.getString(R.string.frame_generation_failed));
            if (answer.starting() && looks > 0) ask(null, LOOK_MS, looks - 1);
        }
        // Without an answer the PC may have changed it all the same.
        if (then != null && (answer == null || state.on != then)) change(then, state.baseFps);
        else host.refreshMenu();
    }
}
