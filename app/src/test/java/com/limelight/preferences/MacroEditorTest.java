/** The shortcut dialog's timed fields and D-pad actions. */
package com.limelight.preferences;

import android.app.Application;
import android.view.View;
import android.view.ViewGroup;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.ui.MacroEditor;
import com.limelight.ui.TvScreensPreviewTest;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.List;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class MacroEditorTest {
    private static List<EditText> fields(ViewGroup group) {
        List<EditText> result = new ArrayList<>();
        for (int i = 0; i < group.getChildCount(); i++) {
            View child = group.getChildAt(i);
            if (child instanceof EditText edit) result.add(edit);
            if (child instanceof ViewGroup nested) result.addAll(fields(nested));
        }
        return result;
    }

    private static void press(ViewGroup group, int label) {
        ArrayList<View> found = new ArrayList<>();
        String text = group.getContext().getString(label);
        group.findViewsWithText(found, text, View.FIND_VIEWS_WITH_TEXT);
        TextView button = (TextView) found.get(0);
        assertTrue(button.isFocusable());
        assertTrue(button.requestFocus());
        for (int action : new int[]{android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.ACTION_UP}) {
            assertTrue(button.dispatchKeyEvent(new android.view.KeyEvent(action, android.view.KeyEvent.KEYCODE_DPAD_CENTER)));
        }
        TvScreensPreviewTest.settle((KeyboardShortcutsActivity) group.getContext());
    }

    @Test public void addReorderRestoreRemoveAndSaveTheDefaultAsAClassicChord() {
        try (var controller = Robolectric.buildActivity(KeyboardShortcutsActivity.class).setup()) {
            LinearLayout parent = new LinearLayout(controller.get());
            parent.setOrientation(LinearLayout.VERTICAL);
            // The real editor scrolls as rows are added. Give a newly focused row room to lay out.
            ScrollView scroll = new ScrollView(controller.get());
            scroll.addView(parent);
            controller.get().setContentView(scroll);
            MacroEditor editor = new MacroEditor(parent, null, () -> { });
            TvScreensPreviewTest.leaveTouchMode(controller.get());
            TvScreensPreviewTest.settle(controller.get());
            editor.firstChord().setText("CTRL+C");
            EditText hold = fields(parent).get(1);
            assertEquals("100", hold.getText().toString());
            hold.setText("40");
            assertEquals(40, editor.build("id", "Copy").macro.hold(0));
            hold.setText("100");
            assertNull(editor.build("id", "Copy").macro);
            press(parent, R.string.macro_add);
            List<EditText> fields = fields(parent);
            assertEquals(6, fields.size());
            assertSame(fields.get(3), parent.findFocus());
            fields.get(3).setText("CTRL+V");
            fields.get(4).setText("60");
            fields.get(5).setText("150");
            press(parent, R.string.keyboard_shortcuts_move_up);
            android.os.Bundle draft = new android.os.Bundle();
            editor.save(draft);
            editor.restore(draft);
            assertEquals("CTRL + V (60 ms) → 150 ms → CTRL + C (100 ms)", editor.build("id", "Copy").summary());
            press(parent, R.string.macro_remove);
            assertNull(editor.build("id", "Copy").macro);
        }
    }
}
