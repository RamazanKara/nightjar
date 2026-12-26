package com.limelight;

import android.app.Application;
import android.content.Intent;
import android.net.Uri;
import android.util.AndroidRuntimeException;
import android.webkit.WebView;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

/** Regression tests for {@link HelpActivity} WebView unavailability fallback and lifecycle cleanup (AAU-07). */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class HelpActivityTest {
    public static class MissingRuntimeWebViewActivity extends HelpActivity {
        @Override
        WebView createWebView() {
            throw new AndroidRuntimeException("No WebView provider");
        }
    }

    public static class MissingNativeWebViewActivity extends HelpActivity {
        @Override
        WebView createWebView() {
            throw new UnsatisfiedLinkError("libwebviewchromium.so missing");
        }
    }

    @Test
    public void missingWebViewProviderFinishesAndDestroysWithoutNpe() {
        Intent intent = new Intent().setData(Uri.parse("https://example.invalid/help"));
        try (ActivityController<MissingRuntimeWebViewActivity> controller =
                     Robolectric.buildActivity(MissingRuntimeWebViewActivity.class, intent).setup()) {
            MissingRuntimeWebViewActivity activity = controller.get();
            assertTrue("missing WebView finishes activity", activity.isFinishing());
            Intent browser = shadowOf(activity).getNextStartedActivity();
            assertEquals(Intent.ACTION_VIEW, browser.getAction());
            assertEquals("https://example.invalid/help", browser.getDataString());
            assertNull(ReflectionHelpers.getField(activity, "webView"));

            // Pressing back after early failure/destruction must not NPE on null webView.
            activity.onBackPressed();
            controller.pause().stop().destroy();
            assertFalse((Boolean) ReflectionHelpers.getField(activity, "backCallbackRegistered"));
        }
    }

    @Test
    public void unsatisfiedLinkErrorDuringWebViewCreateFallsBackWithoutDataAndCleansUp() {
        try (ActivityController<MissingNativeWebViewActivity> controller =
                     Robolectric.buildActivity(MissingNativeWebViewActivity.class, new Intent()).setup()) {
            MissingNativeWebViewActivity activity = controller.get();
            assertTrue(activity.isFinishing());
            assertNull(shadowOf(activity).getNextStartedActivity());
            activity.onBackPressed();
            controller.pause().stop().destroy();
            assertFalse((Boolean) ReflectionHelpers.getField(activity, "backCallbackRegistered"));
        }
    }

    @Test
    public void backCanLeaveHelpWhileTheFirstPageIsStillLoading() {
        Intent intent = new Intent().setData(Uri.parse("https://example.invalid/help"));
        try (ActivityController<HelpActivity> controller =
                     Robolectric.buildActivity(HelpActivity.class, intent).setup().visible()) {
            HelpActivity activity = controller.get();
            WebView webView = ReflectionHelpers.getField(activity, "webView");
            webView.getWebViewClient().onPageStarted(webView, intent.getDataString(), null);
            android.app.Dialog loading = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertTrue(loading.isShowing());
            loading.onBackPressed();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertFalse(loading.isShowing());
            assertTrue(activity.isFinishing());
        }
    }

    @Test
    public void normalLifecycleCreatesAndDestroysWebViewAndBackCallbackCleanly() {
        Intent intent = new Intent().setData(Uri.parse("about:blank"));
        try (ActivityController<HelpActivity> controller =
                     Robolectric.buildActivity(HelpActivity.class, intent).setup().visible()) {
            HelpActivity activity = controller.get();
            assertFalse(activity.isFinishing());
            WebView webView = ReflectionHelpers.getField(activity, "webView");
            assertEquals("about:blank", shadowOf(webView).getLastLoadedUrl());
            activity.onBackPressed();
            assertTrue(activity.isFinishing());
            controller.pause().stop().destroy();
            assertNull(ReflectionHelpers.getField(activity, "webView"));
            assertFalse((Boolean) ReflectionHelpers.getField(activity, "backCallbackRegistered"));
        }
    }
}
