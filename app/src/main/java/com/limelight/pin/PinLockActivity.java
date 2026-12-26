package com.limelight.pin;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.res.Configuration;
import android.graphics.Rect;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.View;
import android.widget.TextView;

import androidx.activity.OnBackPressedCallback;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.AppView;
import com.limelight.Game;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.ShortcutTrampoline;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.DpadEchoFilter;
import com.limelight.ui.NightjarActivity;
import com.limelight.utils.UiHelper;

import java.util.Arrays;
import java.util.Locale;
import java.util.concurrent.Executor;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * The PIN pad. One screen for asking (opening the app, starting a stream), for checking the current PIN before a
 * change, and for choosing a new one. Keys: touch, a remote or game pad typing a row at a time (see
 * {@link PinKeys}), and a keyboard's number keys. The digits live only in this object's arrays; none reach the
 * saved state, a log or a string.
 */
public class PinLockActivity extends NightjarActivity {
    public enum Purpose { APP, STREAM, TRAMPOLINE, VERIFY, SET }

    static final String EXTRA_PURPOSE = "pin_purpose";
    /** The stream (or shortcut) start that waits for the PIN. */
    public static final String EXTRA_NEXT = "pin_next";
    static final String EXTRA_PC_NAME = "pin_pc_name";
    static final String EXTRA_PC_UUID = "pin_pc_uuid";
    private static final String EXTRA_STARTS_APP = "pin_starts_app";
    private static final String EXTRA_RUNS_AFTER = "pin_runs_after";
    private static final String EXTRA_RECENT_HOST = "pin_recent_host";
    private static final String EXTRA_RECENT_HOST_NAME = "pin_recent_host_name";
    private static final String EXTRA_RECENT_APP_ID = "pin_recent_app_id";
    private static final String EXTRA_RECENT_TITLE = "pin_recent_title";
    private static final String EXTRA_RECENT_STABLE_ID = "pin_recent_stable_id";

    /** Tests run the key derivation on the calling thread. */
    static Executor executorForTests;

    private static Intent base(Context context, Purpose purpose) {
        return new Intent(context, PinLockActivity.class).putExtra(EXTRA_PURPOSE, purpose.name());
    }

    /** Covers the app until the PIN is entered; Back closes the app. */
    public static Intent forApp(Context context) {
        return base(context, Purpose.APP).addFlags(Intent.FLAG_ACTIVITY_NO_ANIMATION);
    }

    /** What {@link #runAfterPin} waits to run. Lost with the process, and then nothing was done without the PIN. */
    private static Runnable afterPin;

    /**
     * Runs {@code then}, on the UI thread, once the PIN for streaming on {@code uuid} was entered; at once when none is
     * asked for. A stream start right after it does not ask again: the PIN leaves it a grant.
     */
    public static void runAfterPin(Activity parent, String uuid, String pcName, Runnable then) {
        if (!PinGate.streamLocked(parent, uuid)) {
            then.run();
            return;
        }
        afterPin = then;
        parent.startActivity(base(parent, Purpose.STREAM).putExtra(EXTRA_RUNS_AFTER, true)
                .putExtra(EXTRA_PC_UUID, uuid).putExtra(EXTRA_PC_NAME, pcName));
    }

    /** Asks before {@code next}, the stream's start, runs. */
    public static Intent forStream(Context context, Intent next, ComputerDetails computer, NvApp app) {
        Intent intent = base(context, Purpose.STREAM).putExtra(EXTRA_NEXT, next)
                .putExtra(EXTRA_PC_NAME, computer.displayName());
        if (app.getRole() == NvApp.Role.STREAM) {
            // The "Continue playing" entry is made when the stream really starts, not when the PIN is asked for.
            intent.putExtra(EXTRA_RECENT_HOST, computer.uuid).putExtra(EXTRA_RECENT_HOST_NAME, computer.name)
                    .putExtra(EXTRA_RECENT_APP_ID, app.getAppId()).putExtra(EXTRA_RECENT_TITLE, app.getAppName())
                    .putExtra(EXTRA_RECENT_STABLE_ID, app.getStableId());
        }
        return intent;
    }

    /** Asks before {@code next}, a resume of the stream that the stream screen itself started and then left for this. */
    public static Intent forResume(Context context, Intent next, String pcName) {
        return base(context, Purpose.STREAM).putExtra(EXTRA_NEXT, next).putExtra(EXTRA_PC_NAME, pcName);
    }

    private void recordRecent() {
        Intent in = getIntent();
        if (!in.hasExtra(EXTRA_RECENT_HOST)) return;
        ConsoleRepository.recordLaunch(this, in.getStringExtra(EXTRA_RECENT_HOST),
                in.getStringExtra(EXTRA_RECENT_HOST_NAME),
                in.getIntExtra(EXTRA_RECENT_APP_ID, 0), in.getStringExtra(EXTRA_RECENT_TITLE),
                in.getStringExtra(EXTRA_RECENT_STABLE_ID), System.currentTimeMillis());
    }

    /**
     * Asks before a shortcut or frontend start runs again. Only the fields the shortcut screen reads are carried
     * over, and the target is always the shortcut screen: the incoming intent comes from another app.
     */
    public static Intent forTrampoline(Context context, Intent incoming, String uuid, boolean startsApp) {
        Intent again = new Intent(context, ShortcutTrampoline.class);
        for (String key : new String[] {AppView.UUID_EXTRA, AppView.NAME_EXTRA, Game.EXTRA_APP_NAME,
                Game.EXTRA_APP_ID, Game.EXTRA_APP_UUID}) {
            String value = incoming.getStringExtra(key);
            if (value != null) again.putExtra(key, value);
        }
        String artKey = incoming.getStringExtra(Game.EXTRA_APP_ART_KEY);
        if (com.limelight.grid.assets.DiskAssetLoader.isValidCacheKey(artKey)) {
            again.putExtra(Game.EXTRA_APP_ART_KEY, artKey);
        }
        for (String key : new String[] {Game.EXTRA_APP_HDR, Game.EXTRA_MONITOR_RESUME,
                ShortcutTrampoline.EXTRA_LIBRARY_ONLY}) {
            if (incoming.hasExtra(key)) again.putExtra(key, incoming.getBooleanExtra(key, false));
        }
        String name = incoming.getStringExtra(AppView.NAME_EXTRA);
        return base(context, Purpose.TRAMPOLINE).putExtra(EXTRA_NEXT, again)
                .putExtra(EXTRA_PC_UUID, uuid).putExtra(EXTRA_PC_NAME, name).putExtra(EXTRA_STARTS_APP, startsApp);
    }

    /** Checks the current PIN and answers RESULT_OK. */
    public static Intent forVerify(Context context) {
        return base(context, Purpose.VERIFY);
    }

    /** Chooses (twice) and stores a new PIN, answering RESULT_OK. */
    public static Intent forSet(Context context) {
        return base(context, Purpose.SET);
    }

    private Purpose purpose;
    private PinStore store;
    private final byte[] entry = new byte[PinStore.MAX_DIGITS];
    private int count;
    /** SET: the first entry, waiting for its confirmation. */
    private byte[] first;
    private boolean busy;
    private int dotCount;
    private int row;
    private boolean ringVisible;
    private boolean confirmReady;
    private long lockedUntilElapsed;

    private TextView title;
    private TextView subtitle;
    private TextView status;
    private View hint;
    private com.limelight.ui.PinSlots dots;
    private final View[] rows = new View[PinKeys.ROWS.length];
    private final MaterialButton[] keys = new MaterialButton[12];
    private ExecutorService worker;
    private final AtomicInteger activeStoreTasks = new AtomicInteger();
    private volatile boolean destroyed;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final DpadEchoFilter echoes = new DpadEchoFilter();
    private final Runnable countdown = this::refreshLockout;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        UiHelper.setLocale(this);
        String name = getIntent().getStringExtra(EXTRA_PURPOSE);
        try {
            purpose = Purpose.valueOf(name == null ? "" : name);
        } catch (IllegalArgumentException e) {
            purpose = Purpose.APP;
        }
        store = new PinStore(this);
        if (purpose == Purpose.APP) PinGate.setScreen(this);
        worker = Executors.newSingleThreadExecutor();
        setContentView(R.layout.activity_pin_lock);
        // Its keys take no focus, the row does the work. Left focusable, the scroller around them took the first press of a pad.
        findViewById(R.id.pin_scroll).setFocusable(false);
        title = findViewById(R.id.pin_title);
        subtitle = findViewById(R.id.pin_subtitle);
        status = findViewById(R.id.pin_status);
        hint = findViewById(R.id.pin_hint);
        dots = findViewById(R.id.pin_dots);
        rows[0] = findViewById(R.id.pin_row_0);
        rows[1] = findViewById(R.id.pin_row_1);
        rows[2] = findViewById(R.id.pin_row_2);
        rows[3] = findViewById(R.id.pin_row_3);
        int[] rowDescriptions = {R.string.pin_row_1, R.string.pin_row_2, R.string.pin_row_3, R.string.pin_row_4};
        for (int i = 0; i < rows.length; i++) {
            rows[i].setContentDescription(getString(rowDescriptions[i]));
        }
        dotCount = purpose == Purpose.SET || !store.hasPin() ? PinStore.MAX_DIGITS : store.pinLength();
        dots.setRange(Math.min(PinStore.MIN_DIGITS, dotCount), dotCount);
        placePanel();
        buildKeys();

        MaterialButton cancel = findViewById(R.id.pin_cancel);
        cancel.setContentDescription(getString(purpose == Purpose.APP ? R.string.pin_close_app : R.string.pin_cancel));
        cancel.setOnClickListener(v -> leave());
        getOnBackPressedDispatcher().addCallback(this, new OnBackPressedCallback(true) {
            @Override public void handleOnBackPressed() {
                back();
            }
        });

        ringVisible = (getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK)
                == Configuration.UI_MODE_TYPE_TELEVISION;
        render();
        updateRows();
        UiHelper.notifyNewRootView(this);
        if (purpose != Purpose.SET && !store.hasPin()) {
            // The PIN went away since this screen was asked for: nothing is left to check.
            handler.post(this::unlocked);
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (purpose == Purpose.APP && !PinGate.needsPinForApp(this)) {
            PinGate.clearScreen(this);
            finish();
            return;
        }
        refreshLockout();
    }

    @Override
    protected void onPause() {
        echoes.reset();
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        destroyed = true;
        handler.removeCallbacksAndMessages(null);
        Arrays.fill(entry, (byte) 0);
        if (first != null) Arrays.fill(first, (byte) 0);
        first = null;
        PinGate.clearScreen(this);
        if (worker != null) worker.shutdown();
        if (activeStoreTasks.get() == 0) {
            closeStore();
        }
        super.onDestroy();
    }

    private synchronized void closeStore() {
        if (store != null) {
            store.close();
            store = null;
        }
    }

    // ---- Views ----

    /** A sheet along the bottom of a phone held upright; a panel in the middle on anything else, with the stage around it. */
    private void placePanel() {
        View panel = findViewById(R.id.pin_panel);
        Configuration config = getResources().getConfiguration();
        boolean sheet = config.orientation != Configuration.ORIENTATION_LANDSCAPE && config.smallestScreenWidthDp < 600;
        panel.setBackground(sheet ? com.limelight.ui.GlassPanelDrawable.sheet(this) : com.limelight.ui.GlassPanelDrawable.dialog(this));
        if (!sheet && config.orientation != Configuration.ORIENTATION_LANDSCAPE) {
            android.widget.FrameLayout.LayoutParams params = (android.widget.FrameLayout.LayoutParams) panel.getLayoutParams();
            params.width = getResources().getDimensionPixelSize(R.dimen.content_max_width);
            params.gravity = android.view.Gravity.CENTER;
        }
        // The stage runs under the system bars. A sheet stands on the screen's edge and lifts its keys above the bar; a panel in
        // the middle stays clear of them all.
        ((com.limelight.ui.GlassHost) findViewById(R.id.pin_root)).setSafeAreaListener((left, top, right, bottom) -> {
            android.widget.FrameLayout.LayoutParams params = (android.widget.FrameLayout.LayoutParams) panel.getLayoutParams();
            panel.setPadding(sheet ? left : 0, 0, sheet ? right : 0, sheet ? bottom : 0);
            params.setMargins(sheet ? 0 : left, top, sheet ? 0 : right, sheet ? 0 : bottom);
            panel.setLayoutParams(params);
        });
    }

    private void buildKeys() {
        int[] ids = {R.id.pin_key_0, R.id.pin_key_1, R.id.pin_key_2, R.id.pin_key_3, R.id.pin_key_4, R.id.pin_key_5,
                R.id.pin_key_6, R.id.pin_key_7, R.id.pin_key_8, R.id.pin_key_9, R.id.pin_key_del, R.id.pin_key_ok};
        int iconSize = getResources().getDimensionPixelSize(R.dimen.pin_key_text);
        for (int i = 0; i < ids.length; i++) {
            MaterialButton key = findViewById(ids[i]);
            keys[i] = key;
            if (i < 10) {
                final int digit = i;
                key.setText(String.format(Locale.getDefault(), "%d", digit));
                key.setOnClickListener(v -> touched(() -> type(digit)));
            } else {
                boolean delete = i == 10;
                key.setIcon(getDrawable(delete ? R.drawable.ic_backspace : R.drawable.ic_check));
                key.setIconSize(iconSize);
                key.setIconPadding(0);
                key.setIconGravity(MaterialButton.ICON_GRAVITY_TEXT_START);
                key.setContentDescription(getString(delete ? R.string.pin_key_delete : R.string.pin_key_confirm));
                key.setOnClickListener(v -> touched(delete ? this::delete : this::submit));
            }
        }
    }

    /** A touch on the pad: the row highlight is for remotes, so it goes away. */
    private void touched(Runnable action) {
        if (ringVisible) {
            ringVisible = false;
            updateRows();
        }
        action.run();
    }

    private void updateRows() {
        for (int i = 0; i < rows.length; i++) rows[i].setActivated(ringVisible && i == row);
        hint.setVisibility(ringVisible ? View.VISIBLE : View.GONE);
        if (ringVisible) {
            View selected = rows[row];
            selected.post(() -> {
                if (selected.isActivated()) {
                    selected.requestRectangleOnScreen(
                            new Rect(0, 0, selected.getWidth(), selected.getHeight()), false);
                }
            });
        }
    }

    private void updateDots() {
        dots.showMasked(count);
        dots.setContentDescription(getString(R.string.pin_dots_description, count, dotCount));
        // A new PIN has no known length: the check is the way on once it is long enough, so it takes the moon.
        boolean ready = purpose == Purpose.SET && count >= PinStore.MIN_DIGITS;
        if (ready != confirmReady) {
            confirmReady = ready;
            MaterialButton confirm = keys[11];
            confirm.setBackgroundResource(ready ? R.drawable.button_moon : R.drawable.button_control);
            confirm.setIconTint(android.content.res.ColorStateList.valueOf(ready
                    ? androidx.core.content.ContextCompat.getColor(this, R.color.nj_color_on_moon)
                    : MaterialColors.getColor(confirm, com.google.android.material.R.attr.colorOnSurface)));
        }
    }

    private void render() {
        int titleRes;
        CharSequence sub;
        switch (purpose) {
            case SET:
                titleRes = first == null ? R.string.pin_title_choose : R.string.pin_title_confirm;
                sub = getString(first == null ? R.string.pin_subtitle_choose : R.string.pin_subtitle_confirm);
                break;
            case VERIFY:
                titleRes = R.string.pin_title_enter;
                sub = getString(R.string.pin_subtitle_verify);
                break;
            case STREAM:
            case TRAMPOLINE:
                titleRes = R.string.pin_title_enter;
                String pc = getIntent().getStringExtra(EXTRA_PC_NAME);
                sub = pc == null || pc.isEmpty() ? getString(R.string.pin_subtitle_stream)
                        : getString(R.string.pin_subtitle_stream_pc, pc);
                break;
            default:
                titleRes = R.string.pin_title_app;
                sub = getString(R.string.pin_subtitle_app);
        }
        title.setText(titleRes);
        subtitle.setText(sub);
        updateDots();
    }

    private void setStatus(CharSequence text, boolean error) {
        status.setText(text);
        status.setTextColor(MaterialColors.getColor(status, error
                ? androidx.appcompat.R.attr.colorError
                : com.google.android.material.R.attr.colorOnSurfaceVariant));
    }

    // ---- Input ----

    private boolean inputAllowed() {
        return !busy && lockedUntilElapsed == 0;
    }

    void type(int digit) {
        if (!inputAllowed() || count >= dotCount) return;
        entry[count++] = (byte) ('0' + digit);
        if (status.getText().length() > 0 && lockedUntilElapsed == 0) setStatus("", false);
        updateDots();
        if (purpose != Purpose.SET && count == store.pinLength()) submit();
    }

    void delete() {
        if (!inputAllowed() || count == 0) return;
        entry[--count] = 0;
        updateDots();
    }

    private void clearEntry() {
        Arrays.fill(entry, (byte) 0);
        count = 0;
        updateDots();
    }

    void submit() {
        if (!inputAllowed()) return;
        if (purpose == Purpose.SET) {
            submitNew();
            return;
        }
        if (count == 0) return;
        byte[] pin = Arrays.copyOf(entry, count);
        clearEntry();
        busy = true;
        setStatus(getString(R.string.pin_checking), false);
        activeStoreTasks.incrementAndGet();
        try {
            executor().execute(() -> {
                try {
                    PinStore s = store;
                    if (s == null || destroyed) {
                        return;
                    }
                    PinStore.Attempt attempt = s.tryPin(pin);
                    runOnUiThread(() -> attempted(attempt));
                } finally {
                    Arrays.fill(pin, (byte) 0);
                    if (activeStoreTasks.decrementAndGet() == 0 && destroyed) {
                        closeStore();
                    }
                }
            });
        } catch (RejectedExecutionException ignored) {
            Arrays.fill(pin, (byte) 0);
            busy = false;
            if (activeStoreTasks.decrementAndGet() == 0 && destroyed) {
                closeStore();
            }
        }
    }

    private Executor executor() {
        return executorForTests != null ? executorForTests : worker;
    }

    private void attempted(PinStore.Attempt attempt) {
        busy = false;
        if (isDestroyed()) return;
        switch (attempt.result) {
            case OK:
                unlocked();
                break;
            case WRONG:
                setStatus(getString(R.string.pin_wrong), true);
                com.limelight.ui.Haptics.feedback(getWindow().getDecorView(), com.limelight.ui.Haptics.Event.REJECT);
                refreshLockout();
                break;
            default:
                refreshLockout();
        }
    }

    private void submitNew() {
        if (count < PinStore.MIN_DIGITS) {
            setStatus(getString(R.string.pin_too_short), true);
            return;
        }
        if (first == null) {
            first = Arrays.copyOf(entry, count);
            clearEntry();
            setStatus("", false);
            render();
            return;
        }
        byte[] again = Arrays.copyOf(entry, count);
        boolean same = PinHasher.constantTimeEquals(first, again);
        clearEntry();
        if (!same) {
            Arrays.fill(again, (byte) 0);
            Arrays.fill(first, (byte) 0);
            first = null;
            setStatus(getString(R.string.pin_mismatch), true);
            render();
            return;
        }
        byte[] chosen = first;
        first = null;
        busy = true;
        setStatus(getString(R.string.pin_saving), false);
        activeStoreTasks.incrementAndGet();
        try {
            executor().execute(() -> {
                boolean saved = false;
                try {
                    PinStore s = store;
                    if (s == null || destroyed) {
                        return;
                    }
                    s.setPin(chosen);
                    saved = true;
                } catch (RuntimeException e) {
                    LimeLog.warning("PIN store write failed: " + e.getMessage());
                } finally {
                    Arrays.fill(chosen, (byte) 0);
                    Arrays.fill(again, (byte) 0);
                    if (activeStoreTasks.decrementAndGet() == 0 && destroyed) {
                        closeStore();
                    }
                }
                boolean ok = saved;
                runOnUiThread(() -> {
                    busy = false;
                    if (isDestroyed()) return;
                    if (!ok) {
                        setStatus(getString(R.string.pin_save_failed), true);
                        render();
                        return;
                    }
                    PinGate.unlockApp();
                    setResult(RESULT_OK);
                    finish();
                });
            });
        } catch (RejectedExecutionException ignored) {
            Arrays.fill(chosen, (byte) 0);
            Arrays.fill(again, (byte) 0);
            busy = false;
            if (activeStoreTasks.decrementAndGet() == 0 && destroyed) {
                closeStore();
            }
        }
    }

    /** Shows the lockout countdown while one is running and keeps the keys off until it ends. */
    private void refreshLockout() {
        handler.removeCallbacks(countdown);
        long remaining = store.hasPin() ? store.lockedForMs() : 0;
        if (remaining > 0) {
            lockedUntilElapsed = store.elapsed() + remaining;
            long seconds = (remaining + 999) / 1000;
            setStatus(getString(R.string.pin_locked_out,
                    String.format(Locale.getDefault(), "%d:%02d", seconds / 60, seconds % 60)), true);
            handler.postDelayed(countdown, 1000);
        } else if (lockedUntilElapsed != 0) {
            lockedUntilElapsed = 0;
            setStatus("", false);
        }
    }

    private void unlocked() {
        if (isFinishing()) return;
        Intent next = purpose == Purpose.STREAM || purpose == Purpose.TRAMPOLINE ? nextIntent() : null;
        Runnable then = null;
        PinGate.clearScreen(this);
        switch (purpose) {
            case APP:
                PinGate.unlockApp();
                break;
            case STREAM:
                // The PIN also opened the app if the lock was the app lock.
                if (store.mode() == PinStore.Mode.APP) PinGate.unlockApp();
                recordRecent();
                if (getIntent().getBooleanExtra(EXTRA_RUNS_AFTER, false)) {
                    PinGate.grant(getIntent().getStringExtra(EXTRA_PC_UUID));
                    then = afterPin;
                    afterPin = null;
                }
                break;
            case TRAMPOLINE:
                if (store.mode() == PinStore.Mode.APP) PinGate.unlockApp();
                // Only a start that goes on to an app is covered; a shortcut that just opens the list is not a stream.
                if (getIntent().getBooleanExtra(EXTRA_STARTS_APP, false)) {
                    PinGate.grant(getIntent().getStringExtra(EXTRA_PC_UUID));
                }
                break;
            case VERIFY:
                setResult(RESULT_OK);
                break;
            default:
                break;
        }
        if (next != null) startActivity(next);
        finish();
        if (then != null) then.run();
    }

    @SuppressWarnings("deprecation")
    private Intent nextIntent() {
        return getIntent().getParcelableExtra(EXTRA_NEXT);
    }

    /** Leaves without the PIN: the app closes, anything else just goes back. */
    private void leave() {
        PinGate.clearScreen(this);
        if (getIntent().getBooleanExtra(EXTRA_RUNS_AFTER, false)) afterPin = null;
        if (purpose == Purpose.APP) {
            finishAffinity();
        } else {
            // Stopping an automatic start at the PIN is the player's choice, not a failed start.
            if (nextIntent() != null && com.limelight.console.OpenPlay.isAutoStart(nextIntent())) {
                com.limelight.console.OpenPlay.streamEnded(this, 0, true);
            }
            setResult(RESULT_CANCELED);
            finish();
        }
    }

    /** Back and the pad's B button take back the last digit if a remote is typing, and leave otherwise. */
    private void back() {
        if (ringVisible && count > 0 && inputAllowed()) {
            delete();
        } else {
            leave();
        }
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (echoes.drop(event)) return true;
        boolean keyboard = false;
        InputDevice device = event.getDevice();
        if (device != null) {
            keyboard = device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC
                    && (event.getSource() & InputDevice.SOURCE_KEYBOARD) == InputDevice.SOURCE_KEYBOARD;
        }
        PinKeys.Action action = PinKeys.of(event.getKeyCode(), keyboard);
        if (action.kind == PinKeys.Kind.NONE) return super.dispatchKeyEvent(event);
        if (event.getAction() == KeyEvent.ACTION_DOWN) {
            boolean moves = action.kind == PinKeys.Kind.ROW_UP || action.kind == PinKeys.Kind.ROW_DOWN;
            if (event.getRepeatCount() == 0 || moves) perform(action);
        }
        return true;
    }

    private void perform(PinKeys.Action action) {
        switch (action.kind) {
            case ROW_UP:
            case ROW_DOWN:
                ringVisible = true;
                row = PinKeys.moveRow(row, action.kind == PinKeys.Kind.ROW_DOWN);
                updateRows();
                rows[row].announceForAccessibility(rows[row].getContentDescription());
                break;
            case CELL:
                ringVisible = true;
                updateRows();
                int cell = PinKeys.cell(row, action.value);
                if (cell == PinKeys.DELETE) delete();
                else if (cell == PinKeys.CONFIRM) submit();
                else type(cell);
                break;
            case DIGIT:
                type(action.value);
                break;
            case DELETE:
                delete();
                break;
            case SUBMIT:
                submit();
                break;
            case BACK:
                back();
                break;
            default:
                break;
        }
    }
}
