package com.limelight.mic;

import android.Manifest;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;
import android.widget.Toast;

import androidx.activity.ComponentActivity;
import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.core.content.ContextCompat;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;

/**
 * Asks for the microphone (and, on Android 13 and later, the notification) and starts {@link MicOnlyService}. A
 * see-through activity with no window of its own: Android starts a microphone service only from the foreground and
 * only with the permission granted, so both happen here. Speakers only comes here once, for the notification alone.
 */
public class MicOnlyActivity extends ComponentActivity {
    private static final String EXTRA_START = "start";
    private static final String HINTS = "mic_only_hints";
    private static final String NOTIFICATIONS_ASKED = "notifications_asked";

    private final ActivityResultLauncher<String[]> permissions = registerForActivityResult(
            new ActivityResultContracts.RequestMultiplePermissions(), this::granted);

    /** Starts a Microphone only session with {@code computer}; false when the PC has no address to reach. */
    public static boolean start(Context context, ComputerDetails computer, String uniqueId) {
        Intent service = MicOnlyService.startIntent(context, computer, uniqueId);
        if (service == null) return false;
        context.startActivity(new Intent(context, MicOnlyActivity.class).putExtra(EXTRA_START, service));
        return true;
    }

    /**
     * Starts a Speakers only session with {@code computer}; false when that is not possible. The first one asks for the
     * notification, which has the Stop button. Whatever the answer, the sound starts, and it is not asked again.
     */
    public static boolean startSpeakers(Context context, ComputerDetails computer, String uniqueId) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || notificationsAllowed(context)
                || hints(context).getBoolean(NOTIFICATIONS_ASKED, false)) {
            return MicOnlyService.startSpeakers(context, computer, uniqueId);
        }
        Intent service = MicOnlyService.speakersIntent(context, computer, uniqueId);
        if (service == null) return false;
        context.startActivity(new Intent(context, MicOnlyActivity.class).putExtra(EXTRA_START, service));
        return true;
    }

    private static boolean notificationsAllowed(Context context) {
        return ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS)
                == PackageManager.PERMISSION_GRANTED;
    }

    private static android.content.SharedPreferences hints(Context context) {
        return context.getSharedPreferences(HINTS, Context.MODE_PRIVATE);
    }

    private boolean forSpeakers() {
        return MicOnlyService.isSpeakers(getIntent().getParcelableExtra(EXTRA_START));
    }

    /** The permissions to ask for: the microphone always, notifications where Android asks for them. */
    static String[] wanted(int sdk) {
        List<String> wanted = new ArrayList<>();
        wanted.add(Manifest.permission.RECORD_AUDIO);
        if (sdk >= Build.VERSION_CODES.TIRAMISU) wanted.add(Manifest.permission.POST_NOTIFICATIONS);
        return wanted.toArray(new String[0]);
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        // A recreated activity has already asked; the answer comes to the new launcher.
        if (savedInstanceState != null) return;
        List<String> missing = new ArrayList<>();
        for (String permission : wanted(Build.VERSION.SDK_INT)) {
            if (forSpeakers() && Manifest.permission.RECORD_AUDIO.equals(permission)) continue;
            if (ContextCompat.checkSelfPermission(this, permission) != PackageManager.PERMISSION_GRANTED) {
                missing.add(permission);
            }
        }
        if (missing.isEmpty()) {
            startService();
        } else {
            permissions.launch(missing.toArray(new String[0]));
        }
    }

    /**
     * One-time hint when notifications were refused: the session still runs (Android shows it in
     * the task manager), but its status, its Stop action and its ended reason live in
     * notifications, so offer the app's notification settings once.
     */
    private void maybeOfferNotificationSettings() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return;
        if (notificationsAllowed(this)) return;
        android.content.SharedPreferences hints = hints(this);
        if (hints.getBoolean("notification_hint_shown", false)) return;
        hints.edit().putBoolean("notification_hint_shown", true).apply();
        Toast.makeText(this, R.string.mic_only_notifications_hint, Toast.LENGTH_LONG).show();
        Intent intent = new Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, getPackageName());
        if (intent.resolveActivity(getPackageManager()) != null) {
            try {
                startActivity(intent);
            } catch (RuntimeException e) {
                LimeLog.warning("Microphone only: notification settings could not be opened: " + e);
            }
        }
    }

    private void granted(Map<String, Boolean> answers) {
        hints(this).edit().putBoolean(NOTIFICATIONS_ASKED, true).apply();
        if (forSpeakers()) {
            startService();
            return;
        }
        // Without notifications the session still runs; Android shows it in the task manager.
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            maybeOfferNotificationSettings();
            startService();
        } else {
            LimeLog.warning("Microphone only: the microphone permission was refused");
            Toast.makeText(this, R.string.mic_only_denied, Toast.LENGTH_LONG).show();
            finish();
        }
    }

    private void startService() {
        Intent service = getIntent().getParcelableExtra(EXTRA_START);
        if (MicOnlyService.isSpeakers(service)) {
            if (!MicOnlyService.startSpeakers(this, service)) {
                Toast.makeText(this, getString(R.string.mic_only_failed, MicOnlyService.pcName(service)), Toast.LENGTH_LONG).show();
            }
        } else if (service != null) {
            ContextCompat.startForegroundService(this, service);
        } else {
            LimeLog.warning("Microphone only: started without a PC");
        }
        finish();
    }
}
