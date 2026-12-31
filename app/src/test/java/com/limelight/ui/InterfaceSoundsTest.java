package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.content.Context;
import android.media.AudioManager;
import android.os.Looper;
import android.os.SystemClock;
import android.preference.PreferenceManager;
import android.provider.Settings;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.LinearLayout;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/** nightjar#468: what a move, a press and Back sound like on a page, without any button's own help. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class InterfaceSoundsTest {
    private final BlockingQueue<Haptics.Event> heard = new LinkedBlockingQueue<>();
    private final SoundPoolProbe.Factory pools = new SoundPoolProbe.Factory();
    private ActivityController<Activity> controller;
    private Activity activity;
    private View first;
    private View second;

    @Before
    public void openPage() {
        Haptics.resetForTests();
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication())
                .edit().clear().commit();
        UiSoundscape.resetForTest();
        UiSoundscape.setPoolFactoryForTest(pools);
        UiSoundscape.preload(RuntimeEnvironment.getApplication());
        UiSoundscape.flushForTest();
        pools.only().onPlay = played -> heard.add(played.event);
        controller = Robolectric.buildActivity(Activity.class).setup().visible();
        activity = controller.get();
        LinearLayout page = new LinearLayout(activity);
        page.setOrientation(LinearLayout.VERTICAL);
        first = row(page, new View(activity));
        second = row(page, new View(activity));
        activity.setContentView(page);
        lay(page);
        assertTrue(first.requestFocus());
        Settings.System.putInt(activity.getContentResolver(), Settings.System.SOUND_EFFECTS_ENABLED, 0);
    }

    @After
    public void closePage() {
        controller.close();
        UiSoundscape.resetForTest();
        Haptics.resetForTests();
    }

    /** A view without a size takes no focus. */
    private static void lay(LinearLayout page) {
        page.measure(View.MeasureSpec.makeMeasureSpec(300, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(900, View.MeasureSpec.EXACTLY));
        page.layout(0, 0, 300, 900);
    }

    private static View row(LinearLayout page, View view) {
        view.setFocusable(true);
        view.setFocusableInTouchMode(true);
        page.addView(view, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 200));
        return view;
    }

    private Haptics.Event sound() throws InterruptedException {
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        UiSoundscape.flushForTest();
        return heard.poll(2, TimeUnit.SECONDS);
    }

    private void assertSilent() throws InterruptedException {
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        UiSoundscape.flushForTest();
        assertNull(heard.poll(300, TimeUnit.MILLISECONDS));
    }

    private void press(int key, Runnable onDown, Runnable onUp) {
        InterfaceSounds.key(activity.getWindow(), new KeyEvent(KeyEvent.ACTION_DOWN, key), event -> {
            onDown.run();
            return true;
        });
        InterfaceSounds.key(activity.getWindow(), new KeyEvent(KeyEvent.ACTION_UP, key), event -> {
            onUp.run();
            return true;
        });
    }

    private static final Runnable NOTHING = () -> { };

    @Test
    public void aMoveTicksAndAPressAgainstTheEdgeDoesNot() throws InterruptedException {
        press(KeyEvent.KEYCODE_DPAD_DOWN, () -> second.requestFocus(), NOTHING);
        assertEquals(Haptics.Event.FOCUS_TICK, sound());
        press(KeyEvent.KEYCODE_DPAD_DOWN, NOTHING, NOTHING);
        assertSilent();
    }

    /** Android's own navigation sound plays for a move, and two at once are one too many. */
    @Test
    public void aMoveLeavesTheSoundToAndroidWhereItsTouchSoundsAreOn() throws InterruptedException {
        AudioManager audio = (AudioManager) activity.getSystemService(Context.AUDIO_SERVICE);
        audio.setStreamVolume(AudioManager.STREAM_SYSTEM, 3, 0);
        assertFalse("touch sounds are off", InterfaceSounds.androidTicks(activity));
        Settings.System.putInt(activity.getContentResolver(), Settings.System.SOUND_EFFECTS_ENABLED, 1);
        assertEquals("system volume", 3, audio.getStreamVolume(AudioManager.STREAM_SYSTEM));
        assertEquals("ringer", AudioManager.RINGER_MODE_NORMAL, audio.getRingerMode());
        assertTrue(InterfaceSounds.androidTicks(activity));
        // Android moves the focus only once the views left the key alone.
        InterfaceSounds.key(activity.getWindow(), new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_DOWN), event -> false);
        assertTrue(second.requestFocus());
        assertSilent();
    }

    @Test
    public void aPressChimesOnlyWhereItDoesSomething() throws InterruptedException {
        press(KeyEvent.KEYCODE_DPAD_CENTER, NOTHING, NOTHING);
        assertSilent();
        first.setOnClickListener(view -> assertFalse("Android's click stays quiet", view.isSoundEffectsEnabled()));
        press(KeyEvent.KEYCODE_DPAD_CENTER, NOTHING, () -> first.performClick());
        assertEquals(Haptics.Event.CONFIRM, sound());
        assertTrue("and comes back for whoever else presses it", first.isSoundEffectsEnabled());
        press(KeyEvent.KEYCODE_BUTTON_B, NOTHING, NOTHING);
        assertEquals(Haptics.Event.BACK, sound());
    }

    @Test
    public void aPressThatPlayedItsOwnSoundKeepsIt() throws InterruptedException {
        first.setOnClickListener(view -> UiSoundscape.play(activity, Haptics.Event.LAUNCH_START));
        press(KeyEvent.KEYCODE_BUTTON_A, () -> first.performClick(), NOTHING);
        assertEquals(Haptics.Event.LAUNCH_START, sound());
        assertSilent();
    }

    /** Android sends an A nobody took once more, as the D-pad's centre. */
    @Test
    public void anUntakenAChimesOnceWithTheKeyThatFollowsIt() throws InterruptedException {
        first.setOnClickListener(view -> { });
        InterfaceSounds.key(activity.getWindow(), new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_A), event -> false);
        InterfaceSounds.key(activity.getWindow(), new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_A), event -> false);
        assertSilent();
        press(KeyEvent.KEYCODE_DPAD_CENTER, NOTHING, () -> first.performClick());
        assertEquals(Haptics.Event.CONFIRM, sound());
    }

    private void tap(View view, boolean cancelled) {
        touch(view, 0, cancelled ? MotionEvent.ACTION_CANCEL : MotionEvent.ACTION_UP);
    }

    /** A finger on {@code view} that ends with {@code last}, {@code moved} pixels to the right. */
    private void touch(View view, int moved, int last) {
        touch(view, moved, 10, last);
    }

    private void touch(View view, int moved, int down, int last) {
        long now = SystemClock.uptimeMillis();
        int[] at = new int[2];
        view.getLocationInWindow(at);
        for (int action : new int[] {MotionEvent.ACTION_DOWN, last}) {
            int x = at[0] + 10 + (action == last ? moved : 0);
            MotionEvent event = MotionEvent.obtain(now, now + 20, action, x, at[1] + down, 0);
            InterfaceSounds.touch(activity.getWindow(), event);
            activity.getWindow().getDecorView().dispatchTouchEvent(event);
            event.recycle();
        }
    }

    @Test
    public void aTapChimesAndAScrollDoesNot() throws InterruptedException {
        first.setFocusableInTouchMode(false);
        first.setOnClickListener(view -> { });
        tap(first, false);
        assertEquals(Haptics.Event.CONFIRM, sound());
        assertTrue(first.isSoundEffectsEnabled());
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS);
        tap(first, true);
        assertSilent();
    }

    /** A list clicks a row only once it has shown it as pressed for a moment, and makes Android's sound itself. */
    @Test
    public void aTapOnAListsRowChimesOnceWithoutAndroidsClick() throws InterruptedException {
        android.widget.ListView list = new android.widget.ListView(activity);
        list.setAdapter(new android.widget.ArrayAdapter<>(activity, android.R.layout.simple_list_item_1, new String[] {"One", "Two"}));
        java.util.List<Boolean> loud = new java.util.ArrayList<>();
        list.setOnItemClickListener((parent, view, position, id) -> {
            loud.add(list.isSoundEffectsEnabled());
            if (position == 1) UiSoundscape.play(activity, Haptics.Event.TOGGLE);
        });
        LinearLayout page = (LinearLayout) first.getParent();
        page.addView(list, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 400));
        page.measure(View.MeasureSpec.makeMeasureSpec(300, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(900, View.MeasureSpec.EXACTLY));
        page.layout(0, 0, 300, 900);
        Haptics.Event[] expected = {Haptics.Event.CONFIRM, Haptics.Event.TOGGLE};
        for (int row = 0; row < 2; row++) {
            touch(list.getChildAt(row), 0, MotionEvent.ACTION_UP);
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(200, TimeUnit.MILLISECONDS);
            assertEquals(expected[row], sound());
            assertSilent();
            assertTrue(list.isSoundEffectsEnabled());
        }
        assertEquals(java.util.Arrays.asList(false, false), loud);
    }

    /** Once a finger has rested on it for a moment, a list clicks its row in the midst of the event and marks nothing after it. */
    @Test
    public void aFingerThatRestsOnAListsRowChimesOnceWithoutAndroidsClick() throws InterruptedException {
        android.widget.ListView list = new android.widget.ListView(activity);
        list.setAdapter(new android.widget.ArrayAdapter<>(activity, android.R.layout.simple_list_item_1, new String[] {"One", "Two"}));
        java.util.List<Boolean> loud = new java.util.ArrayList<>();
        list.setOnItemClickListener((parent, view, position, id) -> loud.add(list.isSoundEffectsEnabled()));
        LinearLayout page = (LinearLayout) first.getParent();
        page.addView(list, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 400));
        lay(page);
        int[] at = new int[2];
        list.getChildAt(1).getLocationInWindow(at);
        long down = SystemClock.uptimeMillis();
        finger(MotionEvent.ACTION_DOWN, down, at[0] + 10, at[1] + 10);
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(200, TimeUnit.MILLISECONDS);
        finger(MotionEvent.ACTION_UP, down, at[0] + 10, at[1] + 10);
        assertEquals("clicked within the event, silently", java.util.Collections.singletonList(false), loud);
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(200, TimeUnit.MILLISECONDS);
        assertEquals(Haptics.Event.CONFIRM, sound());
        assertSilent();
        assertTrue(list.isSoundEffectsEnabled());
    }

    private void finger(int action, long down, int x, int y) {
        MotionEvent event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x, y, 0);
        InterfaceSounds.touch(activity.getWindow(), event);
        activity.getWindow().getDecorView().dispatchTouchEvent(event);
        event.recycle();
    }

    /** What a long press opens chimes as it opens, not when the finger or the key is let go. */
    @Test
    public void aLongPressThatOpensASheetChimesOnceAsItOpens() throws InterruptedException {
        activity.setTheme(com.limelight.R.style.AppTheme);
        first.setFocusableInTouchMode(false);
        first.setOnClickListener(view -> { });
        java.util.List<ActionSheet> sheets = new java.util.ArrayList<>();
        first.setOnLongClickListener(view -> {
            sheets.add(new ActionSheet(activity, "Options"));
            sheets.get(sheets.size() - 1).show();
            return true;
        });
        int[] at = new int[2];
        first.getLocationInWindow(at);
        long down = SystemClock.uptimeMillis();
        finger(MotionEvent.ACTION_DOWN, down, at[0] + 10, at[1] + 10);
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(900, TimeUnit.MILLISECONDS);
        assertEquals(1, sheets.size());
        assertEquals(Haptics.Event.CONFIRM, sound());
        finger(MotionEvent.ACTION_UP, down, at[0] + 10, at[1] + 10);
        assertSilent();
        sheets.get(0).dismiss();
        // One that opens by itself has no press to answer.
        new ActionSheet(activity, "Later").show();
        assertSilent();
    }

    /** A list's row that has no options is clicked when the key is let go, however long it was held. */
    @Test
    public void aKeyHeldOnAListsRowWithoutOptionsChimes() throws InterruptedException {
        android.widget.ListView list = new android.widget.ListView(activity);
        list.setAdapter(new android.widget.ArrayAdapter<>(activity, android.R.layout.simple_list_item_1, new String[] {"One", "Two"}));
        list.setOnItemLongClickListener((parent, view, position, id) -> position == 0);
        ((LinearLayout) first.getParent()).addView(list, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 400));
        lay((LinearLayout) first.getParent());
        list.setFocusableInTouchMode(true);
        assertTrue(list.requestFocus());
        long down = SystemClock.uptimeMillis();
        for (boolean pressed : new boolean[] {false, true}) {
            list.setSelection(pressed ? 1 : 0);
            lay((LinearLayout) first.getParent());
            list.setPressed(pressed);
            InterfaceSounds.key(activity.getWindow(), new KeyEvent(down, down, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_CENTER, 0), event -> true);
            InterfaceSounds.key(activity.getWindow(), new KeyEvent(down, down + 900, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_CENTER, 0), event -> {
                list.setPressed(false);
                return true;
            });
            if (pressed) assertEquals(Haptics.Event.CONFIRM, sound());
            assertSilent();
        }
    }

    /** The PCs' grid moves its ring onto a card's own button and back while the focus and the card stay the same. */
    @Test
    public void aStepOntoACardsOwnButtonTicksAlsoWhereAndroidsTouchSoundsAreOn() throws InterruptedException {
        ((AudioManager) activity.getSystemService(Context.AUDIO_SERVICE)).setStreamVolume(AudioManager.STREAM_SYSTEM, 3, 0);
        Settings.System.putInt(activity.getContentResolver(), Settings.System.SOUND_EFFECTS_ENABLED, 1);
        AdaptiveGridView grid = new AdaptiveGridView(activity);
        grid.setAdapter(new android.widget.ArrayAdapter<String>(activity, 0, new String[] {"PC"}) {
            @Override public View getView(int position, View old, ViewGroup parent) {
                // Keep the same button selected across layout passes between the two keys.
                if (old != null) return old;
                android.widget.FrameLayout card = new android.widget.FrameLayout(activity);
                View more = new View(activity);
                more.setId(com.limelight.R.id.grid_more);
                card.addView(more, 40, 40);
                return card;
            }
        });
        LinearLayout page = (LinearLayout) first.getParent();
        page.addView(grid, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 400));
        grid.setFocusableInTouchMode(true);
        lay(page);
        assertTrue(grid.requestFocus());
        grid.setSelection(0);
        lay(page);
        for (int key : new int[] {KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_DPAD_LEFT}) {
            assertEquals(key == KeyEvent.KEYCODE_DPAD_LEFT, grid.isActionMarked());
            InterfaceSounds.key(activity.getWindow(), new KeyEvent(KeyEvent.ACTION_DOWN, key), event -> grid.onKeyDown(key, event));
            assertEquals(key == KeyEvent.KEYCODE_DPAD_RIGHT, grid.isActionMarked());
            assertEquals(Haptics.Event.FOCUS_TICK, sound());
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS);
        }
    }

    /** From Android 14 on a sheet moves out after Back and is cancelled only then. */
    @Test
    public void aSheetsBackSoundsAtOnceAndNotAgainWhenItIsOut() throws InterruptedException {
        activity.setTheme(com.limelight.R.style.AppTheme);
        ActionSheet sheet = new ActionSheet(activity, "Menu");
        sheet.show();
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS);
        View panel = sheet.findViewById(com.google.android.material.R.id.design_bottom_sheet);
        BackSounds back = (BackSounds) panel.findOnBackInvokedDispatcher();
        assertEquals("the sheet's own Back", 1, back.sounding.size());
        back.sounding.values().iterator().next().onBackInvoked();
        assertEquals(Haptics.Event.BACK, heard.poll(2, TimeUnit.SECONDS));
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS);
        assertFalse(sheet.isShowing());
        assertSilent();
    }

    /** A list can fill a row anew under the finger and leave the old one marked as pressed. */
    @Test
    public void aTapNextToAViewThatStayedPressedIsSilentAndSoIsADragAcrossIt() throws InterruptedException {
        first.setOnClickListener(view -> { });
        first.setPressed(true);
        touch(second, 0, 100, MotionEvent.ACTION_UP);
        assertSilent();
        touch(first, 150, MotionEvent.ACTION_UP);
        assertSilent();
    }

    @Test
    public void aBackArrowSoundsLikeBack() throws InterruptedException {
        first.setId(com.limelight.R.id.settings_back);
        first.setOnClickListener(view -> { });
        press(KeyEvent.KEYCODE_DPAD_CENTER, NOTHING, () -> first.performClick());
        assertEquals(Haptics.Event.BACK, sound());
    }

    /** A press that closes its dialog takes the dialog's queue along. */
    @Test
    public void aDialogsButtonAndItsBackAreHeardAlthoughTheyCloseIt() throws InterruptedException {
        for (int key : new int[] {KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_BUTTON_B}) {
            activity.setTheme(com.limelight.R.style.AppTheme);
            androidx.appcompat.app.AlertDialog dialog = new NavigationDialogBuilder(activity)
                    .setMessage("Sure?").setPositiveButton("Yes", (shown, which) -> { }).create();
            dialog.show();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            android.widget.Button yes = dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE);
            yes.setFocusableInTouchMode(true);
            assertTrue(yes.requestFocus());
            View decor = dialog.getWindow().getDecorView();
            decor.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, key));
            decor.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, key));
            assertEquals(key == KeyEvent.KEYCODE_BUTTON_B ? Haptics.Event.BACK : Haptics.Event.CONFIRM, sound());
            assertFalse(dialog.isShowing());
        }
    }

    @Test
    public void aCheckBoxSoundsLikeASwitchAndATextFieldNotAtAll() throws InterruptedException {
        LinearLayout page = (LinearLayout) first.getParent();
        View box = row(page, new CheckBox((Context) activity));
        View text = row(page, new EditText(activity));
        text.setOnClickListener(view -> { });
        assertTrue(box.requestFocus());
        press(KeyEvent.KEYCODE_DPAD_CENTER, NOTHING, () -> box.performClick());
        assertEquals(Haptics.Event.TOGGLE, sound());
        assertTrue(text.requestFocus());
        press(KeyEvent.KEYCODE_ENTER, NOTHING, NOTHING);
        assertSilent();
    }

    /** Holding a card opens its options, and the key is let go over the sheet's first row. */
    @Test
    public void aKeyHeldForTheOptionsOrLetGoInAnotherWindowIsSilent() throws InterruptedException {
        first.setOnClickListener(view -> { });
        first.setOnLongClickListener(view -> true);
        long down = SystemClock.uptimeMillis();
        InterfaceSounds.key(activity.getWindow(), new KeyEvent(down, down, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_CENTER, 0), event -> true);
        InterfaceSounds.key(activity.getWindow(), new KeyEvent(down, down + 900, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_CENTER, 0), event -> true);
        assertSilent();
        try (ActivityController<Activity> other = Robolectric.buildActivity(Activity.class).setup()) {
            InterfaceSounds.key(other.get().getWindow(), new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_CENTER), event -> true);
            InterfaceSounds.key(activity.getWindow(), new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_CENTER), event -> true);
            assertSilent();
        }
        assertTrue(first.isSoundEffectsEnabled());
    }

    /** Stick calibration clicks as the key goes down, so nothing sends the D-pad's centre after an A. */
    @Test
    public void aPageThatClicksAsTheKeyGoesDownChimesOnce() throws InterruptedException {
        first.setOnClickListener(view -> assertFalse(view.isSoundEffectsEnabled()));
        InterfaceSounds.key(activity.getWindow(), new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_A), event -> first.performClick());
        assertTrue(first.isSoundEffectsEnabled());
        InterfaceSounds.key(activity.getWindow(), new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_A), event -> false);
        assertEquals(Haptics.Event.CONFIRM, sound());
        assertSilent();
    }

    /** A page of the app's own that moves the focus itself, as Up to the tabs does. */
    public static class Page extends NightjarActivity {
        final java.util.List<Integer> keys = new java.util.ArrayList<>();
        View top, bottom;
        boolean finished;

        @Override protected void onCreate(android.os.Bundle state) {
            setTheme(com.limelight.R.style.AppTheme);
            super.onCreate(state);
            LinearLayout page = new LinearLayout(this);
            page.setOrientation(LinearLayout.VERTICAL);
            top = row(page, new View(this));
            bottom = row(page, new View(this));
            setContentView(page);
            lay(page);
        }

        @Override public boolean dispatchKeyEvent(KeyEvent event) {
            keys.add(event.getKeyCode() * (event.getAction() == KeyEvent.ACTION_DOWN ? 1 : -1));
            if (event.getKeyCode() == KeyEvent.KEYCODE_DPAD_UP && event.getAction() == KeyEvent.ACTION_DOWN) return top.requestFocus();
            return super.dispatchKeyEvent(event);
        }

        @Override public void finish() {
            finished = true;
            super.finish();
        }
    }

    @Test
    public void aMoveThePageMakesItselfTicksAlsoWhereAndroidsTouchSoundsAreOn() throws InterruptedException {
        ((AudioManager) activity.getSystemService(Context.AUDIO_SERVICE)).setStreamVolume(AudioManager.STREAM_SYSTEM, 3, 0);
        Settings.System.putInt(activity.getContentResolver(), Settings.System.SOUND_EFFECTS_ENABLED, 1);
        try (ActivityController<Page> made = Robolectric.buildActivity(Page.class).setup().visible()) {
            Page page = made.get();
            assertTrue(page.bottom.requestFocus());
            assertTrue(InterfaceSounds.androidTicks(page));
            View decor = page.getWindow().getDecorView();
            assertTrue(decor.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_UP)));
            decor.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_UP));
            assertEquals(Haptics.Event.FOCUS_TICK, sound());
            assertEquals("each key arrives once", java.util.Arrays.asList(19, -19), page.keys);
        }
    }

    /** Seen on a TV: Back did nothing on the pages without one of their own, since Android's never reached the window. */
    @Test
    public void aPageWithoutABackOfItsOwnKeepsAndroidsAndItsOwnIsHeard() throws InterruptedException {
        ActivityController<com.limelight.preferences.QrScanActivity> made =
                Robolectric.buildActivity(com.limelight.preferences.QrScanActivity.class);
        // The manifest's enableOnBackInvokedCallback, which Robolectric doesn't read.
        org.robolectric.util.ReflectionHelpers.setField(
                org.robolectric.util.ReflectionHelpers.<Object>getField(made.get(), "mActivityInfo"), "privateFlags", 1 << 2);
        try (made) {
            made.setup().visible();
            Object window = org.robolectric.util.ReflectionHelpers.getField(
                    made.get().getWindow().getOnBackInvokedDispatcher(), "mActualDispatcher");
            assertNotNull(org.robolectric.util.ReflectionHelpers.callInstanceMethod(window, "getTopCallback"));
            // What a page closes itself, such as its search, comes through androidx.
            java.util.List<String> closed = new java.util.ArrayList<>();
            made.get().getOnBackPressedDispatcher().addCallback(new androidx.activity.OnBackPressedCallback(true) {
                @Override public void handleOnBackPressed() { closed.add("search"); }
            });
            org.robolectric.util.ReflectionHelpers.<android.window.OnBackInvokedCallback>callInstanceMethod(window, "getTopCallback")
                    .onBackInvoked();
            assertEquals(java.util.Collections.singletonList("search"), closed);
            assertEquals(Haptics.Event.BACK, sound());
        }
    }

    /** From Android 14 on no key tells of Back: the page's own callback runs, or Android closes the page. */
    @Test
    public void aBackAndroidHandlesItselfIsHeardOnce() throws InterruptedException {
        java.util.List<android.window.OnBackInvokedCallback> held = new java.util.ArrayList<>();
        BackSounds back = new BackSounds(new android.window.OnBackInvokedDispatcher() {
            @Override public void registerOnBackInvokedCallback(int priority, android.window.OnBackInvokedCallback callback) {
                held.add(callback);
            }
            @Override public void unregisterOnBackInvokedCallback(android.window.OnBackInvokedCallback callback) {
                assertTrue(held.remove(callback));
            }
        }, does -> InterfaceSounds.back(activity, does));
        java.util.List<String> calls = new java.util.ArrayList<>();
        android.window.OnBackAnimationCallback own = new android.window.OnBackAnimationCallback() {
            @Override public void onBackCancelled() { calls.add("cancelled"); }
            @Override public void onBackInvoked() { calls.add("invoked"); }
        };
        android.window.OnBackInvokedCallback plain = () -> calls.add("plain");
        back.registerOnBackInvokedCallback(0, own);
        back.registerOnBackInvokedCallback(0, plain);
        ((android.window.OnBackAnimationCallback) held.get(0)).onBackCancelled();
        assertSilent();
        held.get(0).onBackInvoked();
        assertEquals(Haptics.Event.BACK, sound());
        // Pressed again at once, it is heard again.
        held.get(1).onBackInvoked();
        assertEquals(Haptics.Event.BACK, sound());
        assertEquals(java.util.Arrays.asList("cancelled", "invoked", "plain"), calls);
        back.unregisterOnBackInvokedCallback(own);
        back.unregisterOnBackInvokedCallback(plain);
        assertTrue(held.isEmpty());
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS);
        try (ActivityController<Page> made = Robolectric.buildActivity(Page.class).setup().visible()) {
            assertTrue(made.get().getOnBackInvokedDispatcher() instanceof BackSounds);
            made.get().finishAfterTransition();
            assertTrue(made.get().finished);
            assertEquals(Haptics.Event.BACK, sound());
            made.get().finishAfterTransition();
            assertSilent();
        }
    }

    @Test
    public void aSheetSoundsLikeBackWhenItIsClosedAndLikeAPressWhenAKeyOpensIt() throws InterruptedException {
        activity.setTheme(com.limelight.R.style.AppTheme);
        ActionSheet sheet = new ActionSheet(activity, "Menu");
        press(KeyEvent.KEYCODE_BUTTON_X, NOTHING, sheet::show);
        assertEquals(Haptics.Event.CONFIRM, sound());
        press(KeyEvent.KEYCODE_BUTTON_X, NOTHING, NOTHING);
        assertSilent();
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS);
        sheet.cancel();
        assertEquals(Haptics.Event.BACK, sound());
        assertFalse(sheet.isShowing());
        sheet.cancel();
        assertSilent();
    }

    /** A small button in a larger row takes a finger that comes down beside it. */
    @Test
    public void aTapBesideASmallButtonThatTakesItChimes() throws InterruptedException {
        first.setFocusableInTouchMode(false);
        first.setOnClickListener(view -> { });
        first.setPressed(true);
        MotionEvent up = MotionEvent.obtain(0, 20, MotionEvent.ACTION_UP, 10, 210, 0);
        MotionEvent down = MotionEvent.obtain(0, 0, MotionEvent.ACTION_DOWN, 10, 210, 0);
        int[] at = new int[2];
        first.getLocationInWindow(at);
        down.offsetLocation(at[0], at[1]);
        up.offsetLocation(at[0], at[1]);
        InterfaceSounds.touch(activity.getWindow(), down);
        InterfaceSounds.touch(activity.getWindow(), up);
        assertEquals(Haptics.Event.CONFIRM, sound());
    }

    @Test
    public void withTheSoundsOffAndroidsOwnClickStays() throws InterruptedException {
        android.preference.PreferenceManager.getDefaultSharedPreferences(activity).edit()
                .putBoolean(com.limelight.preferences.PreferenceConfiguration.UI_SOUNDS_PREF_STRING, false).commit();
        java.util.List<Boolean> loud = new java.util.ArrayList<>();
        first.setOnClickListener(view -> loud.add(view.isSoundEffectsEnabled()));
        press(KeyEvent.KEYCODE_DPAD_CENTER, NOTHING, () -> first.performClick());
        assertSilent();
        assertEquals(java.util.Collections.singletonList(true), loud);
    }
}
