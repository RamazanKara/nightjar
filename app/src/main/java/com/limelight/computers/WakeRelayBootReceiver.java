package com.limelight.computers;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Starts the wake relay after the box restarts or the app is replaced, when the switch is on. */
public final class WakeRelayBootReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        String action = intent == null ? null : intent.getAction();
        if (!Intent.ACTION_BOOT_COMPLETED.equals(action)
                && !Intent.ACTION_MY_PACKAGE_REPLACED.equals(action)) {
            return;
        }
        WakeRelayHost.start(context);
    }
}
