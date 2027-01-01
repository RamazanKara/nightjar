/** A restore that keeps the saved look is a clean launcher restart. */
package com.limelight.ui;

import android.app.Application;

import com.limelight.R;
import com.limelight.backup.BackupSyncActivity;

import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowToast;
import org.robolectric.util.ReflectionHelpers;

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
            PluginSession.choose(app, "own", "", "");
            PluginSession.pause(screen);
            PluginSession.stop(screen);
        }
    }

    @Test public void missingSavedLookFallsBackToOwnLookAndNotifiesOnce() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        ShadowToast.reset();
        JSONObject saved = new JSONObject().put("id", "retired-look").put("palette", "violet").put("name", "Retired");
        assertTrue(PluginStore.write(app, new JSONObject().put("saved", saved).put("guard", new JSONObject())));
        ReflectionHelpers.setStaticField(PluginSession.class, "state", null);
        ReflectionHelpers.setStaticField(PluginSession.class, "active", new JSONObject());
        ReflectionHelpers.setStaticField(PluginSession.class, "background", false);
        BackupSyncActivity screen = Robolectric.buildActivity(BackupSyncActivity.class).get();
        PluginSession.resume(screen);
        try {
            assertEquals("", PluginSession.id());
            assertEquals("", PluginStore.read(app).getJSONObject("saved").optString("id"));
            assertEquals(app.getString(R.string.plugin_missing, "Retired"), ShadowToast.getTextOfLatestToast());
            assertEquals(1, ShadowToast.shownToastCount());
            PluginSession.pause(screen);
            PluginSession.stop(screen);
            ReflectionHelpers.setStaticField(PluginSession.class, "state", null);
            ReflectionHelpers.setStaticField(PluginSession.class, "background", false);
            PluginSession.resume(screen);
            assertEquals("", PluginSession.id());
            assertEquals(1, ShadowToast.shownToastCount());
        } finally {
            PluginSession.pause(screen);
            PluginSession.stop(screen);
        }
    }
}
