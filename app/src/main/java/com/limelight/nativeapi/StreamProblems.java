package com.limelight.nativeapi;

import android.content.res.Resources;

import com.limelight.R;
import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.NightjarPolicyJni;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Objects;

/**
 * What the PC says is wrong with the stream right now: no sound, a controller games do not see, a picture that stands
 * still. The shared policy ({@code nightjar_policy::stream_problems}) picks what this device shows of the PC's
 * {@code GET /stream/doctor} answer, so the desktop app shows the same; the texts are here. What it says about the
 * picture's colours or an Xbox controller games can't see comes as lines of their own ({@link Colour}), each with the
 * button for the PC's remedy or its undo.
 */
public final class StreamProblems {
    public static final StreamProblems NONE = new StreamProblems(Collections.emptyList(), false, false, Collections.emptyList());

    /** The problems by the PC's names, in the order to show them. */
    public final List<String> names;
    /** The texts end in a reconnect, so the page offers one. */
    public final boolean reconnect;
    /** The lines about a controller's type and the picture's colours, after the others. */
    public final List<Colour> colours;

    private final boolean pictureGone;

    private StreamProblems(List<String> names, boolean reconnect, boolean pictureGone, List<Colour> colours) {
        this.names = names;
        this.reconnect = reconnect;
        this.pictureGone = pictureGone;
        this.colours = colours;
    }

    /** One line about the picture's colours or a controller's type and what its button sends to the PC. */
    public static final class Colour {
        /** The shared policy's name for the line. */
        public final String name;
        /** The PC's display the line names, or null. */
        public final String display;
        /** The remedy the button applies or undoes, by the PC's name; null for a line without a button. */
        public final String remedy;
        public final boolean undo;
        /** The trial an undo names; null otherwise. */
        public final String trialId;

        private Colour(Json.Obj json) {
            name = json.optString("name", "");
            display = text(json, "display");
            remedy = text(json, "remedy");
            undo = json.optBoolean("undo");
            trialId = text(json, "trial_id");
        }

        private static String text(Json.Obj json, String key) {
            return json.isNull(key) ? null : json.optString(key, null);
        }

        private int textId() {
            switch (name) {
                case "hdr_picture_unlabelled": return R.string.pc_problem_hdr_picture_unlabelled;
                case "hdr_needs_real_display": return R.string.pc_problem_hdr_needs_real_display;
                case "looks_like_hdr10": return R.string.pc_colour_looks_like_hdr10;
                case "read_as_hdr10": return R.string.pc_colour_read_as_hdr10;
                case "can_play_on": return R.string.pc_colour_can_play_on;
                case "play_on_needs_host_control": return R.string.pc_colour_play_on_needs_host_control;
                case "play_on_is_the_owners": return R.string.pc_colour_play_on_is_the_owners;
                case "plays_on_hdr_display": return R.string.pc_colour_plays_on_hdr_display;
                case "xbox_controller_unseen": return R.string.pc_problem_xbox_controller_unseen;
                case "pad_unseen": return R.string.pc_pad_unseen;
                case "pad_instead": return R.string.pc_pad_instead;
                case "pad_needs_setup": return R.string.pc_pad_needs_setup;
                case "pads_full": return R.string.pc_pads_full;
                default: return 0;
            }
        }

        public String text(Resources resources) {
            return display == null ? resources.getString(textId()) : resources.getString(textId(), display);
        }

        /** The button's words, or null for a line without one. */
        public String button(Resources resources) {
            if (remedy == null) return null;
            if (undo) return resources.getString(R.string.library_undo);
            switch (remedy) {
                case NativeStreamDoctor.HDR10_PICTURE: return resources.getString(R.string.pc_colour_button_read_as_hdr10);
                case NativeStreamDoctor.HDR_DISPLAY:
                    return resources.getString(R.string.pc_colour_button_play_on, display == null ? "" : display);
                case NativeStreamDoctor.XINPUT_PAD: return resources.getString(R.string.pc_pad_button);
                default: return null;
            }
        }

        @Override public boolean equals(Object other) {
            if (!(other instanceof Colour)) return false;
            Colour that = (Colour) other;
            return name.equals(that.name) && undo == that.undo && Objects.equals(display, that.display)
                    && Objects.equals(remedy, that.remedy) && Objects.equals(trialId, that.trialId);
        }

        @Override public int hashCode() {
            return Objects.hash(name, display, remedy, undo, trialId);
        }
    }

    /** {@code picture}, {@code sound}, {@code input} and {@code controller} are what this device uses of the stream. */
    public static StreamProblems of(NativeStreamDoctor pc, boolean picture, boolean sound, boolean input, boolean controller) {
        return parse(NightjarPolicyJni.streamProblems(pc.json, picture, sound, input, controller));
    }

    /** Only the lines about the picture's colours, for a device that shows it. */
    public static List<Colour> coloursOf(NativeStreamDoctor pc) {
        return of(pc, true, false, false, false).colours;
    }

    static StreamProblems parse(String answer) {
        if (answer == null) return NONE;
        Json.Obj json = Json.parseObject(answer);
        Json.Arr found = json.optArray("problems");
        List<String> names = new ArrayList<>();
        for (int i = 0; found != null && i < found.length(); i++) {
            String name = found.optString(i, "");
            if (textOf(name) != 0) names.add(name);
        }
        Json.Arr lines = json.optArray("colour");
        List<Colour> colours = new ArrayList<>();
        for (int i = 0; lines != null && i < lines.length(); i++) {
            Json.Obj line = lines.optObject(i);
            Colour colour = line == null ? null : new Colour(line);
            if (colour != null && colour.textId() != 0) colours.add(colour);
        }
        boolean pictureGone = json.optBoolean("picture_gone");
        if (names.isEmpty() && colours.isEmpty() && !pictureGone) return NONE;
        return new StreamProblems(Collections.unmodifiableList(names), !names.isEmpty() && json.optBoolean("reconnect"), pictureGone,
                Collections.unmodifiableList(colours));
    }

    /** The PC says there is no picture to stream. The other problems leave the picture and the connection alone. */
    public boolean pictureGone() {
        return pictureGone;
    }

    /** One paragraph for each problem but the colours, or null for none. */
    public String text(Resources resources) {
        if (names.isEmpty()) return null;
        StringBuilder text = new StringBuilder();
        for (String name : names) {
            if (text.length() > 0) text.append("\n\n");
            text.append(resources.getString(textOf(name)));
        }
        return text.toString();
    }

    private static int textOf(String name) {
        switch (name) {
            case "picture_stopped": return R.string.pc_problem_picture_stopped;
            case "display_lost": return R.string.pc_problem_display_lost;
            case "window_lost": return R.string.pc_problem_window_lost;
            case "sound_stopped": return R.string.pc_problem_sound_stopped;
            case "sound_unavailable": return R.string.pc_problem_sound_unavailable;
            case "app_sound_missing": return R.string.pc_problem_app_sound_missing;
            case "sound_not_connected": return R.string.pc_problem_sound_not_connected;
            case "controller_unavailable":
            case "controller_driver": return R.string.pc_problem_controller_unavailable;
            case "controller_admin": return R.string.pc_problem_controller_admin;
            case "controller_repair": return R.string.pc_problem_controller_driver;
            case "controller_unseen": return R.string.pc_problem_controller_unseen;
            case "input_not_ready": return R.string.pc_problem_input_not_ready;
            case "input_blocked": return R.string.pc_problem_input_blocked;
            case "input_not_allowed": return R.string.pc_problem_input_not_allowed;
            case "games_on_monitor": return R.string.pc_problem_games_on_monitor;
            case "xbox_controllers_full": return R.string.pc_problem_xbox_controllers_full;
            case "xbox_stand_in": return R.string.pc_problem_xbox_stand_in;
            default: return 0;
        }
    }

    @Override public boolean equals(Object other) {
        return other instanceof StreamProblems && names.equals(((StreamProblems) other).names)
                && reconnect == ((StreamProblems) other).reconnect && pictureGone == ((StreamProblems) other).pictureGone
                && colours.equals(((StreamProblems) other).colours);
    }

    @Override public int hashCode() {
        return Objects.hash(names, colours);
    }
}
