package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

/**
 * The pairing panel: the PIN in four large tabular digits that fit a small phone, the PC and where to type it, the wait beside
 * Cancel; at the foot of an upright phone and in the middle elsewhere; and a failure in the danger colour.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, qualifiers = "w412dp-h915dp-port-night-xhdpi")
public class PairingCinemaSheetTest {
    private static void idle() {
        Shadows.shadowOf(Looper.getMainLooper()).idle();
    }

    private static View cancel(AlertDialog dialog) {
        return dialog.findViewById(R.id.pairing_cinema_cancel);
    }

    private static String text(AlertDialog dialog, int id) {
        return ((TextView) dialog.findViewById(id)).getText().toString();
    }

    @Test
    public void onlyAPhoneHeldUprightGetsThePanelAtItsFoot() {
        assertTrue(PairingCinemaSheet.atFoot(GlassForm.PHONE, true));
        assertFalse("a short window has no room under its middle", PairingCinemaSheet.atFoot(GlassForm.PHONE, false));
        assertFalse(PairingCinemaSheet.atFoot(GlassForm.HANDHELD, false));
        assertFalse(PairingCinemaSheet.atFoot(GlassForm.TELEVISION, false));
        assertFalse(PairingCinemaSheet.atFoot(GlassForm.TELEVISION, true));
    }

    @Test
    public void slotsShareTheRoomOfASmallPhone() {
        assertEquals("room to spare: the cell's own width", 64, PinSlots.cellWidth(332, 4, 64, 8));
        assertEquals("a 320 dp phone: narrower cells, the same gaps", 54, PinSlots.cellWidth(240, 4, 64, 8));
        assertEquals(0, PinSlots.cellWidth(10, 4, 64, 8));
        assertEquals(0, PinSlots.cellWidth(100, 0, 64, 8));
        for (int room = 0; room < 600; room += 7) {
            for (int slots = 1; slots <= 8; slots++) {
                int width = PinSlots.cellWidth(room, slots, 64, 8);
                assertTrue(width >= 0 && width <= 64);
                if (width > 0) assertTrue("the row stays in its room", width * slots + 8 * (slots - 1) <= room);
            }
        }
    }

    @Test
    public void thePinIsFourEvenlySpreadTabularDigitsWithNothingAroundThem() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup()) {
            PinSlots digits = new PinSlots(controller.get());
            float size = controller.get().getResources().getDimension(R.dimen.pair_pin_text);
            digits.setReading(size);
            digits.setRange(4, 4);
            digits.show("0417");
            // A 320 dp phone leaves the row 256 dp.
            digits.measure(View.MeasureSpec.makeMeasureSpec(512, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            digits.layout(0, 0, 512, digits.getMeasuredHeight());
            assertEquals(4, digits.getChildCount());
            for (int i = 0; i < 4; i++) {
                TextView digit = (TextView) digits.getChildAt(i);
                assertEquals("equal shares of the row", 128, digit.getWidth());
                assertEquals(128 * i, digit.getLeft());
                assertEquals("no box around a digit", null, digit.getBackground());
                assertEquals("tabular figures", "tnum", digit.getFontFeatureSettings());
                assertEquals(size, digit.getTextSize(), .5f);
                assertTrue("a digit's line fits", digit.getHeight() >= size);
                assertEquals(String.valueOf("0417".charAt(i)), digit.getText().toString());
                assertFalse("nothing is typed here: no digit is ringed", digit.isActivated());
                assertTrue("the digit fits its share", digit.getPaint().measureText("8") < digit.getWidth());
            }
            assertEquals("0417", digits.shown().toString());
        }
    }

    @Test
    public void thePinIsSpokenDigitByDigit() {
        assertEquals("0 4 1 7", PairingCinemaSheet.spoken("0417"));
        assertEquals("", PairingCinemaSheet.spoken(""));
    }

    @Test
    public void aPinFitsWhenTextAndInterfaceAreBothEnlargedAndRecoversAfterResizing() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup()) {
            PinSlots digits = new PinSlots(controller.get());
            digits.setReading(288);
            digits.show("0842");
            for (int room : new int[] {360, 1200}) {
                digits.measure(View.MeasureSpec.makeMeasureSpec(room, View.MeasureSpec.EXACTLY),
                        View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
                digits.layout(0, 0, room, digits.getMeasuredHeight());
                for (int i = 0; i < digits.getChildCount(); i++) {
                    TextView digit = (TextView) digits.getChildAt(i);
                    assertTrue(digit.getPaint().measureText("8") < digit.getWidth());
                    assertTrue(digit.getTextSize() <= digit.getHeight());
                    if (room == 1200) assertEquals(288, digit.getTextSize(), .5f);
                }
            }
        }
    }

    @Test
    public void onAnUprightPhoneThePanelStandsAtTheFootWithThePcItsPinAndWhereToTypeIt() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            int[] cancelled = {0};
            AlertDialog dialog = PairingCinemaSheet.show(controller.get(), "Tower", "0417", R.string.pair_guide_generic, null, () -> cancelled[0]++);
            idle();
            assertTrue(dialog.isShowing());
            assertEquals(Gravity.BOTTOM, dialog.getWindow().getAttributes().gravity & Gravity.VERTICAL_GRAVITY_MASK);
            assertEquals("Tower", text(dialog, R.id.pairing_cinema_pc));
            PinSlots cells = dialog.findViewById(R.id.pairing_cinema_pin);
            assertEquals("0417", cells.shown().toString());
            assertEquals(4, cells.getChildCount());
            assertEquals("0 4 1 7", cells.getContentDescription().toString());
            assertEquals(144f, ((TextView) cells.getChildAt(0)).getTextSize(), .5f);
            assertEquals("no box around the PIN", null, cells.getChildAt(0).getBackground());
            assertEquals(controller.get().getString(R.string.pair_guide_generic), text(dialog, R.id.pairing_cinema_where));
            assertEquals(controller.get().getString(R.string.pair_guide_enter), text(dialog, R.id.pairing_cinema_enter));
            assertEquals(controller.get().getString(R.string.pairing), text(dialog, R.id.pairing_cinema_state));
            assertEquals(View.VISIBLE, dialog.findViewById(R.id.pairing_cinema_spinner).getVisibility());
            assertEquals(View.VISIBLE, cancel(dialog).getVisibility());
            assertNotEquals("Cancel is the only way on", View.VISIBLE, dialog.getButton(AlertDialog.BUTTON_POSITIVE).getVisibility());

            cancel(dialog).performClick();
            idle();
            assertEquals(1, cancelled[0]);
            assertFalse(dialog.isShowing());
        }
    }

    @Test
    public void backCancelsThePairing() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            int[] cancelled = {0};
            AlertDialog dialog = PairingCinemaSheet.show(controller.get(), "Tower", "0417", R.string.pair_guide_generic, null, () -> cancelled[0]++);
            idle();
            dialog.onBackPressed();
            idle();
            assertEquals(1, cancelled[0]);
            assertFalse(dialog.isShowing());
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void remoteAndControllerCanCancelWithoutAHiddenFocusStop() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            int[] cancellations = {0};
            for (int key : new int[] {KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_ESCAPE}) {
                AlertDialog dialog = PairingCinemaSheet.show(controller.get(), "Den", "0147",
                        R.string.pair_guide_devices, "Handheld", () -> cancellations[0]++);
                idle();
                TvScreensPreviewTest.leaveTouchMode(dialog.getWindow());
                assertEquals(java.util.Collections.emptyList(), TvAudit.findings(dialog));
                View cancel = cancel(dialog);
                assertTrue(cancel.isFocusedByDefault());
                assertEquals("Up from Cancel must not end on the words", null, cancel.focusSearch(View.FOCUS_UP));
                assertTrue(cancel.getHeight() >= controller.get().getResources().getDimensionPixelSize(R.dimen.touch_target));
                dialog.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, key));
                dialog.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, key));
                idle();
                assertFalse(dialog.isShowing());
            }
            assertEquals(2, cancellations[0]);
        }
    }

    @Test
    @Config(qualifiers = "w640dp-h360dp-land-night-xhdpi")
    public void aLandscapePhoneCanReadThePcPinAndBothStepsAtOnce() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            AlertDialog dialog = PairingCinemaSheet.show(controller.get(), "Living room PC", "0147",
                    R.string.pair_guide_devices, "Nightjar Handheld", () -> { });
            idle();
            View body = dialog.findViewById(R.id.pairing_cinema_body);
            assertTrue(body.getHeight() > 0);
            assertFalse(body.canScrollVertically(1));
            assertTrue(dialog.findViewById(R.id.pairing_cinema_enter).isShown());
            assertTrue(cancel(dialog).isShown());
            dialog.dismiss();
        }
    }

    @Test
    @Config(qualifiers = "de-w640dp-h360dp-land-night-xhdpi")
    public void dpadScrollsLongDirectionsAndLeavesCancelReachable() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication())
                .edit().putString(Motion.REDUCE_MOTION, Motion.REDUCE).commit();
        RuntimeEnvironment.setFontScale(2f);
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            AlertDialog dialog = PairingCinemaSheet.show(controller.get(), "Wohnzimmer", "0147",
                    R.string.pair_guide_devices, "Handheld", () -> { });
            idle();
            View body = dialog.findViewById(R.id.pairing_cinema_body);
            View cancel = cancel(dialog);
            assertTrue(cancel.requestFocusFromTouch());
            assertTrue(body.canScrollVertically(1));
            dialog.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_DOWN));
            dialog.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_DOWN));
            assertTrue(body.getScrollY() > 0);
            assertTrue(cancel.hasFocus());
            assertTrue(cancel.performClick());
            idle();
            assertFalse(dialog.isShowing());
        } finally {
            RuntimeEnvironment.setFontScale(1f);
        }
    }

    @Test
    public void aPairingThatNeedsNothingTypedOnlyWaits() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            AlertDialog dialog = PairingCinemaSheet.show(controller.get(), "Tower", null, R.string.pair_guide_devices, "Handheld", () -> { });
            idle();
            assertEquals(View.GONE, dialog.findViewById(R.id.pairing_cinema_pin).getVisibility());
            assertEquals(View.GONE, dialog.findViewById(R.id.pairing_cinema_steps).getVisibility());
            assertEquals("", text(dialog, R.id.pairing_cinema_where));
            assertEquals("", text(dialog, R.id.pairing_cinema_enter));
            assertEquals(0, ((PinSlots) dialog.findViewById(R.id.pairing_cinema_pin)).getChildCount());
            assertEquals(controller.get().getString(R.string.pairing), text(dialog, R.id.pairing_cinema_state));
            assertEquals(View.VISIBLE, dialog.findViewById(R.id.pairing_cinema_wait).getVisibility());
            dialog.dismiss();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-night-xhdpi")
    public void heldSidewaysThePanelStandsInTheMiddleWithTheSameDigits() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            assertEquals(GlassForm.HANDHELD, GlassForm.of(controller.get()));
            AlertDialog dialog = PairingCinemaSheet.show(controller.get(), null, "0417", R.string.pair_guide_generic, null, () -> { });
            idle();
            assertNotEquals(Gravity.BOTTOM, dialog.getWindow().getAttributes().gravity & Gravity.VERTICAL_GRAVITY_MASK);
            PinSlots cells = dialog.findViewById(R.id.pairing_cinema_pin);
            assertEquals(144f, ((TextView) cells.getChildAt(0)).getTextSize(), .5f);
            assertEquals("a PC with no name leaves no empty line", View.GONE, dialog.findViewById(R.id.pairing_cinema_pc).getVisibility());
            dialog.dismiss();
        }
    }

    @Test
    public void withReducedMotionTheWordSaysItAlone() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication())
                .edit().putString(Motion.REDUCE_MOTION, Motion.REDUCE).commit();
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            AlertDialog dialog = PairingCinemaSheet.show(controller.get(), "Tower", "0417", R.string.pair_guide_generic, null, () -> { });
            idle();
            assertEquals(View.GONE, dialog.findViewById(R.id.pairing_cinema_spinner).getVisibility());
            assertEquals(View.VISIBLE, dialog.findViewById(R.id.pairing_cinema_state).getVisibility());
            dialog.dismiss();
        }
    }

    @Test
    public void aFailureStandsWhereThePinStoodInTheDangerColourWithTryAgain() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            int[] retried = {0};
            String explanation = "The PIN was wrong. Try again with the new one.\n\nCode 403";
            AlertDialog dialog = PairingCinemaSheet.showFailure(controller.get(), "Pair with PC", explanation, () -> retried[0]++);
            idle();
            assertTrue(dialog.isShowing());
            assertEquals(Gravity.BOTTOM, dialog.getWindow().getAttributes().gravity & Gravity.VERTICAL_GRAVITY_MASK);
            TextView reason = dialog.findViewById(android.R.id.message);
            assertEquals("The PIN was wrong. Try again with the new one.", reason.getText().toString());
            assertEquals(MaterialColors.getColor(reason, androidx.appcompat.R.attr.colorError), reason.getCurrentTextColor());
            assertNotEquals(MaterialColors.getColor(reason, com.google.android.material.R.attr.colorOnSurface), reason.getCurrentTextColor());
            assertEquals(controller.get().getString(R.string.pair_try_again), dialog.getButton(AlertDialog.BUTTON_POSITIVE).getText().toString());
            assertNotEquals(View.VISIBLE, dialog.getButton(AlertDialog.BUTTON_NEGATIVE).getVisibility());
            assertNotEquals(View.VISIBLE, dialog.getButton(AlertDialog.BUTTON_NEUTRAL).getVisibility());
            View details = dialog.findViewById(R.id.conn_error_details);
            assertTrue(details.isFocusable());
            details.performClick();
            assertEquals(explanation, reason.getText().toString());
            details.performClick();
            assertEquals("The PIN was wrong. Try again with the new one.", reason.getText().toString());
            assertEquals(0, retried[0]);
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            idle();
            assertEquals(1, retried[0]);
        }
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-notnight-xhdpi")
    public void showDetailsLooksLikeEveryOtherQuietButton() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            AlertDialog dialog = PairingCinemaSheet.showFailure(controller.get(), "Pair with PC", "The PIN was wrong.\n\nCode 403", () -> { });
            idle();
            TextView details = dialog.findViewById(R.id.conn_error_details);
            assertEquals(MaterialColors.getColor(details, com.google.android.material.R.attr.colorOnSurface), details.getCurrentTextColor());
            ViewGroup room = (ViewGroup) details.getParent();
            assertFalse("its focus ring is drawn around it", room.getClipChildren() || room.getClipToPadding());
            assertTrue(Math.min(room.getPaddingTop(), room.getPaddingStart()) >= PageMetrics.ringReach(controller.get()));
            assertEquals("the button starts where the message does",
                    dialog.<TextView>findViewById(android.R.id.message).getPaddingStart(), room.getPaddingStart());
            dialog.dismiss();
        }
    }

    @Test
    public void aFailureWithNothingToTryAgainOnlyCloses() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            AlertDialog dialog = PairingCinemaSheet.showFailure(controller.get(), "Pair with PC", "The PC is offline.", null);
            idle();
            assertEquals(controller.get().getString(android.R.string.ok), dialog.getButton(AlertDialog.BUTTON_POSITIVE).getText().toString());
            assertNotEquals(View.VISIBLE, dialog.getButton(AlertDialog.BUTTON_NEGATIVE).getVisibility());
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            idle();
            assertFalse(dialog.isShowing());
        }
    }
}
