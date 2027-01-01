/** Optional native captures of the actual connecting and recovery dialogs with Nightjar's demo artwork. */
package com.limelight.ui;

import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.graphics.BitmapFactory;
import android.preference.PreferenceManager;
import android.util.DisplayMetrics;

import com.limelight.R;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.io.File;
import java.io.IOException;

@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class)
public class ConnectingPreviewTest {
    private File directory;

    @Before public void captures() {
        directory = ScreenShots.directory("connecting");
    }

    @After public void restore() {
        InputSource.remember(InputSource.NONE);
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit()
                .remove(AppTheme.HIGH_CONTRAST).remove(AppTheme.THEME).remove(Motion.REDUCE_MOTION).commit();
        RuntimeEnvironment.setFontScale(1f);
    }

    private void capture(Activity activity, ConnectingScreen screen, String name) throws IOException {
        DisplayMetrics size = activity.getResources().getDisplayMetrics();
        ScreenShots.fit(activity, size.widthPixels, size.heightPixels);
        // The layer behind the art is baked on a worker.
        for (int i = 0; i < 10; i++) {
            try {
                Thread.sleep(30);
            } catch (InterruptedException e) {
                throw new IllegalStateException(e);
            }
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
        }
        ScreenShots.capture(activity, screen.dialog(), size.widthPixels, size.heightPixels, new File(directory, name + ".png"));
    }

    private void stages(String form) throws IOException {
        try (var controller = Robolectric.buildActivity(ConnectingScreenTest.Stream.class).setup().visible();
             var art = controller.get().getAssets().open("demo/art/2.jpg")) {
            Activity activity = controller.get();
            var cover = BitmapFactory.decodeStream(art);
            ConnectingScreen screen = ConnectingScreen.show(activity, "Racing Game", "Living room PC",
                    activity.getString(R.string.conn_establishing_title), null, () -> { });
            screen.showCover(cover);
            // The longest line on the menu: a controller's four buttons. A reconnect, below, has none.
            screen.showMenuHint(StreamMenuHint.inHand(activity, InputSource.PAD, true,
                    com.limelight.preferences.PreferenceConfiguration.DEFAULT_GAMEPAD_MENU_COMBO, "off"));
            capture(activity, screen, form + "-starting");
            screen.showMenuHint(null);
            screen.setWord(activity.getString(R.string.lost_connection));
            screen.setDetail(activity.getString(R.string.stream_recovery_attempt, 2, 5));
            if (form.equals("phone")) capture(activity, screen, form + "-dropped");
            screen.setWord(activity.getString(R.string.open_play_waiting_network));
            capture(activity, screen, form + "-retry");
            screen.showCurtain(activity.getString(R.string.launch_curtain_opening),
                    activity.getString(R.string.launch_curtain_sign_in_any), "Racing Game", () -> { });
            capture(activity, screen, form + "-attention");
            screen.showCurtain(null, activity.getString(R.string.launch_curtain_steam_updating)
                    + " · " + LaunchCurtainController.localSize(activity, "14.7 GB"), null, true, () -> { });
            capture(activity, screen, form + "-steam");
            screen.showCurtain(null, activity.getString(R.string.launch_curtain_steam_paused),
                    LaunchCurtainController.downloaded(activity, "3.2", "8.1 GB"), true, () -> { });
            capture(activity, screen, form + "-steam-paused");
            assertTrue(screen.dialog().findViewById(R.id.conn_show_screen).getWidth() > 0);
            screen.dismiss();
            ConnectingScreen failed = ConnectingScreen.failure(activity, "Racing Game", "Living room PC", cover,
                    activity.getString(R.string.conn_terminated_title),
                    activity.getString(R.string.lost_connection) + "\n\n" + activity.getString(R.string.stream_recovery_stopped),
                    new ConnectingScreen.Failure() {
                        @Override public int retryLabel() { return R.string.stream_reconnect; }
                        @Override public void onTryAgain() { }
                        @Override public void onBack() { }
                        @Override public CharSequence testNetwork() { return null; }
                        @Override public CharSequence streamSettings() {
                            return ConnectingScreen.settingsLine(activity, 1920, 1080, 60, 20000);
                        }
                    });
            failed.showFailure();
            capture(activity, failed, form + "-ended");
            failed.dismiss();
            // The longest body: a stream a firewall blocks, with the ports to allow.
            ConnectingScreen blocked = ConnectingScreen.failure(activity, "Racing Game", "Living room PC", cover,
                    activity.getString(R.string.conn_error_title),
                    activity.getString(R.string.startup_stream_blocked) + "\n\n"
                            + activity.getString(R.string.check_ports_msg) + "\nTCP 48010\nUDP 47998\nUDP 47999\nUDP 48000",
                    new ConnectingScreen.Failure() {
                        @Override public void onTryAgain() { }
                        @Override public void onBack() { }
                        @Override public CharSequence testNetwork() { return null; }
                    });
            blocked.showFailure();
            capture(activity, blocked, form + "-blocked");
            blocked.dismiss();
        }
    }

    @Test @Config(qualifiers = "w393dp-h851dp-port-night-xhdpi")
    public void phoneNight() throws IOException {
        stages("phone");
    }

    @Test @Config(qualifiers = "de-w360dp-h640dp-port-notnight-xhdpi")
    public void narrowPhoneDay() throws IOException {
        RuntimeEnvironment.setFontScale(2f);
        stages("phone-de-large");
    }

    @Test @Config(qualifiers = "w851dp-h393dp-land-night-xhdpi")
    public void phoneSteamLandscape() throws IOException {
        stages("phone-landscape");
    }

    @Test @Config(qualifiers = "de-w851dp-h393dp-land-night-xhdpi")
    public void phoneLandscape() throws IOException {
        RuntimeEnvironment.setFontScale(2f);
        stages("landscape-de-large");
    }

    @Test @Config(qualifiers = "de-w851dp-h393dp-land-night-xhdpi")
    public void unavailableStarts() throws IOException {
        RuntimeEnvironment.setFontScale(2f);
        InputSource.remember(InputSource.KEYBOARD);
        try (var controller = Robolectric.buildActivity(ConnectingScreenTest.Stream.class).setup().visible()) {
            for (boolean settings : new boolean[] {false, true}) {
                ConnectingScreen screen = ConnectingScreenTest.blockedStart(controller.get(), settings);
                screen.showFailure();
                capture(controller.get(), screen, settings ? "landscape-de-large-resolution" : "landscape-de-large-pairing");
                screen.dismiss();
            }
        }
    }

    @Test @Config(qualifiers = "ja-w960dp-h540dp-land-night-xhdpi")
    public void handheldOled() throws IOException {
        InputSource.remember(InputSource.PAD);
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit()
                .putString(AppTheme.THEME, AppTheme.THEME_OLED_BLACK)
                .putString(Motion.REDUCE_MOTION, Motion.REDUCE).commit();
        stages("handheld-ja-oled");
    }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void tvHighContrast() throws IOException {
        InputSource.remember(InputSource.REMOTE);
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit()
                .putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        stages("tv-high-contrast");
    }
}
