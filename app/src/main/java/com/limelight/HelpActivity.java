package com.limelight;

import com.limelight.ui.NightjarActivity;
import android.widget.FrameLayout;
import com.limelight.utils.UiHelper;
import android.graphics.Bitmap;
import android.os.Build;
import android.os.Bundle;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import com.limelight.utils.SpinnerDialog;

/**
 * In-app {@link WebView} activity for help documentation pages with predictive back navigation
 * and external browser fallback.
 */
public class HelpActivity extends NightjarActivity {

    private SpinnerDialog loadingDialog;
    private WebView webView;

    private boolean backCallbackRegistered;
    private OnBackInvokedCallback onBackInvokedCallback;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            onBackInvokedCallback = new OnBackInvokedCallback() {
                @Override
                public void onBackInvoked() {
                    // We should always be able to go back because we unregister our callback
                    // when we can't go back. Nonetheless, we will still check anyway.
                    if (webView != null && webView.canGoBack()) {
                        webView.goBack();
                    }
                }
            };
        }

        FrameLayout page = com.limelight.preferences.SubPage.alone(this, R.string.help, this::onBackPressed);
        try {
            webView = createWebView();
        } catch (android.util.AndroidRuntimeException | UnsatisfiedLinkError e) {
            android.net.Uri target = getIntent().getData();
            if (target != null) {
                try {
                    startActivity(new android.content.Intent(android.content.Intent.ACTION_VIEW, target));
                } catch (android.content.ActivityNotFoundException ignored) { }
            }
            android.widget.Toast.makeText(this, R.string.help_loading_error, android.widget.Toast.LENGTH_LONG).show();
            finish();
            return;
        }
        page.addView(webView);
        UiHelper.notifyNewRootView(this);

        // These allow the user to zoom the page
        webView.getSettings().setBuiltInZoomControls(true);
        webView.getSettings().setDisplayZoomControls(false);

        // This sets the view to display the whole page by default
        webView.getSettings().setUseWideViewPort(true);
        webView.getSettings().setLoadWithOverviewMode(true);

        // This allows the links to places on the same page to work
        webView.getSettings().setJavaScriptEnabled(true);

        webView.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageStarted(WebView view, String url, Bitmap favicon) {
                if (isFinishing() || isDestroyed()) {
                    return;
                }
                if (loadingDialog == null) {
                    loadingDialog = SpinnerDialog.displayDialog(HelpActivity.this,
                            getResources().getString(R.string.help_loading_title),
                            getResources().getString(R.string.help_loading_msg), () -> {
                                loadingDialog = null;
                                if (webView == null || isFinishing() || isDestroyed()) return;
                                webView.stopLoading();
                                onBackPressed();
                            });
                }

                refreshBackDispatchState();
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                if (loadingDialog != null) {
                    loadingDialog.dismiss();
                    loadingDialog = null;
                }

                refreshBackDispatchState();
            }
        });

        if (getIntent().getData() == null) {
            finish();
        } else {
            webView.loadUrl(getIntent().getData().toString());
        }
    }

    WebView createWebView() {
        return new WebView(this);
    }

    private void refreshBackDispatchState() {
        if (webView == null) {
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (webView.canGoBack() && !backCallbackRegistered) {
                getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                        OnBackInvokedDispatcher.PRIORITY_DEFAULT, onBackInvokedCallback);
                backCallbackRegistered = true;
            }
            else if (!webView.canGoBack() && backCallbackRegistered) {
                getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(onBackInvokedCallback);
                backCallbackRegistered = false;
            }
        }
    }

    @Override
    protected void onDestroy() {
        if (loadingDialog != null) {
            loadingDialog.dismiss();
            loadingDialog = null;
        }
        SpinnerDialog.closeDialogs(this);
        if (webView != null) {
            webView.stopLoading();
            webView.setWebViewClient(null);
            FrameLayout pageContent = findViewById(R.id.page_content);
            if (pageContent != null) {
                pageContent.removeView(webView);
            }
            webView.destroy();
            webView = null;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (backCallbackRegistered && onBackInvokedCallback != null) {
                getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(onBackInvokedCallback);
                backCallbackRegistered = false;
            }
        }

        super.onDestroy();
    }

    @Override
    // NOTE: This will NOT be called on Android 13+ with android:enableOnBackInvokedCallback="true"
    public void onBackPressed() {
        // Back goes back through the WebView history
        // until no more history remains
        if (webView != null && webView.canGoBack()) {
            webView.goBack();
        }
        else {
            super.onBackPressed();
        }
    }
}
