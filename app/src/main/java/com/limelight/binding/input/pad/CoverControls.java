/** One stream's rear presentation. The game keeps focus, video and the existing controller slot. */
package com.limelight.binding.input.pad;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.view.Display;
import android.widget.Toast;

import androidx.window.area.WindowAreaPresentationSessionCallback;
import androidx.window.area.WindowAreaSessionPresenter;

import com.limelight.R;
import com.limelight.preferences.PreferenceConfiguration;

import java.util.function.BooleanSupplier;

@androidx.annotation.OptIn(markerClass = androidx.window.core.ExperimentalWindowApi.class)
public final class CoverControls {
    public interface Sink { void reportCoverState(int buttons, int lt, int rt); }

    static final String ENABLED = "cover_enabled", LAYOUT = "cover_layout";
    private final Activity activity;
    private final Sink input;
    private final PreferenceConfiguration prefs;
    private final BooleanSupplier acceptingInput;
    private final CoverArea area = new CoverArea();
    private final SharedPreferences store;
    private Session session;
    private boolean wanted, resumed = true;
    // The system took the cover back, usually because the phone was folded. Wait until it is offered anew.
    private final CoverRearm rearm = new CoverRearm();

    public CoverControls(Activity activity, Sink input, PreferenceConfiguration prefs,
                         BooleanSupplier acceptingInput) {
        this.activity = activity;
        this.input = input;
        this.prefs = prefs;
        this.acceptingInput = acceptingInput;
        store = activity.getSharedPreferences(ModernController.PREFS, Context.MODE_PRIVATE);
        wanted = store.getBoolean(ENABLED, false);
        area.watch(activity, () -> {
            rearm.status(area.status());
            sync();
        });
    }

    public boolean offered() { return area.available() || session != null; }
    public boolean enabled() { return wanted && !rearm.blocked(); }

    public boolean owns(Display display) {
        if (session == null || session.view == null) return false;
        Display rear = session.view.getDisplay();
        return rear != null && display.getDisplayId() == rear.getDisplayId();
    }

    public void toggle() {
        wanted = !enabled();
        rearm.reset();
        store.edit().putBoolean(ENABLED, wanted).apply();
        sync();
    }

    public void resume(boolean active) {
        resumed = active;
        sync();
    }

    public void sync() {
        if (!resumed || !wanted || activity.isFinishing() || activity.isDestroyed() || activity.isInPictureInPictureMode()) {
            close();
        } else if (!activity.hasWindowFocus()) {
            release();
        } else if (session == null && !rearm.blocked() && area.available()) {
            rearm.reset();
            Session request = new Session();
            session = request;
            try {
                area.present(activity, request);
            } catch (RuntimeException refused) {
                request.failed();
            }
        }
    }

    public void release() {
        if (session != null && session.view != null) session.view.release();
    }

    public void stop() {
        resumed = false;
        area.stop();
        close();
    }

    private void close() {
        Session prior = session;
        session = null;
        if (prior == null) return;
        if (prior.view != null) prior.view.release();
        if (prior.presenter != null) dismiss(prior.presenter);
    }

    private static void dismiss(WindowAreaSessionPresenter presenter) {
        try {
            presenter.close();
        } catch (IllegalStateException | IllegalArgumentException removed) {
            // The system can revoke the display before the session-ended callback arrives.
        }
    }

    private final class Session implements WindowAreaPresentationSessionCallback {
        WindowAreaSessionPresenter presenter;
        CoverView view;

        @Override public void onSessionStarted(WindowAreaSessionPresenter presenter) {
            if (session != this) {
                dismiss(presenter);
                return;
            }
            this.presenter = presenter;
            try {
                Display front = activity.getWindow().getDecorView().getDisplay();
                if (front == null || !front.isValid()) {
                    failed();
                    return;
                }
                view = new CoverView(presenter.getContext(), front, new CoverPad(store.getString(LAYOUT, null)),
                        input, prefs, () -> session == this && resumed && activity.hasWindowFocus()
                                && acceptingInput.getAsBoolean() && !activity.isInPictureInPictureMode());
                presenter.setContentView(view);
            } catch (RuntimeException refused) {
                failed();
            }
        }

        @Override public void onContainerVisibilityChanged(boolean visible) {
            if (!visible && view != null) view.release();
        }

        @Override public void onSessionEnded(Throwable error) {
            presenter = null;
            if (error != null) {
                failed();
            } else if (session == this) {
                rearm.ended();
                close();
                sync();
            }
        }

        void failed() {
            if (session != this) return;
            wanted = false;
            close();
            Toast.makeText(activity, R.string.cover_unavailable, Toast.LENGTH_SHORT).show();
        }
    }
}
