package com.limelight;

import android.content.Intent;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;

import com.google.android.material.button.MaterialButton;
import com.limelight.ui.NightjarActivity;

import com.limelight.ui.TopAppBar;
import com.limelight.utils.HelpLauncher;
import com.limelight.utils.ProblemReport;
import com.limelight.utils.UiHelper;

/** Help bundled with the app, so it works offline; each topic links to the web documentation for detail. */
public class HelpTopicsActivity extends NightjarActivity {
    static final String DOCS_URL = "https://github.com/RamazanKara/nightjar/blob/main/docs/";

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        UiHelper.setLocale(this);
        super.onCreate(savedInstanceState);
        FrameLayout page = com.limelight.preferences.SubPage.alone(this, R.string.help, this::finish);
        View topics = getLayoutInflater().inflate(R.layout.help_topics, page, false);
        if (com.limelight.ui.StreamMenuHint.manualGameMode(this)) {
            topics.findViewById(R.id.help_game_mode).setVisibility(View.VISIBLE);
        }
        TopAppBar.addScrollingBody(page, topics);
        // Fire TV apps may not open a browser or a web view, so the topics stand alone there.
        boolean canOpenLinks = !getPackageManager().hasSystemFeature("amazon.hardware.fire_tv");
        link(topics, R.id.help_connect_link, "quick-start.md", canOpenLinks);
        link(topics, R.id.help_pairing_link, "pairing.md", canOpenLinks);
        link(topics, R.id.help_controls_link, "controls.md", canOpenLinks);
        link(topics, R.id.help_profiles_link, "settings.md#named-profiles-and-game-settings", canOpenLinks);
        link(topics, R.id.help_problems_link, "TROUBLESHOOTING.md", canOpenLinks);
        link(topics, R.id.help_report_link, "TROUBLESHOOTING.md#export-a-problem-report", canOpenLinks);
        topics.findViewById(R.id.help_report).setOnClickListener(v -> ProblemReport.show(this));
        addOpenXrProbeButtonIfPresent(topics);
        UiHelper.notifyNewRootView(this);
    }

    private void addOpenXrProbeButtonIfPresent(View topics) {
        Intent probeIntent = new Intent().setClassName(this, "com.limelight.xr.OpenXrProbeActivity");
        if (getPackageManager().resolveActivity(probeIntent, 0) == null) {
            return;
        }
        View reportButton = topics.findViewById(R.id.help_report);
        if (!(reportButton.getParent() instanceof LinearLayout)) {
            return;
        }
        LinearLayout container = (LinearLayout) reportButton.getParent();
        int idx = container.indexOfChild(reportButton);
        MaterialButton probeBtn = new MaterialButton(
                new android.view.ContextThemeWrapper(this, R.style.Widget_Nightjar_Button_Tonal),
                null,
                0);
        probeBtn.setText("Headset XR Probe");
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.topMargin = getResources().getDimensionPixelSize(R.dimen.space_s);
        probeBtn.setOnClickListener(v -> startActivity(probeIntent));
        container.addView(probeBtn, idx + 1, lp);
    }

    private void link(View topics, int id, String page, boolean canOpenLinks) {
        View link = topics.findViewById(id);
        link.setVisibility(canOpenLinks ? View.VISIBLE : View.GONE);
        // The label lines up with the paragraph above rather than inside the text button's inset. A TV keeps the inset:
        // the remote's focus ring is always on one link, and it was drawn through the label's first letter.
        boolean television = (getResources().getConfiguration().uiMode & android.content.res.Configuration.UI_MODE_TYPE_MASK)
                == android.content.res.Configuration.UI_MODE_TYPE_TELEVISION;
        if (!television) link.setPaddingRelative(0, link.getPaddingTop(), link.getPaddingEnd(), link.getPaddingBottom());
        link.setOnClickListener(v -> HelpLauncher.launchUrl(this, DOCS_URL + page));
    }
}
