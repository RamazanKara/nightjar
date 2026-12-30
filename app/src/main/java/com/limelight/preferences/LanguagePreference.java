package com.limelight.preferences;

import android.app.LocaleManager;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.LocaleList;
import android.provider.Settings;
import android.util.AttributeSet;

/**
 * Language preference row that opens Android 13+ per-app locale settings when available and
 * falls back to the in-app picker otherwise and on a TV.
 */
public class LanguagePreference extends MaterialListPreference {
    public LanguagePreference(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    @Override
    protected void onClick() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && !SettingDevices.of(getContext()).television()) {
            // A TV's page for this can list the TV's own languages instead (Android 14 on a TCL Google TV).
            try {
                // Launch the Android native app locale settings page
                Intent intent = new Intent(Settings.ACTION_APP_LOCALE_SETTINGS);
                intent.addCategory(Intent.CATEGORY_DEFAULT);
                intent.setData(Uri.parse("package:" + getContext().getPackageName()));
                getContext().startActivity(intent, null);
                return;
            } catch (ActivityNotFoundException e) {
                // App locale settings should be present on all Android 13 devices,
                // but if not, we'll launch the old language chooser.
            }
        }

        // If we don't have native app locale settings, launch the normal dialog
        super.onClick();
    }

    /** From Android 13 on, the system keeps the app's language and the stored value stays the default. */
    @Override
    public String getValue() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || getEntryValues() == null) return super.getValue();
        LocaleList chosen = getContext().getSystemService(LocaleManager.class).getApplicationLocales();
        if (chosen.isEmpty()) return super.getValue();
        String tag = chosen.get(0).toLanguageTag(), language = chosen.get(0).getLanguage();
        for (CharSequence value : getEntryValues()) {
            if (tag.contentEquals(value)) return tag;
        }
        return language;
    }

    @Override
    protected boolean callChangeListener(Object newValue) {
        if (!super.callChangeListener(newValue)) return false;
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return true;
        getContext().getSystemService(LocaleManager.class).setApplicationLocales(
                PreferenceConfiguration.DEFAULT_LANGUAGE.equals(newValue)
                        ? LocaleList.getEmptyLocaleList() : LocaleList.forLanguageTags(newValue.toString()));
        return false;
    }
}
