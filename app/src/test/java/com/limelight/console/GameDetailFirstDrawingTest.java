package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.view.View;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

/** What a game's page shows before it has read the PC again. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameDetailFirstDrawingTest extends GameDetailOpenPlayCase {
    private GameDetailModel model() {
        return ReflectionHelpers.getField(screen, "model");
    }

    @Test
    public void thePageOpensWithWhatIsSavedOfTheGame() throws Exception {
        open(true, null, null, false);
        // Well under the 250 ms that bundle the news of a PC.
        readsDone();
        assertNotNull("drawn while the page comes in", model());
        assertEquals("Portal", model().title);
        assertFalse("not read from the PC yet", ReflectionHelpers.<Boolean>getField(screen, "modelLive"));
        View play = screen.findViewById(R.id.hero_play);
        assertTrue(play.isEnabled());
        assertTrue(screen.findViewById(R.id.detail_profile).isEnabled());
        loaded();
        assertEquals("Portal", model().title);
    }

    @Test
    public void anAutomaticStartWaitsForThePcAsBefore() throws Exception {
        open(true, null, null, true);
        readsDone();
        assertNull(model());
        loaded();
        assertNotNull(model());
    }
}
