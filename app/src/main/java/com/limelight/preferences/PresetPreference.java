package com.limelight.preferences;

import android.content.Context;
import android.preference.Preference;
import android.util.AttributeSet;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.R;
import com.limelight.utils.UiHelper;
import com.limelight.binding.video.DisplayFrameRatePolicy;

public class PresetPreference extends Preference {
    public PresetPreference(Context context, AttributeSet attrs) {
        super(context, attrs);
        // By form: a TV is past w840dp, which outranks television in resource matching.
        setLayoutResource(com.limelight.ui.GlassForm.of(context) == com.limelight.ui.GlassForm.TELEVISION
                ? R.layout.settings_presets_tv : R.layout.settings_presets);
        setSelectable(true);
    }

    private static StreamPreset[] offeredPresets(boolean vrrOffered) {
        StreamPreset[] all = StreamPreset.values();
        if (vrrOffered) return all;
        StreamPreset[] filtered = new StreamPreset[all.length - 1];
        int out = 0;
        for (StreamPreset p : all) {
            if (p != StreamPreset.ENTHUSIAST) filtered[out++] = p;
        }
        return filtered;
    }

    private static String[] offeredNames(String[] allNames, StreamPreset[] offered) {
        String[] out = new String[offered.length];
        for (int i = 0; i < offered.length; i++) {
            out[i] = allNames[offered[i].ordinal()];
        }
        return out;
    }

    @Override
    protected void onClick() {
        boolean vrrOffered = DisplayFrameRatePolicy.vrrOffered(getContext());
        StreamPreset[] offered = offeredPresets(vrrOffered);
        String[] allNames = getContext().getResources().getStringArray(R.array.stream_preset_names);
        String[] names = offeredNames(allNames, offered);
        UiHelper.showDialog(getContext(), new NavigationDialogBuilder(getContext())
                .setTitle(R.string.stream_presets)
                .setItems(names, (dialog, which) -> confirmPreset(offered[which]))
                .setNegativeButton(android.R.string.cancel, null).create());
    }

    private void confirmPreset(StreamPreset preset) {
        String nativeResolution = PreferenceConfiguration.nativeResolution(getContext());
        if (nativeResolution == null) return;
        android.view.Display display = PreferenceConfiguration.activeDisplay(getContext());
        float refresh = display == null ? 60f : DisplayFrameRatePolicy.maxRefreshRate(display);
        boolean vrrOffered = DisplayFrameRatePolicy.vrrOffered(getContext());
        UiHelper.showDialog(getContext(), new NavigationDialogBuilder(getContext())
                .setTitle(getContext().getResources().getStringArray(R.array.stream_preset_names)[preset.ordinal()])
                .setMessage(R.string.preset_replace_settings)
                .setPositiveButton(android.R.string.ok, (dialog, which) -> {
                    preset.apply(getSharedPreferences(), nativeResolution, refresh, vrrOffered);
                    notifyChanged();
                })
                .setNegativeButton(android.R.string.cancel, (dialog, which) -> notifyChanged())
                .setOnCancelListener(dialog -> notifyChanged()).create());
    }

    @Override
    protected void onBindView(View view) {
        super.onBindView(view);
        android.view.Display display = PreferenceConfiguration.activeDisplay(getContext());
        float refresh = display == null ? 60f : DisplayFrameRatePolicy.maxRefreshRate(display);
        String nativeResolution = PreferenceConfiguration.nativeResolution(getContext());
        boolean vrrOffered = DisplayFrameRatePolicy.vrrOffered(getContext());
        StreamPreset[] offered = offeredPresets(vrrOffered);
        String[] allNames = getContext().getResources().getStringArray(R.array.stream_preset_names);
        String[] names = offeredNames(allNames, offered);
        // The preset the settings match now; none while they are Custom.
        int inUse = -1;
        for (int i = 0; i < (nativeResolution == null ? 0 : offered.length); i++) {
            if (offered[i].matches(getSharedPreferences(), nativeResolution, refresh, vrrOffered)) inUse = i;
        }
        // A rail's row has no chips or info button: Select opens the list.
        LinearLayout chips = view.findViewById(R.id.preset_chips);
        if (chips != null && nativeResolution == null) chips.removeAllViews();
        else if (chips != null) {
            PresetChips.fill(chips, names, inUse,
                    PresetChips.columns(getContext().getResources().getConfiguration().screenWidthDp, names.length),
                    which -> confirmPreset(offered[which]));
        }
        // A one-line value like every other row: "Native (recommended)" reads as "Native"; the chip keeps the tag.
        // Custom, with no chip lit, stands in the stronger ink: it is the one state the chips cannot show.
        String selected = inUse < 0 ? getContext().getString(R.string.settings_custom) : names[inUse];
        TextView value = view.findViewById(R.id.preset_value);
        value.setText(selected.replaceFirst(" \\(.*\\)$", ""));
        if (chips != null) {
            value.setTextColor(com.google.android.material.color.MaterialColors.getColor(value,
                    inUse < 0 ? com.google.android.material.R.attr.colorOnSurface : com.google.android.material.R.attr.colorOnSurfaceVariant));
        }
        Runnable showHelp = () ->
                UiHelper.showDialog(getContext(), new NavigationDialogBuilder(getContext()).setTitle(R.string.stream_presets)
                        .setMessage(R.string.stream_presets_help).setPositiveButton(android.R.string.ok, null).create());
        View help = view.findViewById(R.id.preset_help);
        if (help != null) help.setOnClickListener(v -> showHelp.run());
        view.setTag(R.id.preference_help, showHelp);
    }
}
