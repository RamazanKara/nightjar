package com.limelight.ui;

import android.app.Presentation;
import android.content.Context;
import android.os.Bundle;
import android.view.ContextThemeWrapper;
import android.view.Display;
import android.view.Gravity;
import android.view.LayoutInflater;
import android.view.View;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.TextView;

import com.limelight.R;

/**
 * Video output and performance overlay on the selected external display (nightjar#265).
 * Input stays in the activity on the phone/tablet while the overlay inflates with this
 * presentation's display context so typography, padding, and layout match the external screen's DPI.
 */
public final class StreamPresentation extends Presentation {
    private final FrameLayout root;
    private final StreamView videoView;
    private final View performanceOverlayScroll;
    private final TextView performanceOverlayView;

    public StreamPresentation(Context context, Display display) {
        super(context, display);
        Context displayContext = new ContextThemeWrapper(getContext(), R.style.StreamTheme);
        AppTheme.applyFace(displayContext);
        root = new FrameLayout(displayContext);
        root.setBackgroundColor(android.graphics.Color.BLACK);
        videoView = new StreamView(getContext());
        videoView.initializeSurface();
        root.addView(videoView, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT, Gravity.CENTER));
        performanceOverlayScroll = LayoutInflater.from(displayContext)
                .inflate(R.layout.view_performance_overlay, root, false);
        performanceOverlayView = performanceOverlayScroll.findViewById(R.id.performanceOverlay);
        root.addView(performanceOverlayScroll);
    }

    public StreamView videoView() { return videoView; }

    public FrameLayout overlayContainer() { return root; }

    public View performanceOverlayScroll() { return performanceOverlayScroll; }

    public TextView performanceOverlayView() { return performanceOverlayView; }

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN |
                WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON | WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE);
        getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN |
                View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        setContentView(root);
    }
}
