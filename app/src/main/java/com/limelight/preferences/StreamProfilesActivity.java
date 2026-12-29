package com.limelight.preferences;

import android.Manifest;
import android.app.UiModeManager;
import android.content.Context;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.hardware.display.DisplayManager;
import android.os.Bundle;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.preference.PreferenceFragment;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;
import android.text.InputFilter;
import android.text.InputType;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.Toast;

import androidx.appcompat.app.AlertDialog;
import com.limelight.ui.NightjarActivity;

import com.limelight.ui.NavigationDialogBuilder;
import com.google.android.material.textfield.TextInputEditText;
import com.google.android.material.textfield.TextInputLayout;
import com.limelight.R;
import com.limelight.ui.TopAppBar;
import com.limelight.utils.UiHelper;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;

/**
 * Named profiles: make, rename, duplicate and delete them, pick the one in use, and optionally let
 * the network pick one when a stream starts. Each profile's values open in {@link HostStreamSettings}.
 */
public class StreamProfilesActivity extends NightjarActivity {
    private static final int LOCATION_REQUEST = 1;
    static final StreamLayers.Network[] RULE_NETWORKS = {
            StreamLayers.Network.MOBILE, StreamLayers.Network.HOME_WIFI, StreamLayers.Network.WIFI};

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        UiHelper.setLocale(this);
        FrameLayout content = SubPage.inFrame(this, R.string.profiles_title, this::finish);
        TopAppBar.configure(this, R.id.page_toolbar, getString(R.string.profiles_title), R.menu.host_profile)
                .setOnMenuItemClickListener(item -> {
                    UiHelper.showDialog(this, new NavigationDialogBuilder(this).setTitle(R.string.profiles_title)
                            .setMessage(orderText(this))
                            .setPositiveButton(android.R.string.ok, null).create());
                    return true;
                });
        SubPage.dress(findViewById(R.id.page_toolbar));
        if (state == null) {
            getFragmentManager().beginTransaction().replace(content.getId(), new ProfilesFragment()).commit();
        }
        UiHelper.notifyNewRootView(this);
    }

    /** Where a stream's values come from; the mobile data cap is named only where Settings shows it. */
    static String orderText(Context context) {
        boolean mobile = SettingRules.mobileBitrateShown(context, PreferenceManager.getDefaultSharedPreferences(context));
        return context.getString(mobile ? R.string.profiles_order : R.string.profiles_order_no_mobile)
                + "\n\n" + context.getString(R.string.profiles_privacy);
    }

    private ProfilesFragment fragment() {
        return (ProfilesFragment) getFragmentManager().findFragmentById(R.id.page_content);
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(requestCode, permissions, results);
        if (requestCode != LOCATION_REQUEST) return;
        ProfilesFragment fragment = fragment();
        if (StreamNetwork.canReadWifiName(this)) {
            if (fragment != null) fragment.addCurrentWifi();
        } else {
            Toast.makeText(this, R.string.profiles_location_denied, Toast.LENGTH_LONG).show();
            if (fragment != null) fragment.refresh();
        }
    }

    public static class ProfilesFragment extends PreferenceFragment implements DisplayManager.DisplayListener {
        private StreamProfilesActivity activity;
        private PreferenceCategory list, choice, home;
        private Preference footer;
        /** The text dialog open now, shown again with its text after a rotation or a fold; null when none is open. */
        private AlertDialog textDialog;
        private EditText textField;
        /** Which text dialog it is ({@link #TEXT_NEW}, {@link #TEXT_RENAME} or {@link #TEXT_HOME}), and the profile renamed. */
        private String textKind;
        private String textProfile;
        private static final String TEXT_NEW = "new";
        private static final String TEXT_RENAME = "rename";
        private static final String TEXT_HOME = "home";
        private static final String STATE_TEXT_KIND = "text_dialog";
        private static final String STATE_TEXT_PROFILE = "text_dialog_profile";
        private static final String STATE_TEXT = "text_dialog_text";

        @Override
        public void onActivityCreated(Bundle state) {
            super.onActivityCreated(state);
            activity = (StreamProfilesActivity) getActivity();
            PreferenceScreen screen = getPreferenceManager().createPreferenceScreen(activity);
            setPreferenceScreen(screen);
            list = category(screen, R.string.profiles_section_list);
            choice = category(screen, R.string.profiles_section_choice);
            home = category(screen, R.string.profiles_home_networks);
            footer = new Preference(activity);
            footer.setLayoutResource(R.layout.settings_preference);
            footer.setKey("order");
            footer.setSelectable(false);
            PreferenceCategory foot = category(screen, 0);
            foot.addPreference(footer);
            StreamSettingsChrome.spaceGroups(screen);
            if (state != null && state.getString(STATE_TEXT_KIND) != null) {
                reopenText(state.getString(STATE_TEXT_KIND), state.getString(STATE_TEXT_PROFILE),
                        state.getString(STATE_TEXT, ""));
            }
        }

        @Override
        public void onSaveInstanceState(Bundle state) {
            super.onSaveInstanceState(state);
            // A rotation or a fold recreates the screen: a half-typed name comes back in its dialog.
            if (textDialog != null && textDialog.isShowing()) {
                state.putString(STATE_TEXT_KIND, textKind);
                state.putString(STATE_TEXT_PROFILE, textProfile);
                state.putString(STATE_TEXT, textField.getText().toString());
            }
        }

        private void reopenText(String kind, String profile, String text) {
            if (TEXT_NEW.equals(kind)) {
                askNewProfile(text);
            } else if (TEXT_RENAME.equals(kind)) {
                // Unless the profile went meanwhile.
                if (profile != null && StreamProfiles.load(activity).exists(profile)) askRename(profile, text);
            } else if (TEXT_HOME.equals(kind)) {
                typeHomeWifi(text);
            }
        }

        private void showText(AlertDialog dialog, EditText field, String kind, String profile) {
            textDialog = dialog;
            textField = field;
            textKind = kind;
            textProfile = profile;
            UiHelper.showDialog(activity, dialog);
            field.requestFocus();
        }

        private DisplayManager displays;
        private int externalDisplay;

        @Override
        public void onResume() {
            super.onResume();
            displays = activity.getSystemService(DisplayManager.class);
            if (displays != null) displays.registerDisplayListener(this, null);
            externalDisplay = ExternalDisplayProfile.connected(activity);
            refresh();
        }

        @Override public void onPause() {
            if (displays != null) displays.unregisterDisplayListener(this);
            displays = null;
            super.onPause();
        }

        @Override public void onDisplayAdded(int id) { updateDisplay(); }
        @Override public void onDisplayRemoved(int id) { updateDisplay(); }
        @Override public void onDisplayChanged(int id) { updateDisplay(); }

        private void updateDisplay() {
            if (!isResumed()) return;
            int connected = ExternalDisplayProfile.connected(activity);
            if (externalDisplay == connected) return;
            externalDisplay = connected;
            refresh();
        }

        private boolean television() {
            PackageManager pm = activity.getPackageManager();
            UiModeManager mode = activity.getSystemService(UiModeManager.class);
            return pm.hasSystemFeature(PackageManager.FEATURE_LEANBACK)
                    || pm.hasSystemFeature("amazon.hardware.fire_tv")
                    || mode != null && mode.getCurrentModeType() == Configuration.UI_MODE_TYPE_TELEVISION;
        }

        private PreferenceCategory category(PreferenceScreen screen, int title) {
            PreferenceCategory category = new PreferenceCategory(activity);
            if (title != 0) category.setTitle(title);
            category.setLayoutResource(R.layout.settings_category);
            screen.addPreference(category);
            return category;
        }

        private Preference row(PreferenceCategory category, String key, CharSequence title, CharSequence summary,
                               Runnable onClick) {
            Preference preference = new Preference(activity);
            preference.setKey(key);
            preference.setTitle(title);
            preference.setSummary(summary);
            preference.setLayoutResource(R.layout.settings_preference);
            preference.setPersistent(false);
            if (onClick == null) {
                preference.setSelectable(false);
            } else {
                preference.setOnPreferenceClickListener(pref -> {
                    onClick.run();
                    return true;
                });
            }
            category.addPreference(preference);
            return preference;
        }

        /** A row that holds one choice: it stands on the row's control, and what the summary says after it on the line under the name. */
        private Preference choiceRow(String key, CharSequence title, CharSequence summary, Runnable onClick) {
            Preference preference = row(choice, key, title, summary, onClick);
            preference.setLayoutResource(R.layout.settings_preference_value);
            return preference;
        }

        private String profileName(StreamProfiles.Snapshot profiles, String id, int none) {
            return id == null ? getString(none) : profiles.exists(id) ? profiles.name(id) : getString(none);
        }

        void refresh() {
            // Settings may have set or cleared the mobile data cap since.
            footer.setSummary(orderText(activity));
            StreamProfiles.Snapshot profiles = StreamProfiles.load(activity);
            list.removeAll();
            for (Map.Entry<String, String> entry : profiles.names.entrySet()) {
                String id = entry.getKey();
                row(list, "profile:" + id, entry.getValue(), profileSummary(profiles, id), () -> showProfileActions(id));
            }
            row(list, "new", getString(R.string.profiles_new), getString(R.string.profiles_new_summary),
                    () -> askNewProfile(""));

            choice.removeAll();
            choiceRow("in_use", getString(R.string.profiles_in_use),
                    profileName(profiles, profiles.activeId, R.string.profiles_none), this::pickInUse);
            if (!profiles.names.isEmpty() && !television()) {
                choiceRow("external", getString(R.string.profiles_external),
                        profileName(profiles, profiles.externalId, R.string.mobile_bitrate_off)
                                + "\n" + getString(R.string.profiles_external_summary),
                        () -> pickProfile(R.string.profiles_external, R.string.mobile_bitrate_off,
                                profiles.externalId, id -> StreamProfiles.setExternal(activity, id)));
            }
            StreamScreen screen = StreamScreen.of(activity);
            if (screen != null) {
                choiceRow("screen", getString(R.string.profiles_screen),
                        profileName(profiles, StreamLayers.screenProfile(profiles, screen), R.string.profiles_screen_none)
                                + "\n" + getString(R.string.profiles_screen_summary, screen.label(activity)),
                        () -> pickScreen(screen));
            }
            MaterialSwitchPreference auto = new MaterialSwitchPreference(activity, null);
            auto.setKey("auto");
            auto.setLayoutResource(R.layout.settings_preference);
            auto.setPersistent(false);
            auto.setTitle(R.string.profiles_auto);
            auto.setChecked(profiles.auto);
            auto.setSummary(profiles.auto ? R.string.profiles_auto_summary_on : R.string.profiles_auto_summary_off);
            auto.setOnPreferenceChangeListener((pref, value) -> {
                StreamProfiles.setAuto(activity, (Boolean) value);
                refresh();
                return true;
            });
            choice.addPreference(auto);
            // The rules and the home networks belong to the switch: they come and go with it, and keep what was chosen.
            for (StreamLayers.Network network : profiles.auto ? RULE_NETWORKS : new StreamLayers.Network[0]) {
                // Mobile data only where there is mobile data, unless a rule set earlier still acts.
                if (network == StreamLayers.Network.MOBILE && profiles.rule(network) == null &&
                        !SettingRules.hasMobileData(activity)) {
                    continue;
                }
                String summary = profileName(profiles, profiles.rule(network), R.string.profiles_rule_default);
                if (network == StreamLayers.Network.MOBILE) {
                    summary += "\n" + getString(R.string.profiles_rule_mobile_summary);
                } else if (network == StreamLayers.Network.WIFI) {
                    summary += "\n" + getString(R.string.profiles_rule_wifi_summary);
                }
                choiceRow("rule:" + network.name(), StreamLayersText.network(activity, network), summary,
                        () -> pickRule(network));
            }
            row(choice, "now", getString(R.string.profiles_now), nowSummary(profiles), null);

            home.removeAll();
            PreferenceScreen page = getPreferenceScreen();
            if (!profiles.auto) {
                page.removePreference(home);
                return;
            }
            page.addPreference(home);
            boolean access = StreamNetwork.canReadWifiName(activity);
            for (String name : new TreeSet<>(profiles.homeWifi)) {
                row(home, "home:" + name, name, getString(R.string.profiles_home_saved), () -> confirmRemoveHome(name));
            }
            String addSummary = getString(R.string.profiles_home_add_current_summary);
            if (!profiles.homeWifi.isEmpty() && !access) {
                addSummary += "\n" + getString(R.string.profiles_home_no_access);
            } else if (profiles.homeWifi.isEmpty()) {
                addSummary += "\n" + getString(R.string.profiles_home_none);
            }
            row(home, "home_add", getString(R.string.profiles_home_add_current), addSummary, this::addCurrentWifiAsked);
            row(home, "home_type", getString(R.string.profiles_home_type), getString(R.string.profiles_home_type_summary),
                    () -> typeHomeWifi(""));
        }

        private String profileSummary(StreamProfiles.Snapshot profiles, String id) {
            HostStreamProfile values = profiles.valuesOrEmpty(id);
            int count = values.count();
            StringBuilder summary = new StringBuilder(count == 0 ? getString(R.string.profiles_values_none) :
                    getResources().getQuantityString(R.plurals.profiles_values_count, count, count));
            if (id.equals(profiles.activeId)) summary.append('\n').append(getString(R.string.profiles_marker_in_use));
            List<String> networks = new ArrayList<>();
            if (profiles.auto) {
                for (StreamLayers.Network network : RULE_NETWORKS) {
                    if (id.equals(profiles.rule(network))) networks.add(StreamLayersText.network(activity, network));
                }
            }
            if (!networks.isEmpty()) {
                summary.append('\n').append(getString(R.string.profiles_marker_rules, String.join(", ", networks)));
            }
            StreamScreen screen = profiles.screen(id);
            if (screen != null) summary.append('\n').append(getString(R.string.profiles_marker_screen, screen.label(activity)));
            return summary.toString();
        }

        /** What a stream started now would use, from the network now. */
        private String nowSummary(StreamProfiles.Snapshot profiles) {
            StreamLayers.Input input = new StreamLayers.Input();
            input.profiles = profiles;
            StreamNetwork.fill(activity, input);
            StreamLayers.Result result = StreamLayers.resolve(input);
            String used = result.profileName != null ? StreamLayersText.profile(activity, result) :
                    getString(R.string.profiles_main_settings);
            StringBuilder summary = new StringBuilder(getString(R.string.profiles_now_value,
                    StreamLayersText.network(activity, result.network), used));
            for (String problem : StreamLayersText.problems(activity, result)) summary.append('\n').append(problem);
            return summary.toString();
        }

        private void showProfileActions(String id) {
            StreamProfiles.Snapshot profiles = StreamProfiles.load(activity);
            if (!profiles.exists(id)) {
                refresh();
                return;
            }
            String name = profiles.name(id);
            List<CharSequence> actions = new ArrayList<>(Arrays.asList(getString(R.string.profiles_edit),
                    getString(R.string.profiles_rename), getString(R.string.profiles_duplicate),
                    getString(R.string.profiles_delete)));
            // Only a profile kept for a screen offers to let it go, so one kept for a screen not here can be freed.
            if (profiles.screen(id) != null) actions.add(getString(R.string.profiles_screen_forget));
            UiHelper.showDialog(activity, new NavigationDialogBuilder(activity).setTitle(name)
                    .setItems(actions.toArray(new CharSequence[0]), (dialog, which) -> {
                        switch (which) {
                            case 0:
                                HostStreamSettings.showProfile(activity, id);
                                break;
                            case 1:
                                askRename(id, name);
                                break;
                            case 2:
                                duplicate(id);
                                break;
                            case 3:
                                confirmDelete(id, name);
                                break;
                            default:
                                StreamProfiles.forgetScreen(activity, id);
                                refresh();
                                break;
                        }
                    }).setNegativeButton(android.R.string.cancel, null).create());
        }

        private void duplicate(String id) {
            StreamProfiles.Snapshot profiles = StreamProfiles.load(activity);
            String copy = StreamProfiles.create(activity,
                    profiles.freeName(getString(R.string.profiles_copy_name, profiles.name(id))),
                    profiles.valuesOrEmpty(id));
            if (copy == null) {
                Toast.makeText(activity, getString(R.string.profiles_too_many, StreamProfiles.MAX_PROFILES),
                        Toast.LENGTH_LONG).show();
            }
            refresh();
        }

        private void confirmDelete(String id, String name) {
            UiHelper.showDialog(activity, new NavigationDialogBuilder(activity).startOnCancel()
                    .setTitle(getString(R.string.profiles_delete_title, name))
                    .setMessage(R.string.profiles_delete_message)
                    .setPositiveButton(R.string.profiles_delete, (dialog, which) -> {
                        StreamProfiles.delete(activity, id);
                        refresh();
                    }).setNegativeButton(android.R.string.cancel, null).create());
        }

        interface NameListener {
            void onName(String name);
        }

        interface PickListener {
            void onPick(String id);
        }

        private void askNewProfile(String text) {
            askName(R.string.profiles_new, text, null, name -> {
                String id = StreamProfiles.create(activity, name, new HostStreamProfile());
                if (id == null) {
                    Toast.makeText(activity, getString(R.string.profiles_too_many, StreamProfiles.MAX_PROFILES),
                            Toast.LENGTH_LONG).show();
                    return;
                }
                HostStreamSettings.showProfile(activity, id);
            });
        }

        private void askRename(String id, String text) {
            askName(R.string.profiles_rename, text, id, newName -> {
                StreamProfiles.rename(activity, id, newName);
                refresh();
            });
        }

        /** Asks for a profile name and checks it before closing; {@code exceptId} is the profile renamed, null for a new one. */
        private void askName(int title, String current, String exceptId, NameListener listener) {
            LinearLayout form = new LinearLayout(activity);
            form.setOrientation(LinearLayout.VERTICAL);
            int padding = Math.round(24 * getResources().getDisplayMetrics().density);
            form.setPadding(padding, padding / 3, padding, 0);
            TextInputLayout container = new TextInputLayout(activity);
            container.setHint(R.string.profiles_name);
            EditText field = new TextInputEditText(container.getContext());
            field.setId(R.id.profiles_name_field);
            field.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
            field.setSingleLine(true);
            field.setFilters(new InputFilter[] {new InputFilter.LengthFilter(StreamProfiles.MAX_NAME + 8)});
            field.setText(current);
            field.setSelectAllOnFocus(true);
            container.addView(field);
            form.addView(container);
            AlertDialog dialog = new NavigationDialogBuilder(activity).setTitle(title).setView(form)
                    .setPositiveButton(android.R.string.ok, null).setNegativeButton(android.R.string.cancel, null).create();
            dialog.setOnShowListener(ignored -> dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
                String name = field.getText().toString();
                StreamProfiles.NameProblem problem = StreamProfiles.load(activity).checkName(name, exceptId);
                if (problem != null) {
                    container.setError(problem == StreamProfiles.NameProblem.EMPTY ? getString(R.string.profiles_name_empty) :
                            problem == StreamProfiles.NameProblem.TOO_LONG ?
                                    getString(R.string.profiles_name_too_long, StreamProfiles.MAX_NAME) :
                                    getString(R.string.profiles_name_taken));
                    return;
                }
                dialog.dismiss();
                listener.onName(name.trim());
            }));
            showText(dialog, field, exceptId == null ? TEXT_NEW : TEXT_RENAME, exceptId);
        }

        /** A choice of None (or the profile in use) and every profile. */
        private void pickProfile(int title, int noneLabel, String current, PickListener onPick) {
            StreamProfiles.Snapshot profiles = StreamProfiles.load(activity);
            List<String> ids = new ArrayList<>(profiles.names.keySet());
            CharSequence[] items = new CharSequence[ids.size() + 1];
            items[0] = getString(noneLabel);
            for (int i = 0; i < ids.size(); i++) items[i + 1] = profiles.name(ids.get(i));
            int checked = current == null || !ids.contains(current) ? 0 : ids.indexOf(current) + 1;
            UiHelper.showDialog(activity, new NavigationDialogBuilder(activity).setTitle(title)
                    .setSingleChoiceItems(items, checked, (dialog, which) -> {
                        onPick.onPick(which == 0 ? null : ids.get(which - 1));
                        dialog.dismiss();
                        refresh();
                    }).setNegativeButton(android.R.string.cancel, null).create());
        }

        private void pickInUse() {
            pickProfile(R.string.profiles_in_use, R.string.profiles_none, StreamProfiles.load(activity).activeId,
                    id -> StreamProfiles.setActive(activity, id));
        }

        private void pickScreen(StreamScreen screen) {
            pickProfile(R.string.profiles_screen, R.string.profiles_screen_none,
                    StreamLayers.screenProfile(StreamProfiles.load(activity), screen),
                    id -> StreamProfiles.keepForScreen(activity, screen, id));
        }

        private void pickRule(StreamLayers.Network network) {
            int title = network == StreamLayers.Network.MOBILE ? R.string.profiles_network_mobile :
                    network == StreamLayers.Network.HOME_WIFI ? R.string.profiles_network_home_wifi :
                            R.string.profiles_network_wifi;
            pickProfile(title, R.string.profiles_rule_default, StreamProfiles.load(activity).rule(network),
                    id -> StreamProfiles.setRule(activity, network, id));
        }

        private void confirmRemoveHome(String name) {
            UiHelper.showDialog(activity, new NavigationDialogBuilder(activity).startOnCancel()
                    .setTitle(getString(R.string.profiles_home_remove_title, name))
                    .setPositiveButton(R.string.profiles_home_remove, (dialog, which) -> {
                        Set<String> names = new TreeSet<>(StreamProfiles.load(activity).homeWifi);
                        names.remove(name);
                        StreamProfiles.setHomeWifi(activity, names);
                        refresh();
                    }).setNegativeButton(android.R.string.cancel, null).create());
        }

        /** Explains why Android wants location access before asking for it; reads the name once granted. */
        private void addCurrentWifiAsked() {
            if (StreamNetwork.canReadWifiName(activity)) {
                addCurrentWifi();
                return;
            }
            UiHelper.showDialog(activity, new NavigationDialogBuilder(activity).setTitle(R.string.profiles_location_title)
                    .setMessage(R.string.profiles_location_message)
                    .setPositiveButton(R.string.profiles_location_continue, (dialog, which) -> {
                        activity.requestPermissions(new String[] {Manifest.permission.ACCESS_FINE_LOCATION,
                                Manifest.permission.ACCESS_COARSE_LOCATION}, LOCATION_REQUEST);
                    }).setNegativeButton(android.R.string.cancel, null).create());
        }

        void addCurrentWifi() {
            StreamNetwork network = StreamNetwork.read(activity, true);
            if (network.wifiName == null) {
                Toast.makeText(activity, R.string.profiles_wifi_unreadable, Toast.LENGTH_LONG).show();
                refresh();
                return;
            }
            addHome(network.wifiName);
        }

        private void addHome(String name) {
            Set<String> names = new TreeSet<>(StreamProfiles.load(activity).homeWifi);
            names.add(name);
            StreamProfiles.setHomeWifi(activity, names);
            refresh();
        }

        private void typeHomeWifi(String text) {
            LinearLayout form = new LinearLayout(activity);
            form.setOrientation(LinearLayout.VERTICAL);
            int padding = Math.round(24 * getResources().getDisplayMetrics().density);
            form.setPadding(padding, padding / 3, padding, 0);
            TextInputLayout container = new TextInputLayout(activity);
            container.setHint(R.string.profiles_home_name);
            EditText field = new TextInputEditText(container.getContext());
            field.setId(R.id.profiles_wifi_field);
            field.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
            field.setSingleLine(true);
            field.setFilters(new InputFilter[] {new InputFilter.LengthFilter(32)});
            field.setText(text);
            container.addView(field);
            form.addView(container);
            AlertDialog dialog = new NavigationDialogBuilder(activity).setTitle(R.string.profiles_home_type)
                    .setView(form).setPositiveButton(android.R.string.ok, null)
                    .setNegativeButton(android.R.string.cancel, null).create();
            dialog.setOnShowListener(ignored -> dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
                String name = field.getText().toString();
                if (name.isEmpty()) {
                    container.setError(getString(R.string.profiles_name_empty));
                    return;
                }
                dialog.dismiss();
                addHome(name);
            }));
            showText(dialog, field, TEXT_HOME, null);
        }

        @Override
        public View onCreateView(LayoutInflater inflater, ViewGroup container, Bundle state) {
            View view = super.onCreateView(inflater, container, state);
            GroupedListView.adoptPage(view);
            com.limelight.ui.SubPageFocus.apply(getActivity(), view);
            return view;
        }
    }
}
