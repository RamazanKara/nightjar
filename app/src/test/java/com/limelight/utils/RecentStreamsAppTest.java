package com.limelight.utils;

import android.content.Context;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.io.File;

import static org.junit.Assert.assertArrayEquals;

/** With the app's own start, which every one of its processes goes through. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class RecentStreamsAppTest {
    @After
    public void clear() {
        RecentStreams.clear();
    }

    @Test public void theAppSavesRowsWhereItsOtherProcessesSeeThem() {
        Context app = RuntimeEnvironment.getApplication();
        File directory = new File(app.getNoBackupFilesDir(), RecentStreams.DIRECTORY);
        RecentStreams.add("a stream");
        assertArrayEquals(new String[] {"00000001-main-" + com.limelight.BuildConfig.VERSION_NAME}, directory.list());
    }

    /** Below Android 9 the second screen's process is "main" too: its files still take names of their own. */
    @Test
    @Config(sdk = 27)
    public void belowAndroid9AProcessPutsItsNumberIntoTheName() {
        Context app = RuntimeEnvironment.getApplication();
        File directory = new File(app.getNoBackupFilesDir(), RecentStreams.DIRECTORY);
        org.robolectric.shadows.ShadowProcess.setPid(4321);
        RecentStreams.keepIn(app);
        RecentStreams.add("a stream");
        assertArrayEquals(new String[] {"00000001-main4321-" + com.limelight.BuildConfig.VERSION_NAME}, directory.list());
    }
}
