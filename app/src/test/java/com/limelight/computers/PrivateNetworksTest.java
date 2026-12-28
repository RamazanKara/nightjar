/** Device-wide network settings with scripted local status. */
package com.limelight.computers;

import android.app.Application;
import android.app.Dialog;
import android.view.View;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.ui.ToolbarIconTintTest.Screen;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 30, application = Application.class)
public class PrivateNetworksTest {
    @Test public void changingProviderClearsTheServerAndRouteConsent() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            new PrivateNetworks(controller.get(), true, true, () -> "[]");
            Dialog dialog = ShadowDialog.getLatestDialog();
            CheckBox routes = dialog.findViewById(R.id.network_routes);
            EditText field = dialog.findViewById(R.id.network_value);
            assertFalse(routes.isChecked());
            routes.setChecked(true);
            field.setText("https://example.invalid");
            dialog.findViewById(R.id.network_zerotier).performClick();
            assertFalse(routes.isChecked());
            assertEquals("", field.getText().toString());
            assertEquals(controller.get().getString(R.string.private_networks_id),
                    ((TextView) dialog.findViewById(R.id.network_label)).getText().toString());
            dialog.dismiss();
        }
    }

    @Test public void existingMembershipCanBeRemovedAndOpensItsLoginOnlyOnRequest() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            new PrivateNetworks(screen, false, false, () ->
                    "[{\"id\":\"a\",\"provider\":\"tailscale\",\"state\":\"login\",\"detail\":\"https://example.invalid/once\"}]");
            Dialog dialog = ShadowDialog.getLatestDialog();
            assertEquals(View.GONE, dialog.findViewById(R.id.network_form).getVisibility());
            LinearLayout rows = dialog.findViewById(R.id.network_memberships);
            assertEquals("Tailscale", ((TextView) rows.getChildAt(0)).getText().toString());
            assertEquals(screen.getString(R.string.profiles_home_remove), ((TextView) rows.getChildAt(2)).getText().toString());
            assertNull(shadowOf(screen).getNextStartedActivity());
            rows.getChildAt(1).performClick();
            assertEquals("https://example.invalid/once", shadowOf(screen).getNextStartedActivity().getDataString());
            dialog.dismiss();
        }
    }
}
