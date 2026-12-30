/** A restore that keeps the saved look is a clean launcher restart. */
package com.limelight.ui;

import android.app.Application;

import com.limelight.backup.BackupSyncActivity;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class PluginSessionTest {
    @Test public void restoringTwiceDuringStartupKeepsTheLookAndItsCleanRecord() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        BackupSyncActivity screen = Robolectric.buildActivity(BackupSyncActivity.class).get();
        PluginSession.resume(screen);
        try {
            PluginSession.choose(app, "use", "high-score", "coin");
            assertEquals("high-score", PluginSession.id());
            for (int i = 0; i < 2; i++) {
                assertFalse(PluginStore.read(app).getJSONObject("guard").isNull("started_ms"));
                PluginSession.beginRestore(app);
                // Older backups leave the device's look store intact.
                PluginSession.endRestore(app);
                assertEquals("high-score", PluginSession.id());
                assertEquals(0, PluginStore.read(app).getJSONObject("guard").getInt("failures"));
            }
        } finally {
            PluginSession.pause(screen);
            PluginSession.stop(screen);
        }
    }
}
