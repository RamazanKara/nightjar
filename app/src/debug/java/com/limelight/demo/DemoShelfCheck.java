/** Check actual shelf geometry after a remote focus move in the TV demo (--ez checkShelf true). */
package com.limelight.demo;

import android.app.Activity;
import android.graphics.Rect;
import android.util.Log;
import android.view.View;

import com.limelight.R;
import com.limelight.ui.PluginSession;

final class DemoShelfCheck {
    private DemoShelfCheck() {}

    static void check(Activity activity) {
        View list = activity.findViewById(R.id.console_list);
        View card = list.findFocus();
        if (card == null || card == list || !list.isAttachedToWindow()) return;
        Rect clip = list.getClipBounds();
        if (clip == null) throw new AssertionError("Expected the TV list clip");
        int[] location = new int[2];
        list.getLocationInWindow(location);
        clip.offset(location[0], location[1]);
        View cover = card.findViewById(R.id.console_cover_frame);
        View title = card.findViewById(R.id.console_title);
        if (cover == null && title == null) return; // A section heading or its View button.
        String result = PluginSession.id() + " trial=" + PluginSession.trial()
                + " font=" + activity.getResources().getConfiguration().fontScale
                + " list=" + clip + " cover=" + bounds(cover) + " title=" + bounds(title)
                + " hints=" + activity.findViewById(R.id.home_hints).isShown();
        boolean fits = fits(clip, cover) && fits(clip, title)
                && ((cover != null && cover.isShown()) || (title != null && title.isShown()))
                && activity.findViewById(R.id.home_hints).isShown() != PluginSession.trial();
        Log.i("NjShelfCheck", (fits ? "PASS " : "FAIL ") + result);
    }

    private static Rect bounds(View view) {
        if (view == null || !view.isShown()) return null;
        int[] at = new int[2];
        view.getLocationInWindow(at);
        return new Rect(at[0], at[1], at[0] + view.getWidth(), at[1] + view.getHeight());
    }

    private static boolean fits(Rect clip, View view) {
        Rect rect = bounds(view);
        return rect == null || !rect.isEmpty() && clip.contains(rect);
    }
}
