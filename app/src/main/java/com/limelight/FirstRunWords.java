package com.limelight;

import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.graphics.Typeface;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.text.Spannable;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.TextUtils;
import android.text.style.ForegroundColorSpan;
import android.text.style.StyleSpan;
import android.view.View;
import android.widget.TextView;

import androidx.annotation.VisibleForTesting;

import com.google.android.material.color.MaterialColors;
import com.limelight.nvstream.mdns.MdnsDiscoveryAgent;
import com.limelight.preferences.QrScanActivity;
import com.limelight.ui.GlassButton;
import com.limelight.ui.GlassForm;

import java.util.function.BooleanSupplier;

/**
 * The first run's words and actions, for {@link PcViewChrome}: what the search does and, until a PC is found, the three steps to a
 * first one. Where this device itself keeps every PC away, the second step says so and the first action opens the settings for it.
 */
final class FirstRunWords {
    /** Why no PC can show up here, as far as Android knows it. */
    enum Trouble {
        NONE(R.string.first_run_step_router, 0, null),
        OFFLINE(R.string.first_run_offline, R.string.first_run_wifi_settings, Settings.ACTION_WIFI_SETTINGS),
        MOBILE_DATA(R.string.first_run_mobile_data, R.string.first_run_wifi_settings, Settings.ACTION_WIFI_SETTINGS),
        VPN(R.string.first_run_vpn, R.string.first_run_vpn_settings, Settings.ACTION_VPN_SETTINGS);

        final int words, button;
        final String settings;

        Trouble(int words, int button, String settings) {
            this.words = words;
            this.button = button;
            this.settings = settings;
        }

        /** {@code near}: a network other than mobile data and a VPN. A VPN hides PCs only sometimes, so it waits for an empty search. */
        static Trouble of(boolean near, boolean mobile, boolean vpn, boolean settled) {
            if (vpn && (near || !mobile)) return settled ? VPN : NONE;
            return near ? NONE : mobile ? MOBILE_DATA : OFFLINE;
        }

        @SuppressWarnings("deprecation")
        static Trouble now(Context context, boolean settled) {
            ConnectivityManager connectivity = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
            if (connectivity == null) return NONE;
            boolean near = false, mobile = false, vpn = false;
            try {
                for (Network network : connectivity.getAllNetworks()) {
                    NetworkCapabilities has = connectivity.getNetworkCapabilities(network);
                    if (has == null) continue;
                    // A VPN also has the transport of what it runs over, which is a network of its own.
                    if (has.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) vpn = true;
                    else if (has.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) mobile = true;
                    else near = true;
                }
            } catch (RuntimeException e) {
                // Some devices refuse to say. The usual step is right for most.
                return NONE;
            }
            // Android lists no network for this device's own hotspot, which the PC can be on.
            return of(near || ownNetwork.getAsBoolean(), mobile, vpn, settled);
        }
    }

    @VisibleForTesting
    static BooleanSupplier ownNetwork = MdnsDiscoveryAgent::hasLocalNetwork;

    /** How long "searching" stands before the words say that no PC was found yet. */
    private static final long SETTLED_MS = 8000;
    /** How often this device's networks are looked at while no PC is there. */
    private static final long LOOK_MS = 2000;
    /** Where the PC's app comes from: set off in the words, since it has to be typed on the PC. */
    private static final String SITE = "rubylight.de";

    private final PcView view;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable look = this::look;
    private TextView message, hint, router;
    private View steps;
    private GlassButton settings, scan, add;
    private boolean camera;
    /** There is a PC to pair with: the words say how. */
    private boolean found;
    /** When the search for a first PC began; negative while none runs. */
    private long since = -1;
    private Trouble trouble = Trouble.NONE;

    FirstRunWords(PcView view) {
        this.view = view;
    }

    void bind() {
        message = view.findViewById(R.id.discovery_message);
        hint = view.findViewById(R.id.discovery_hint);
        steps = view.findViewById(R.id.first_run_steps);
        router = view.findViewById(R.id.first_run_router);
        settings = view.findViewById(R.id.discovery_settings);
        scan = view.findViewById(R.id.discovery_scan);
        add = view.findViewById(R.id.discovery_add);
        // Nobody holds a TV's webcam up to the PC's screen: there the code stays a choice of Add PC.
        camera = GlassForm.of(view) != GlassForm.TELEVISION && QrScanActivity.hasCamera(view);
        ((TextView) view.findViewById(R.id.first_run_app)).setText(getTheApp(view));
        ((TextView) view.findViewById(R.id.first_run_appears)).setText(camera ? R.string.first_run_step_scan : R.string.first_run_step_appears);
        settings.setOnClickListener(v -> openSettings());
        write();
    }

    /** The first step, with the address to type set off. */
    private static CharSequence getTheApp(Context context) {
        SpannableStringBuilder words = new SpannableStringBuilder(context.getString(R.string.first_run_step_app));
        int at = TextUtils.indexOf(words, SITE);
        if (at >= 0) setOff(context, words, at, at + SITE.length());
        return words;
    }

    private static void setOff(Context context, Spannable words, int start, int end) {
        int ink = MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0);
        words.setSpan(new StyleSpan(Typeface.BOLD), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        words.setSpan(new ForegroundColorSpan(ink), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
    }

    /** How to connect, in full: the app for the PC, the pairing, and what to do when the PC does not show up. */
    static CharSequence guide(Context context) {
        SpannableStringBuilder guide = new SpannableStringBuilder();
        CharSequence[] words = {
                context.getText(R.string.guide_app), getTheApp(context),
                context.getText(R.string.pcview_menu_pair_pc), context.getText(R.string.guide_pair),
                context.getText(R.string.guide_missing), context.getText(R.string.guide_missing_text)};
        for (int i = 0; i < words.length; i += 2) {
            if (i > 0) guide.append("\n\n");
            int start = guide.length();
            guide.append(words[i]);
            setOff(context, guide, start, guide.length());
            guide.append('\n').append(words[i + 1]);
        }
        return guide;
    }

    /** The search for a first PC begins, or ends: discovery stopped, or there is one. */
    void search(boolean runs) {
        since = runs ? SystemClock.uptimeMillis() : -1;
        look();
    }

    void setFound(boolean found) {
        if (this.found == found) return;
        this.found = found;
        search(false);
    }

    private void look() {
        handler.removeCallbacks(look);
        if (message == null) return;
        write();
        if (since >= 0) handler.postDelayed(look, LOOK_MS);
    }

    void stop() {
        handler.removeCallbacks(look);
    }

    /** The first of the actions that show: the ruby one while no PC is found, and where the focus starts. */
    View first() {
        return settings.getVisibility() == View.VISIBLE ? settings : scan.getVisibility() == View.VISIBLE ? scan : add;
    }

    private void write() {
        boolean settled = since >= 0 && SystemClock.uptimeMillis() - since >= SETTLED_MS;
        trouble = found ? Trouble.NONE : Trouble.now(view, settled);
        boolean blocked = trouble != Trouble.NONE;
        write(message, found ? R.string.first_run_choose
                : settled || trouble == Trouble.OFFLINE ? R.string.first_run_none : R.string.searching_pc);
        hint.setVisibility(found ? View.VISIBLE : View.GONE);
        steps.setVisibility(found ? View.GONE : View.VISIBLE);
        write(router, trouble.words);
        router.setTextColor(MaterialColors.getColor(router, blocked ? R.attr.glassWarn : com.google.android.material.R.attr.colorOnSurfaceVariant));
        boolean onSettings = settings.isFocused();
        if (blocked) write(settings, trouble.button);
        settings.setVisibility(blocked ? View.VISIBLE : View.GONE);
        scan.setVisibility(camera && !found ? View.VISIBLE : View.GONE);
        scan.setMoon(!blocked);
        // Once there is a PC its Pair is ruby, and Add PC steps down.
        add.setMoon(!found && first() == add);
        if (onSettings && !blocked) first().requestFocus();
    }

    /** The lines are read out as they change, so the same words are not set again. */
    private void write(TextView line, int words) {
        String text = view.getString(words);
        if (!TextUtils.equals(text, line.getText())) line.setText(text);
    }

    private void openSettings() {
        for (String page : new String[] {trouble.settings, Settings.ACTION_SETTINGS}) {
            try {
                view.startActivity(new Intent(page));
                return;
            } catch (ActivityNotFoundException | SecurityException e) {
                // A TV may have no page of its own for it.
            }
        }
    }
}
