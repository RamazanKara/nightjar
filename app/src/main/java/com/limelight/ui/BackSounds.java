package com.limelight.ui;

import android.content.Context;
import android.os.Build;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.window.BackEvent;
import android.window.OnBackAnimationCallback;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import androidx.annotation.NonNull;
import androidx.annotation.RequiresApi;

import java.util.HashMap;
import java.util.Map;
import java.util.function.Consumer;

/**
 * A page's Back from Android 14 on, with its sound ({@link InterfaceSounds#back(Context, Runnable)}). There Android calls what the page has
 * registered here, for the gesture, the button and a remote's key alike, and no key event ever reaches the page. All else
 * about it stays Android's, the preview of the page behind included.
 */
@RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
final class BackSounds implements OnBackInvokedDispatcher {
    private final OnBackInvokedDispatcher window;
    /** Runs what a Back does, with its sound. */
    private final Consumer<Runnable> heard;
    /** What Android holds for each of the page's own, to take it back again. */
    final Map<OnBackInvokedCallback, OnBackInvokedCallback> sounding = new HashMap<>();

    BackSounds(OnBackInvokedDispatcher window, Consumer<Runnable> heard) {
        this.window = window;
        this.heard = heard;
    }

    /** For a {@code view} that asks its parents for Back instead of its window, as Material's sheet does. */
    static void around(View view, Consumer<Runnable> heard) {
        ViewGroup parent = (ViewGroup) view.getParent();
        ViewGroup.LayoutParams size = view.getLayoutParams();
        parent.removeView(view);
        Frame frame = new Frame(view.getContext(), heard);
        frame.addView(view, new FrameLayout.LayoutParams(size.width, size.height));
        parent.addView(frame, size);
    }

    private static final class Frame extends FrameLayout {
        private final Consumer<Runnable> heard;
        private BackSounds back;

        Frame(Context context, Consumer<Runnable> heard) {
            super(context);
            this.heard = heard;
        }

        @Override
        public OnBackInvokedDispatcher findOnBackInvokedDispatcherForChild(@NonNull View child, @NonNull View requester) {
            OnBackInvokedDispatcher window = super.findOnBackInvokedDispatcherForChild(child, requester);
            if (window == null) return null;
            // Shown again, the sheet stands in a new window.
            if (back == null || back.window != window) back = new BackSounds(window, heard);
            return back;
        }
    }

    @Override
    public void registerOnBackInvokedCallback(int priority, @NonNull OnBackInvokedCallback callback) {
        OnBackInvokedCallback with = sounding.get(callback);
        if (with == null) {
            with = callback instanceof OnBackAnimationCallback ? new Animated((OnBackAnimationCallback) callback) : () -> invoke(callback);
            sounding.put(callback, with);
        }
        window.registerOnBackInvokedCallback(priority, with);
    }

    @Override
    public void unregisterOnBackInvokedCallback(@NonNull OnBackInvokedCallback callback) {
        OnBackInvokedCallback with = sounding.remove(callback);
        window.unregisterOnBackInvokedCallback(with == null ? callback : with);
    }

    private void invoke(OnBackInvokedCallback callback) {
        heard.accept(callback::onBackInvoked);
    }

    private final class Animated implements OnBackAnimationCallback {
        private final OnBackAnimationCallback callback;

        Animated(OnBackAnimationCallback callback) {
            this.callback = callback;
        }

        @Override public void onBackStarted(@NonNull BackEvent event) { callback.onBackStarted(event); }
        @Override public void onBackProgressed(@NonNull BackEvent event) { callback.onBackProgressed(event); }
        @Override public void onBackCancelled() { callback.onBackCancelled(); }
        @Override public void onBackInvoked() { invoke(callback); }
    }
}
