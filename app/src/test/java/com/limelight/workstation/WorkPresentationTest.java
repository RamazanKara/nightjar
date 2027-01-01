/** Offline tests for the external-display Work presentation manager. */
package com.limelight.workstation;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.os.Bundle;
import android.view.Display;
import android.view.View;
import android.widget.FrameLayout;

import androidx.appcompat.app.AppCompatActivity;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.util.Arrays;
import java.util.Collections;

/** Covers scale/rotation mapping and safe external-display lifecycle cleanup. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class WorkPresentationTest {
    public static final class TestScreen extends AppCompatActivity {
        @Override
        protected void onCreate(Bundle savedInstanceState) {
            setTheme(R.style.AppTheme);
            super.onCreate(savedInstanceState);
            setContentView(new FrameLayout(this));
        }
    }

    private static WorkHostState.Display display(long id, int width, int height, int scale,
                                                 String orientation, boolean primary) {
        return new WorkHostState.Display(id, 0, 0, width, height, scale, orientation, primary);
    }

    @Test
    public void scaleFactorIsClampedToUsableRange() {
        assertEquals(1f, WorkPresentation.scaleFactor(
                display(1, 1920, 1080, 100, "landscape", true)), 0.001f);
        assertEquals(1.25f, WorkPresentation.scaleFactor(
                display(2, 1080, 1920, 125, "portrait", false)), 0.001f);
        assertEquals(0.25f, WorkPresentation.scaleFactor(
                display(3, 1920, 1080, 5, "landscape", false)), 0.001f);
        assertEquals(4f, WorkPresentation.scaleFactor(
                display(4, 1920, 1080, 900, "landscape", false)), 0.001f);
    }

    @Test
    public void portraitAndFlippedOrientationsRotatePresentationContent() {
        assertEquals(0, WorkPresentation.rotationDegrees(
                display(1, 1920, 1080, 100, "landscape", true)));
        assertEquals(90, WorkPresentation.rotationDegrees(
                display(2, 1080, 1920, 100, "portrait", false)));
        assertEquals(180, WorkPresentation.rotationDegrees(
                display(3, 1920, 1080, 100, "landscape_flipped", false)));
        assertEquals(270, WorkPresentation.rotationDegrees(
                display(4, 1080, 1920, 100, "portrait_flipped", false)));
    }

    @Test
    public void displayPresentationCarriesScaleRotationSurfaceAndLabel() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState.Display portrait = display(-1829384756, 1080, 1920, 125, "portrait", false);
            Display physical = activity.getWindowManager().getDefaultDisplay();
            WorkPresentation.WorkDisplayPresentation presentation =
                    new WorkPresentation.WorkDisplayPresentation(activity, physical, portrait, 2);

            assertEquals(portrait, presentation.virtualDisplay());
            assertNotNull(presentation.surfaceView());
            assertNotNull(presentation.content());
            assertNotNull(presentation.labelView());
            assertEquals(1.25f, presentation.content().getScaleX(), 0.001f);
            assertEquals(1.25f, presentation.content().getScaleY(), 0.001f);
            assertEquals(90f, presentation.content().getRotation(), 0.001f);
            String label = presentation.labelView().getText().toString();
            assertTrue(label.contains("Second desktop display 2"));
            assertTrue(label.contains("1080 × 1920"));
            assertTrue(label.contains("125%"));
            assertTrue(label.contains("Portrait"));
        }
    }

    @Test
    public void displayPresentationWiresInputRouterBlankCoverAndSurfaceHost() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState.Display display = display(2, 1080, 1920, 125, "portrait", false);
            Display physical = activity.getWindowManager().getDefaultDisplay();
            WorkPresentation.WorkDisplayPresentation presentation =
                    new WorkPresentation.WorkDisplayPresentation(activity, physical, display, 1);
            WorkInputRouter router = new WorkInputRouter(new WorkTestBridge(), null);
            presentation.setInputRouter(router);
            presentation.surfaceHost().measure(
                    View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY));
            presentation.surfaceHost().layout(0, 0, 1080, 1920);
            assertTrue(router.hasViewport());
            assertTrue(presentation.isBlanked());
            presentation.setBlanked(false);
            assertFalse(presentation.isBlanked());
            assertEquals(View.GONE, presentation.surfaceHost().blankCover().getVisibility());
            presentation.setBlanked(true);
            assertEquals(View.VISIBLE, presentation.surfaceHost().blankCover().getVisibility());
        }
    }

    @Test
    public void managerStartsUpdatesAndStopsSafelyWithoutExternalDisplays() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkPresentation presentation = new WorkPresentation(activity);
            assertEquals(0, presentation.mappedDisplayCount());
            assertTrue(presentation.mappedPhysicalDisplayIds().isEmpty());
            assertNull(presentation.mappedVirtualDisplay(1));
            assertNull(presentation.presentationFor(1));

            presentation.updateVirtualDisplays(Arrays.asList(
                    display(1, 1920, 1080, 100, "landscape", true),
                    display(2, 1080, 1920, 125, "portrait", false)));
            assertFalse(presentation.mappedPhysicalDisplayIds().contains(Display.DEFAULT_DISPLAY));

            presentation.start();
            presentation.start();
            assertEquals(0, presentation.mappedDisplayCount());
            presentation.updateVirtualDisplays(Collections.emptyList());
            presentation.stop();
            presentation.stop();
            assertEquals(0, presentation.mappedDisplayCount());
        }
    }
}
