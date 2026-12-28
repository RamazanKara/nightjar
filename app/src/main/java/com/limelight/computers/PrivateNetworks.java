/** Nightjar-only private network memberships beside Play over the internet. */
package com.limelight.computers;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;
import android.preference.PreferenceManager;
import android.view.View;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.RadioGroup;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.BuildConfig;
import com.limelight.R;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.UiHelper;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.File;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.Supplier;

public final class PrivateNetworks {
    private static volatile boolean tailscale, zerotier, saved;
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
                hasTailscale, hasZeroTier))) return;
        saved = !"[]".equals(NightjarJni.privateNetworksStatus());
        if (!BuildConfig.NETWORK_SDKS) return;
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        prefs.registerOnSharedPreferenceChangeListener(CHANGES);
        EDITS.execute(() -> syncEnabled(prefs));
        // The APK extracts these with useLegacyPackaging. Loading a provider just to
        // ask if it is installed would start its runtime even before the user opts in.
        tailscale = hasTailscale;
        zerotier = hasZeroTier;
    }

    public static boolean offered() {
        return tailscale || zerotier || saved;
    }

    public static void show(Activity activity) {
        new PrivateNetworks(activity, tailscale, zerotier, NightjarJni::privateNetworksStatus);
    }

    private final Activity activity;
    private final AlertDialog dialog;
    private final LinearLayout memberships;
    private final View form;
    private final TextView problem;
    private final Supplier<String> read;
    private final EditText network;
    private final CheckBox routes;
    private final Runnable poll = this::refresh;
    private String previous;

    PrivateNetworks(Activity activity, boolean tailscale, boolean zerotier, Supplier<String> read) {
        this.read = read;
        this.activity = activity;
        View content = activity.getLayoutInflater().inflate(R.layout.private_networks, null);
        form = content.findViewById(R.id.network_form);
        memberships = content.findViewById(R.id.network_memberships);
        problem = content.findViewById(R.id.network_problem);
        network = content.findViewById(R.id.network_value);
        routes = content.findViewById(R.id.network_routes);
        RadioGroup providers = content.findViewById(R.id.network_provider);
        TextView ts = content.findViewById(R.id.network_tailscale);
        TextView zt = content.findViewById(R.id.network_zerotier);
        ts.setText("Tailscale");
        zt.setText("ZeroTier");
        ts.setVisibility(tailscale ? View.VISIBLE : View.GONE);
        zt.setVisibility(zerotier ? View.VISIBLE : View.GONE);
        form.setVisibility(tailscale || zerotier ? View.VISIBLE : View.GONE);
        TextView label = content.findViewById(R.id.network_label);
        providers.setOnCheckedChangeListener((group, id) -> {
            label.setText(id == ts.getId() ? R.string.private_networks_server : R.string.private_networks_id);
            network.setText("");
            routes.setChecked(false);
            problem.setVisibility(View.GONE);
        });
        providers.check(tailscale ? ts.getId() : zt.getId());
        content.findViewById(R.id.network_add).setOnClickListener(v -> {
            String provider = providers.getCheckedRadioButtonId() == ts.getId() ? "tailscale" : "zerotier";
            String value = network.getText().toString().trim();
            boolean accept = routes.isChecked();
            edit(() -> NightjarJni.privateNetworksConfigure(provider, value, accept), true);
        });
        dialog = new NavigationDialogBuilder(activity).setTitle(R.string.private_networks_title)
                .setView(content).setNegativeButton(R.string.host_details_close, null).create();
        UiHelper.showDialog(activity, dialog, d -> memberships.removeCallbacks(poll));
        refresh();
    }

    private void edit(Supplier<String> action, boolean adding) {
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
                if (!dialog.isShowing()) return;
                form.setVisibility(visibility);
                memberships.setVisibility(View.VISIBLE);
                problem.setVisibility(View.GONE);
                if (!"".equals(error)) {
                    problem.setText(error);
                    problem.setVisibility(View.VISIBLE);
                } else if (adding) {
                    network.setText("");
                    routes.setChecked(false);
                }
                refresh();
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
            saved = profiles.length() != 0;
            memberships.removeAllViews();
            for (int i = 0; i < profiles.length(); i++) profile(profiles.getJSONObject(i));
            previous = status;
        } catch (JSONException ignored) {
            // The status may contain a one-time sign-in URL. Never log the payload or parser error.
            problem.setText(R.string.ws_files_state_failed);
            problem.setVisibility(View.VISIBLE);
        }
    }

    private void profile(JSONObject profile) throws JSONException {
        String id = profile.getString("id");
        String name = ("tailscale".equals(profile.getString("provider")) ? "Tailscale" : "ZeroTier")
                + " " + profile.optString("network");
        String detail = profile.optString("detail");
        String state = profile.getString("state");
        String status;
        switch (state) {
            case "online": status = activity.getString(R.string.pc_status_online) + " · " + detail; break;
            case "approve": status = activity.getString(R.string.private_networks_approve) + " " + detail; break;
            case "error": status = activity.getString(R.string.ws_files_state_failed) + " · " + detail; break;
            case "login": status = ""; break;
            default: status = activity.getString(R.string.conn_establishing_title);
        }
        TextView summary = new TextView(activity);
        summary.setTextAppearance(R.style.TextAppearance_Nightjar_Body);
        summary.setPadding(0, activity.getResources().getDimensionPixelSize(R.dimen.space_l), 0, 0);
        summary.setText(name.trim());
        if (profile.optBoolean("acceptRoutes")) summary.append("\n" + activity.getString(R.string.private_networks_routes));
        if (!status.isEmpty()) summary.append("\n" + status);
        memberships.addView(summary);
        if ("login".equals(state)) action(R.string.private_networks_login, v -> signIn(detail));
        action(R.string.profiles_home_remove, v -> UiHelper.showDialog(activity,
                new NavigationDialogBuilder(activity).startOnCancel().setTitle(name.trim())
                        .setPositiveButton(R.string.profiles_home_remove,
                                (d, which) -> edit(() -> NightjarJni.privateNetworksRemove(id), false))
                        .setNegativeButton(android.R.string.cancel, null).create()));
    }

    private void action(int label, View.OnClickListener click) {
        Button button = (Button) activity.getLayoutInflater().inflate(R.layout.settings_button, memberships, false);
        button.setText(label);
        button.setOnClickListener(click);
        memberships.addView(button);
    }

    private void signIn(String url) {
        if (url.startsWith("https://")) {
            try {
                activity.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url))
                        .addCategory(Intent.CATEGORY_BROWSABLE).addFlags(Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS));
                return;
            } catch (ActivityNotFoundException | SecurityException ignored) {
                // A TV may have no browser.
            }
        }
        problem.setText(R.string.private_networks_browser);
        problem.setVisibility(View.VISIBLE);
    }
}
