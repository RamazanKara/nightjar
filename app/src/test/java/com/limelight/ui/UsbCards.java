package com.limelight.ui;

import com.limelight.binding.usb.UsbTable;

import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.TimeUnit;

/** The parts of the USB question, for tests of who opens it. */
public final class UsbCards {
    private UsbCards() {
    }

    /** {@code question} is a {@link UsbQuestionSheet} or a {@link UsbQuestionPanel}. */
    static UsbQuestionCard card(Object question) {
        return ReflectionHelpers.getField(question, "card");
    }

    public static UsbQuestionCard.Stage stage(Object question) {
        return card(question).stage();
    }

    public static String text(Object question) {
        return card(question).text.getText().toString();
    }

    public static String state(Object question) {
        return card(question).state.getText().toString();
    }

    /** Whether a remote's choice stands on the yes or on the no of the card over a stream. */
    public static boolean ring(UsbQuestionPanel question, boolean yes) {
        return ReflectionHelpers.getField(yes ? card(question).buttons.yes : card(question).buttons.no, "chosen");
    }

    /** Presses it at once. */
    public static void press(Object question, boolean yes) {
        (yes ? card(question).buttons.yes : card(question).buttons.no).performClick();
        ShadowLooper.idleMainLooper();
    }

    /** Presses it once it takes presses. */
    public static void answer(Object question, boolean yes) {
        ShadowLooper.idleMainLooper(UsbTable.CARD_STILL_MS, TimeUnit.MILLISECONDS);
        press(question, yes);
    }
}
