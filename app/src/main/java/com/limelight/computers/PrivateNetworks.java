/** Nightjar-only private network memberships beside Play over the internet. */
package com.limelight.computers;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Build;
import android.preference.PreferenceManager;
import android.preference.SwitchPreference;
import android.text.Editable;
import android.text.InputFilter;
import android.text.TextWatcher;
import android.view.View;
import android.view.WindowManager;
import android.view.inputmethod.InputMethodManager;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.RadioGroup;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;
import androidx.lifecycle.LiveData;
import androidx.lifecycle.MutableLiveData;

import com.limelight.BuildConfig;
import com.limelight.R;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.QrCodes;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.ui.GlassButton;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.UiHelper;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.File;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.Function;
import java.util.function.Supplier;

public final class PrivateNetworks {
    // Mirrors the membership limit in traverse::overlay.
    private static final int PROFILE_LIMIT = 8;
    private static volatile boolean tailscale, zerotier;
    private static final MutableLiveData<Boolean> OFFERED = new MutableLiveData<>();
    private static final ExecutorService EDITS = Executors.newSingleThreadExecutor();

    // SharedPreferences keeps listeners weakly. Observe changes even while
    // ComputerManagerService is stopped, including restoration of defaults.
    private static final SharedPreferences.OnSharedPreferenceChangeListener CHANGES = (prefs, key) -> {
        if (key == null || PreferenceConfiguration.INTERNET_PLAY_PREF_STRING.equals(key)) {
            EDITS.execute(() -> syncEnabled(prefs));
        }
    };

    private static void syncEnabled(SharedPreferences prefs) {
        NightjarJni.privateNetworksEnabled(prefs.getBoolean(
                PreferenceConfiguration.INTERNET_PLAY_PREF_STRING, true));
    }

    /** Runs once on the native loader thread. Network identities stay out of Android backups. */
    public static void start(Context context) {
        String libs = context.getApplicationInfo().nativeLibraryDir;
        boolean hasTailscale = libs != null && new File(libs, "librltsnet.so").isFile();
        boolean hasZeroTier = libs != null && new File(libs, "libzt.so").isFile();
        if (!"".equals(NightjarJni.privateNetworksInit(context.getNoBackupFilesDir().getAbsolutePath(),
                Build.MODEL, hasTailscale, hasZeroTier))) {
            OFFERED.postValue(false);
            return;
        }
        boolean saved = !"[]".equals(NightjarJni.privateNetworksStatus());
        if (!BuildConfig.NETWORK_SDKS) {
            loaded(false, false, saved);
            return;
        }
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        prefs.registerOnSharedPreferenceChangeListener(CHANGES);
        EDITS.execute(() -> syncEnabled(prefs));
        // The APK extracts these with useLegacyPackaging. Loading a provider just to
        // ask if it is installed would start its runtime even before the user opts in.
        loaded(hasTailscale, hasZeroTier, saved);
    }

    static void loaded(boolean hasTailscale, boolean hasZeroTier, boolean saved) {
        tailscale = hasTailscale;
        zerotier = hasZeroTier;
        OFFERED.postValue(tailscale || zerotier || saved);
    }

    /** Unset until the loader has checked both providers and saved memberships. */
    public static LiveData<Boolean> offered() {
        return OFFERED;
    }

    public static void show(Activity activity, SwitchPreference internetPlay) {
        PrivateNetworks panel = new PrivateNetworks(activity, tailscale, zerotier, NightjarJni::privateNetworksStatus,
                NightjarJni::privateNetworksLogin, NightjarJni::privateNetworksRemove);
        // Keep the settings row and its persisted value in sync. CHANGES queues the
        // native update before the next Add on the same executor.
        panel.internet.setOnCheckedChangeListener((button, checked) -> {
            internetPlay.setChecked(checked);
            panel.updateAdd();
        });
    }

    private final Activity activity;
    private final AlertDialog dialog;
    private final LinearLayout memberships;
    private final LinearLayout form;
    private final TextView problem;
    private final Supplier<String> read;
    private final Function<String, String> login;
    private final Function<String, String> remove;
    private final CheckBox internet;
    private final GlassButton advanced;
    private final TextView label;
    private final TextView hint;
    private final View add;
    private boolean zeroTier;
    private boolean full;
    private final List<String> joinedZeroTier = new ArrayList<>();
    private final EditText network;
    private final CheckBox routes;
    private final Runnable poll = this::refresh;
    private final List<Button> signInButtons = new ArrayList<>();
    private String previous;
    private AlertDialog loginDialog;
    private String loginProfile;
    private String loginUrl;
    private boolean editing;
    private boolean signingIn;
    private String signingInProfile;
    private int signInGeneration;

    PrivateNetworks(Activity activity, boolean tailscale, boolean zerotier, Supplier<String> read) {
        this(activity, tailscale, zerotier, read, null, NightjarJni::privateNetworksRemove);
    }

    PrivateNetworks(Activity activity, boolean tailscale, boolean zerotier, Supplier<String> read,
                    Function<String, String> login) {
        this(activity, tailscale, zerotier, read, login, NightjarJni::privateNetworksRemove);
    }

    PrivateNetworks(Activity activity, boolean tailscale, boolean zerotier, Supplier<String> read,
                    Function<String, String> login, Function<String, String> remove) {
        this.read = read;
        this.login = login;
        this.remove = remove;
        this.activity = activity;
        View content = activity.getLayoutInflater().inflate(R.layout.private_networks, null);
        form = content.findViewById(R.id.network_form);
        memberships = content.findViewById(R.id.network_memberships);
        problem = content.findViewById(R.id.network_problem);
        network = content.findViewById(R.id.network_value);
        routes = content.findViewById(R.id.network_routes);
        internet = content.findViewById(R.id.network_internet);
        internet.setChecked(PreferenceManager.getDefaultSharedPreferences(activity)
                .getBoolean(PreferenceConfiguration.INTERNET_PLAY_PREF_STRING, true));
        advanced = content.findViewById(R.id.network_advanced);
        label = content.findViewById(R.id.network_label);
        hint = content.findViewById(R.id.network_hint);
        add = content.findViewById(R.id.network_add);
        RadioGroup providers = content.findViewById(R.id.network_provider);
        TextView ts = content.findViewById(R.id.network_tailscale);
        TextView zt = content.findViewById(R.id.network_zerotier);
        ts.setText("Tailscale");
        zt.setText("ZeroTier");
        ts.setVisibility(tailscale ? View.VISIBLE : View.GONE);
        zt.setVisibility(zerotier ? View.VISIBLE : View.GONE);
        form.setVisibility(tailscale || zerotier ? View.VISIBLE : View.GONE);
        advanced.setOnClickListener(v -> showFields(!routes.isShown()));
        network.setFilters(new InputFilter[] { (source, start, end, dest, dstart, dend) -> {
            if (!zeroTier) return null;
            String value = source.subSequence(start, end).toString();
            String compact = value.replaceAll("[-\\s\\p{Z}]", "");
            return compact.equals(value) ? null : compact;
        } });
        network.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) {}
            @Override public void afterTextChanged(Editable s) { updateAdd(); }
        });
        providers.setOnCheckedChangeListener((group, id) -> {
            zeroTier = id == zt.getId();
            label.setText(zeroTier ? R.string.private_networks_id : R.string.private_networks_server);
            routes.setText(zeroTier ? R.string.private_networks_zerotier_routes : R.string.private_networks_routes);
            // The required ID comes before Advanced, the optional server after it.
            form.removeView(advanced);
            form.addView(advanced, form.indexOfChild(zeroTier ? routes : label));
            resetForm();
            problem.setVisibility(View.GONE);
            if (zeroTier && !full && group.isShown() && !television()) network.requestFocus();
        });
        providers.check(tailscale ? ts.getId() : zt.getId());
        add.setOnClickListener(v -> {
            if (!add.isEnabled()) return;
            String provider = zeroTier ? "zerotier" : "tailscale";
            String value = network.getText().toString().trim();
            boolean accept = routes.isChecked();
            edit(() -> NightjarJni.privateNetworksConfigure(provider, value, accept), true);
        });
        dialog = new NavigationDialogBuilder(activity).setTitle(R.string.private_networks_title)
                .setView(content).setNegativeButton(R.string.host_details_close, null).create();
        UiHelper.showDialog(activity, dialog, d -> {
            memberships.removeCallbacks(poll);
            cancelSignIn();
        });
        refresh();
    }

    private void resetForm() {
        network.setText("");
        routes.setChecked(false);
        showFields(false);
    }

    private void showFields(boolean expanded) {
        boolean visible = zeroTier || expanded;
        if (!visible && network.hasFocus()) {
            activity.getSystemService(InputMethodManager.class).hideSoftInputFromWindow(network.getWindowToken(), 0);
            network.clearFocus();
        }
        advanced.setIconResource(expanded ? R.drawable.ic_expand_less : R.drawable.ic_expand_more);
        label.setVisibility(visible ? View.VISIBLE : View.GONE);
        network.setVisibility(label.getVisibility());
        routes.setVisibility(expanded ? View.VISIBLE : View.GONE);
    }

    private void updateAdd() {
        String id = network.getText().toString();
        // Match the SDK's managed network IDs, including the reserved range.
        boolean valid = !zeroTier || (id.matches("[0-9a-fA-F]{16}")
                && !id.equals("0000000000000000") && !id.regionMatches(true, 0, "ff", 0, 2));
        int limit = full ? R.string.private_networks_error_limit
                : zeroTier && valid && joinedZeroTier.stream().anyMatch(id::equalsIgnoreCase)
                ? R.string.private_networks_error_duplicate : 0;
        hint.setText(limit != 0 ? limit : R.string.private_networks_error_zerotier_id);
        hint.setVisibility(limit != 0 || (!valid && !id.isEmpty()) ? View.VISIBLE : View.GONE);
        add.setEnabled(internet.isChecked() && limit == 0 && valid);
    }

    private void edit(Supplier<String> action, boolean adding) {
        if (editing) return;
        editing = true;
        internet.setEnabled(false);
        cancelSignIn();
        // Let the SDK finish leaving before offering another join for the same identity.
        memberships.removeCallbacks(poll);
        int visibility = form.getVisibility();
        form.setVisibility(View.GONE);
        memberships.setVisibility(View.GONE);
        problem.setText(R.string.native_applying);
        problem.setVisibility(View.VISIBLE);
        EDITS.execute(() -> {
            String error = action.get();
            activity.runOnUiThread(() -> {
                editing = false;
                internet.setEnabled(true);
                if (!dialog.isShowing()) return;
                form.setVisibility(visibility);
                memberships.setVisibility(View.VISIBLE);
                problem.setVisibility(View.GONE);
                if (!"".equals(error)) {
                    problem.setText(message(error));
                    problem.setVisibility(View.VISIBLE);
                } else if (adding) {
                    resetForm();
                }
                refresh();
                if (!adding && "".equals(error) && !memberships.isInTouchMode()) {
                    // The focused Remove button no longer exists. Leave the remote
                    // on a non-destructive control, even without an installed SDK.
                    (advanced.isShown() ? advanced : internet).requestFocus();
                }
            });
        });
    }

    private void refresh() {
        if (!dialog.isShowing()) return;
        memberships.removeCallbacks(poll);
        memberships.postDelayed(poll, 1000);
        String status = read.get();
        if (status == null || status.equals(previous)) return;
        try {
            JSONArray profiles = new JSONArray(status);
            if (!tailscale && !zerotier) OFFERED.setValue(profiles.length() != 0);
            if (loginDialog != null && !loginPending(profiles)) closeLoginCode();
            if (signingIn && !profileNeedsLogin(profiles, signingInProfile)) {
                signingIn = false;
                signingInProfile = null;
                signInGeneration++;
            }
            signInButtons.clear();
            memberships.removeAllViews();
            full = profiles.length() >= PROFILE_LIMIT;
            joinedZeroTier.clear();
            for (int i = 0; i < profiles.length(); i++) {
                JSONObject profile = profiles.getJSONObject(i);
                if ("zerotier".equals(profile.optString("provider"))) joinedZeroTier.add(profile.optString("network"));
                profile(profile);
            }
            updateAdd();
            previous = status;
        } catch (JSONException ignored) {
            // The status may contain a one-time sign-in URL. Never log the payload or parser error.
            problem.setText(R.string.ws_files_state_failed);
            problem.setVisibility(View.VISIBLE);
        }
    }

    private static boolean profileNeedsLogin(JSONArray profiles, String profileId) {
        if (profileId == null) return false;
        for (int i = 0; i < profiles.length(); i++) {
            JSONObject profile = profiles.optJSONObject(i);
            if (profile != null && profileId.equals(profile.optString("id"))
                    && "login".equals(profile.optString("state"))) {
                return true;
            }
        }
        return false;
    }

    private boolean loginPending(JSONArray profiles) {
        for (int i = 0; i < profiles.length(); i++) {
            JSONObject profile = profiles.optJSONObject(i);
            if (profile != null && loginProfile.equals(profile.optString("id"))
                    && "login".equals(profile.optString("state"))
                    && loginUrl.equals(profile.optString("detail"))) {
                return true;
            }
        }
        return false;
    }

    // Only the app's fixed validation and lifecycle messages are translation keys.
    String message(String error) {
        if (error == null) return activity.getString(R.string.ws_files_state_failed);
        switch (error) {
            case "Enter a managed 16-digit ZeroTier network ID":
                return activity.getString(R.string.private_networks_error_zerotier_id);
            case "Choose Tailscale with its default or an HTTPS coordination server, or ZeroTier":
                return activity.getString(R.string.private_networks_error_provider);
            case "Networks are unavailable":
                return activity.getString(R.string.private_networks_error_unavailable);
            case "Unsupported platform":
                return activity.getString(R.string.private_networks_error_platform);
            case "Network component is missing":
                return activity.getString(R.string.private_networks_error_missing);
            case "Turn on Play over the internet first":
                return activity.getString(R.string.private_networks_error_enable);
            case "Remove a network before adding another":
                return activity.getString(R.string.private_networks_error_limit);
            case "Network already added":
                return activity.getString(R.string.private_networks_error_duplicate);
            case "Cannot create network directory":
                return activity.getString(R.string.private_networks_error_directory);
            case "Network is being removed":
                return activity.getString(R.string.private_networks_error_removing);
            case "Network was removed":
                return activity.getString(R.string.private_networks_error_removed);
            case "Cannot save network":
                return activity.getString(R.string.private_networks_error_save);
            case "Network component is unavailable":
                return activity.getString(R.string.private_networks_error_component);
            case "Network unavailable. Check authorization and the installed component.":
                return activity.getString(R.string.private_networks_error_authorization);
            case "Invalid sign-in address":
                return activity.getString(R.string.private_networks_error_login);
            case "Cannot open network lock":
                return activity.getString(R.string.private_networks_error_lock);
            case "Network is in use by another instance":
                return activity.getString(R.string.private_networks_error_in_use);
            case "Waiting for the network to stop. Local identity retained.":
                return activity.getString(R.string.private_networks_error_stopping);
            case "Play over the internet is off":
                return activity.getString(R.string.private_networks_error_off);
            case "Could not start network":
                return activity.getString(R.string.private_networks_error_start);
            case "Restart to finish stopping the network":
                return activity.getString(R.string.private_networks_error_restart);
            case "Cannot remove network identity":
                return activity.getString(R.string.private_networks_error_forget);
            case "Unknown network":
                return activity.getString(R.string.private_networks_error_unknown);
            case "Cannot remove saved network":
                return activity.getString(R.string.private_networks_error_remove);
            case "Removal pending. Local identity retained until shutdown completes.":
                return activity.getString(R.string.private_networks_error_pending);
            default:
                return error;
        }
    }

    private void profile(JSONObject profile) throws JSONException {
        String id = profile.getString("id");
        String name = ("tailscale".equals(profile.getString("provider")) ? "Tailscale" : "ZeroTier")
                + " " + profile.optString("network");
        String detail = profile.optString("detail");
        String state = profile.getString("state");
        boolean again = profile.optBoolean("again");
        String status;
        switch (state) {
            case "online": status = activity.getString(R.string.pc_status_online) + " · " + detail; break;
            case "approve": status = activity.getString(R.string.private_networks_approve) + " " + detail; break;
            case "error": status = activity.getString(R.string.ws_files_state_failed) + " · " + message(detail); break;
            case "login": status = again ? activity.getString(R.string.private_networks_login_again) : ""; break;
            default: status = activity.getString(R.string.conn_establishing_title);
        }
        TextView summary = new TextView(activity);
        summary.setTextAppearance(R.style.TextAppearance_Nightjar_Body);
        summary.setPadding(0, activity.getResources().getDimensionPixelSize(R.dimen.space_l), 0, 0);
        summary.setText(name.trim());
        boolean zt = "zerotier".equals(profile.getString("provider"));
        if (!zt && profile.optBoolean("acceptRoutes")) {
            summary.append("\n" + activity.getString(R.string.private_networks_routes));
        }
        if (!status.isEmpty()) summary.append("\n" + status);
        memberships.addView(summary);
        if (zt) {
            CheckBox accept = new CheckBox(activity);
            accept.setText(R.string.private_networks_zerotier_routes);
            accept.setMinHeight(activity.getResources().getDimensionPixelSize(R.dimen.touch_target));
            accept.setChecked(profile.optBoolean("acceptRoutes"));
            accept.setOnCheckedChangeListener((button, checked) -> {
                previous = null;
                edit(() -> NightjarJni.privateNetworksSetRoutes(id, checked), false);
            });
            memberships.addView(accept);
        }
        if ("login".equals(state)) {
            Button signInButton = action(again ? R.string.private_networks_login_again : R.string.private_networks_login,
                    v -> signIn(id, detail));
            signInButton.setEnabled(!signingIn);
            signInButtons.add(signInButton);
        }
        action(R.string.profiles_home_remove, v -> UiHelper.showDialog(activity,
                new NavigationDialogBuilder(activity).startOnCancel().setTitle(name.trim())
                        .setPositiveButton(R.string.profiles_home_remove,
                                (d, which) -> edit(() -> remove.apply(id), false))
                        .setNegativeButton(android.R.string.cancel, null).create()));
    }

    private Button action(int label, View.OnClickListener click) {
        Button button = (Button) activity.getLayoutInflater().inflate(R.layout.settings_button, memberships, false);
        button.setText(label);
        button.setOnClickListener(click);
        memberships.addView(button);
        return button;
    }

    private void setSignInButtonsEnabled(boolean enabled) {
        for (Button button : signInButtons) {
            button.setEnabled(enabled);
        }
    }

    private void cancelSignIn() {
        signingIn = false;
        signingInProfile = null;
        signInGeneration++;
        setSignInButtonsEnabled(true);
        closeLoginCode();
    }

    private boolean television() {
        PackageManager pm = activity.getPackageManager();
        // Use the device's own configuration, not the activity's AppTheme-overridden layout mode.
        int uiMode = activity.getApplicationContext().getResources().getConfiguration().uiMode
                & Configuration.UI_MODE_TYPE_MASK;
        return uiMode == Configuration.UI_MODE_TYPE_TELEVISION
                || pm.hasSystemFeature(PackageManager.FEATURE_TELEVISION)
                || pm.hasSystemFeature(PackageManager.FEATURE_LEANBACK)
                || pm.hasSystemFeature("amazon.hardware.fire_tv");
    }

    private void signIn(String profileId, String url) {
        if (signingIn || editing) return;
        if (login == null) {
            openUrl(profileId, url);
            return;
        }
        signingIn = true;
        signingInProfile = profileId;
        int generation = ++signInGeneration;
        setSignInButtonsEnabled(false);
        problem.setVisibility(View.GONE);
        EDITS.execute(() -> {
            String fresh = login.apply(profileId);
            activity.runOnUiThread(() -> {
                if (generation != signInGeneration || !dialog.isShowing()) return;
                signingIn = false;
                signingInProfile = null;
                setSignInButtonsEnabled(true);
                if (fresh != null && fresh.startsWith("https://")) {
                    openUrl(profileId, fresh);
                } else {
                    problem.setText(fresh != null && !fresh.isEmpty()
                            ? message(fresh)
                            : activity.getString(R.string.private_networks_browser));
                    problem.setVisibility(View.VISIBLE);
                }
            });
        });
    }

    private void openUrl(String profileId, String url) {
        closeLoginCode();
        if (!television() && url.startsWith("https://")) {
            try {
                activity.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url))
                        .addCategory(Intent.CATEGORY_BROWSABLE).addFlags(Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS));
                return;
            } catch (ActivityNotFoundException | SecurityException ignored) {
                // Some devices have no browser at all.
            }
        }
        Bitmap code = url.startsWith("https://") ? QrCodes.encode(url, 512) : null;
        if (code == null) {
            problem.setText(R.string.private_networks_browser);
            problem.setVisibility(View.VISIBLE);
            return;
        }
        problem.setVisibility(View.GONE);
        View content = activity.getLayoutInflater().inflate(R.layout.private_networks_login, null);
        ((ImageView) content.findViewById(R.id.network_login_code)).setImageBitmap(code);
        loginProfile = profileId;
        loginUrl = url;
        loginDialog = new NavigationDialogBuilder(activity)
                .setTitle(R.string.private_networks_login)
                .setView(content)
                .setPositiveButton(R.string.host_details_close, null)
                .create();
        AlertDialog shown = loginDialog;
        UiHelper.showDialog(activity, shown, d -> {
            if (loginDialog == d) {
                loginDialog = null;
                loginProfile = null;
                loginUrl = null;
            }
        });
        if (shown.getWindow() != null) shown.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
    }

    private void closeLoginCode() {
        AlertDialog code = loginDialog;
        loginDialog = null;
        loginProfile = null;
        loginUrl = null;
        if (code != null) {
            try {
                code.dismiss();
            } catch (IllegalArgumentException ignored) {
                // The activity is already tearing its windows down.
            }
        }
    }
}
