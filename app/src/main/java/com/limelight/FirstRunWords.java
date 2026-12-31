package com.limelight;

import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.graphics.Typeface;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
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

import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.BooleanSupplier;

/**
 * The first run's words and actions, for {@link PcViewChrome}: what the search does and, until a PC is found, the three steps to a
 * first one. Where this device itself keeps every PC away, the second step says so and the first action opens the settings for it.
 */
final class FirstRunWords {
    /** What a network of this device is to the search for the PC. */
    private enum Reach {
        LAN, MOBILE, VPN, OTHER;

        static Reach of(NetworkCapabilities has) {
            // A VPN also has the transport of what it runs over, which is a network of its own.
            if (has.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) return VPN;
            if (has.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) || has.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
                    || has.hasTransport(NetworkCapabilities.TRANSPORT_USB)) return LAN;
            return has.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) ? MOBILE : OTHER;
        }
    }

    /** Android lists no network for this device's own hotspot, which the PC can be on. */
    @VisibleForTesting
    static BooleanSupplier ownNetwork = MdnsDiscoveryAgent::hasLocalNetwork;

    /** How long "searching" stands before the words say that no PC was found yet. */
    private static final long SETTLED_MS = 8000;
    /** Where the PC's app comes from: set off in the words, since it has to be typed on the PC. */
    private static final String SITE = "rubylight.de";

    private final PcView view;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable write = this::write;
    private TextView message, hint, router;
    private View steps, vpn;
    private GlassButton settings, scan, add;
    private boolean camera;
    /** There is a PC to pair with: the words say how. */
    private boolean found;
    /** When the search for a first PC began; negative while none runs. */
    private long since = -1;
    /** This device's networks, null where Android does not say, and what tells of changes while the search runs. */
    private Map<Network, Reach> networks;
    private ConnectivityManager.NetworkCallback changes;

    FirstRunWords(PcView view) {
        this.view = view;
    }

    void bind() {
        message = view.findViewById(R.id.discovery_message);
        hint = view.findViewById(R.id.discovery_hint);
        steps = view.findViewById(R.id.first_run_steps);
        router = view.findViewById(R.id.first_run_router);
        settings = view.findViewById(R.id.discovery_settings);
        vpn = view.findViewById(R.id.discovery_vpn);
        scan = view.findViewById(R.id.discovery_scan);
        add = view.findViewById(R.id.discovery_add);
        // Nobody holds a TV's webcam up to the PC's screen: there the code stays a choice of Add PC.
        camera = GlassForm.of(view) != GlassForm.TELEVISION && QrScanActivity.hasCamera(view);
        ((TextView) view.findViewById(R.id.first_run_app)).setText(getTheApp(view));
        ((TextView) view.findViewById(R.id.first_run_appears)).setText(camera ? R.string.first_run_step_scan : R.string.first_run_step_appears);
        settings.setOnClickListener(v -> open(Settings.ACTION_WIFI_SETTINGS));
        vpn.setOnClickListener(v -> open(Settings.ACTION_VPN_SETTINGS));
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
        handler.removeCallbacks(write);
        if (runs) handler.postDelayed(write, SETTLED_MS);
        follow(runs);
        write();
    }

    void setFound(boolean found) {
        if (this.found == found) return;
        this.found = found;
        search(false);
    }

    void stop() {
        handler.removeCallbacks(write);
        follow(false);
    }

    /** Looks what this device is on; while the search {@code runs}, Android tells of every change. */
    @SuppressWarnings("deprecation")
    private void follow(boolean runs) {
        ConnectivityManager connectivity = view.getSystemService(ConnectivityManager.class);
        if (connectivity == null) return;
        try {
            if (changes != null) connectivity.unregisterNetworkCallback(changes);
            changes = null;
            if (!runs && networks != null) return;
            Map<Network, Reach> now = new ConcurrentHashMap<>();
            for (Network network : connectivity.getAllNetworks()) {
                NetworkCapabilities has = connectivity.getNetworkCapabilities(network);
                if (has != null) now.put(network, Reach.of(has));
            }
            networks = now;
            if (!runs) return;
            changes = new ConnectivityManager.NetworkCallback() {
                @Override public void onCapabilitiesChanged(Network network, NetworkCapabilities has) {
                    Reach reach = Reach.of(has);
                    if (now.put(network, reach) != reach) handler.post(write);
                }

                @Override public void onLost(Network network) {
                    if (now.remove(network) != null) handler.post(write);
                }
            };
            connectivity.registerNetworkCallback(new NetworkRequest.Builder()
                    .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN).build(), changes);
        } catch (RuntimeException e) {
            // Some devices refuse to say. The usual step is right for most.
            networks = null;
            changes = null;
        }
    }

    /** The first of the actions that show: the ruby one while no PC is found, and where the focus starts. */
    View first() {
        return settings.getVisibility() == View.VISIBLE ? settings : scan.getVisibility() == View.VISIBLE ? scan : add;
    }

    /** The second step, or why no PC shows up. A VPN hides it only sometimes, and many need theirs: it waits for an empty search. */
    @VisibleForTesting
    static int step(boolean lan, boolean mobile, boolean vpn, boolean settled) {
        if (!lan) return mobile ? R.string.first_run_mobile_data : R.string.first_run_offline;
        return vpn && settled ? R.string.first_run_vpn : R.string.first_run_step_router;
    }

    private void write() {
        if (message == null) return;
        boolean settled = since >= 0 && SystemClock.uptimeMillis() - since >= SETTLED_MS;
        int step = found || networks == null ? R.string.first_run_step_router
                : step(networks.containsValue(Reach.LAN) || ownNetwork.getAsBoolean(),
                        networks.containsValue(Reach.MOBILE), networks.containsValue(Reach.VPN), settled);
        boolean offline = step == R.string.first_run_offline, blocked = offline || step == R.string.first_run_mobile_data;
        write(message, found ? R.string.first_run_choose : settled || offline ? R.string.first_run_none : R.string.searching_pc);
        hint.setVisibility(found ? View.VISIBLE : View.GONE);
        steps.setVisibility(found ? View.GONE : View.VISIBLE);
        write(router, step);
        router.setTextColor(MaterialColors.getColor(router, blocked ? R.attr.glassWarn : com.google.android.material.R.attr.colorOnSurfaceVariant));
        scan.setVisibility(camera && !found ? View.VISIBLE : View.GONE);
        show(settings, blocked);
        show(vpn, step == R.string.first_run_vpn);
        scan.setMoon(!blocked);
        // Once there is a PC its Pair is ruby, and Add PC steps down.
        add.setMoon(!found && first() == add);
    }

    /** A button that goes leaves the focus to the first. */
    private void show(View button, boolean shown) {
        boolean focused = button.isFocused();
        button.setVisibility(shown ? View.VISIBLE : View.GONE);
        if (focused && !shown) first().requestFocus();
    }

    /** The lines are read out as they change, so the same words are not set again. */
    private void write(TextView line, int words) {
        String text = view.getString(words);
        if (!TextUtils.equals(text, line.getText())) line.setText(text);
    }

    private void open(String settings) {
        for (String page : new String[] {settings, Settings.ACTION_SETTINGS}) {
            try {
                view.startActivity(new Intent(page));
                return;
            } catch (ActivityNotFoundException | SecurityException e) {
                // A TV may have no page of its own for it.
            }
        }
    }
}
