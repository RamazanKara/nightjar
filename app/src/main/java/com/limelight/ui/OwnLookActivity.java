/** The icon's way back never needs to inflate a themed page to ask the question. */
package com.limelight.ui;

import android.os.Bundle;

public final class OwnLookActivity extends NightjarActivity {
    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        if (PluginSession.id().isEmpty()) finish();
        else PluginTrial.ask(this, this::finish);
    }
}
