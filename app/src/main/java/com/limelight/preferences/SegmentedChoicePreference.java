/**
 * Inline full-width segmented choice row for Settings and Control Center.
 * Reads and writes the backing {@link SwitchPairChoice} switches so older Nightjar versions,
 * profiles, and per-game overrides stay compatible in both directions.
 */
package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;
import android.preference.Preference;
import android.util.AttributeSet;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

public class SegmentedChoicePreference extends Preference {
    private boolean hostForcesPcAudio;

    public SegmentedChoicePreference(Context context, AttributeSet attrs, int defStyleAttr) {
        super(context, attrs, defStyleAttr);
        setLayoutResource(R.layout.settings_preference_segments);
    }

    public SegmentedChoicePreference(Context context, AttributeSet attrs) {
        super(context, attrs);
        setLayoutResource(R.layout.settings_preference_segments);
    }

    public SegmentedChoicePreference(Context context) {
        super(context);
        setLayoutResource(R.layout.settings_preference_segments);
    }

    /** Marks whether the host forces PC audio on, showing "PC audio required" beneath the title. */
    public void setHostForcesPcAudio(boolean required) {
        if (this.hostForcesPcAudio != required) {
            this.hostForcesPcAudio = required;
            notifyChanged();
        }
    }

    @Override
    protected void onBindView(View view) {
        super.onBindView(view);
        SwitchPairChoice pair = SwitchPairChoice.forKey(getKey());
        if (pair == null) return;
        SharedPreferences prefs = getSharedPreferences();
        if (prefs == null) return;
        CharSequence note = pair == SwitchPairChoice.SOUND_DESTINATION
                ? SwitchPairChoice.soundDestinationNote(getContext(), prefs, hostForcesPcAudio)
                : getSummary();
        TextView summary = view.findViewById(android.R.id.summary);
        if (summary != null) {
            if (note != null && note.length() > 0) {
                summary.setText(note);
                summary.setVisibility(View.VISIBLE);
            } else {
                summary.setText("");
                summary.setVisibility(View.GONE);
            }
        }
        LinearLayout track = view.findViewById(R.id.segments_track);
        if (track == null) return;
        int current = pair.read(prefs);
        CharSequence[] labels = getContext().getResources().getTextArray(pair.names);
        bindTrack(getContext(), track, labels, current, which -> {
            if (which == pair.read(prefs)) return;
            SharedPreferences.Editor editor = prefs.edit();
            pair.save(editor, which);
            editor.apply();
            notifyChanged();
        });
    }

    /**
     * Populates a horizontal {@code work_track} container with equal-width segment buttons using
     * Nightjar's standard track segment layout and colors. {@code selected < 0} leaves no segment
     * highlighted (for example preserved saved silence).
     */
    public static void bindTrack(Context context, ViewGroup track, CharSequence[] labels,
                                 int selected, ChoiceListener onPick) {
        track.removeAllViews();
        LayoutInflater inflater = LayoutInflater.from(context);
        for (int i = 0; i < labels.length; i++) {
            final int index = i;
            MaterialButton button = (MaterialButton) inflater.inflate(R.layout.work_track_segment, track, false);
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                    0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            button.setLayoutParams(params);
            button.setText(labels[i]);
            button.setSelected(i == selected);
            button.setContentDescription(labels[i]);
            button.setSaveEnabled(false);
            button.setSaveFromParentEnabled(false);
            button.setFocusable(true);
            button.setFocusableInTouchMode(false);
            button.setOnClickListener(v -> {
                for (int j = 0; j < track.getChildCount(); j++) {
                    track.getChildAt(j).setSelected(j == index);
                }
                if (onPick != null) onPick.onPicked(index);
            });
            track.addView(button);
        }
    }

    /** Reads the saved sound destination index (`0..2`, or `-1` for preserved silence). */
    public static int readSoundDestination(SharedPreferences prefs) {
        return SwitchPairChoice.SOUND_DESTINATION.read(prefs);
    }

    /** Optional note line ("Muted" / "PC audio required") for "Where the sound plays". */
    public static String soundDestinationNote(Context context, SharedPreferences prefs, boolean hostForcesPcAudio) {
        return SwitchPairChoice.soundDestinationNote(context, prefs, hostForcesPcAudio);
    }

    /** Saves the selected sound destination index back into both legacy switches. */
    public static void saveSoundDestination(SharedPreferences prefs, int choice) {
        SharedPreferences.Editor editor = prefs.edit();
        SwitchPairChoice.SOUND_DESTINATION.save(editor, choice);
        editor.apply();
    }

    /** Callback invoked when the player selects a segment index. */
    public interface ChoiceListener {
        void onPicked(int index);
    }
}
