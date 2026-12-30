/** The gallery in the demo's private configuration and preferences. */
package com.limelight.demo;

import android.content.Context;

public final class DemoPlugins extends com.limelight.ui.PluginsActivity {
    @Override protected void attachBaseContext(Context base) {
        super.attachBaseContext(new DemoContext(base));
    }
}
