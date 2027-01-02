package com.limelight.demo;

import android.content.Context;
import android.content.Intent;
import android.os.Bundle;
import android.widget.AbsListView;
import android.widget.AdapterView;
import android.widget.Toast;

import com.limelight.AppView;
import com.limelight.PcView;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.preferences.HostStreamSettings;
import com.limelight.preferences.StreamSettings;

/**
 * Offline demo subclass of {@link PcView} backed by {@link DemoFixtures} hosts and routed to
 * demo settings and library screens.
 */
public final class DemoPcView extends PcView {
    @Override protected void attachBaseContext(Context base) {
        super.attachBaseContext(new DemoContext(base));
    }

    @Override public void startActivityForResult(Intent intent, int requestCode, Bundle options) {
        String target = intent.getComponent() != null ? intent.getComponent().getClassName() : null;
        if (StreamSettings.class.getName().equals(target)) {
            // The extras come along: from the shell bar, Settings is a top-level page with no back arrow.
            super.startActivityForResult(new Intent(intent).setClass(this, DemoStreamSettings.class), requestCode, options);
        } else if (HostStreamSettings.class.getName().equals(target)) {
            // PC settings… in a PC's menu opens the real per-PC screen on the fixtures.
            super.startActivityForResult(new Intent(intent).setClass(this, DemoHostStreamSettings.class), requestCode, options);
        } else if (com.limelight.backup.BackupSyncActivity.class.getName().equals(target)
                || android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS.equals(intent.getAction())) {
            super.startActivityForResult(intent, requestCode, options);
        } else {
            Toast.makeText(this, R.string.demo_offline, Toast.LENGTH_SHORT).show();
        }
    }

    @Override public void receiveAbsListView(AbsListView list) {
        super.receiveAbsListView(list);
        // Long presses and the options button open the real PC menu; taps stay offline.
        AdapterView.OnItemClickListener real = list.getOnItemClickListener();
        list.setOnItemClickListener((parent, view, position, id) -> {
            ComputerObject computer = (ComputerObject) parent.getItemAtPosition(position);
            if (real != null && computer.details.pairState == PairState.NOT_PAIRED && computer.details.activeAddress != null) {
                // The real tap: Pair shows its PIN while nothing answers at the documentation address.
                real.onItemClick(parent, view, position, id);
            } else {
                open(computer);
            }
        });
        if ("pair".equals(getIntent().getStringExtra("state"))) tapStudio(list, 0);
        String state = getIntent().getStringExtra("state");
        if ("bt_permission".equals(state) || "bt_permission_settings".equals(state)) {
            boolean openSettings = "bt_permission_settings".equals(state);
            list.postDelayed(() -> {
                if (isFinishing() || isDestroyed()) return;
                final com.limelight.ui.BluetoothPermissionCard[] holder = new com.limelight.ui.BluetoothPermissionCard[1];
                holder[0] = new com.limelight.ui.BluetoothPermissionCard(
                        this,
                        openSettings,
                        () -> {
                            if (holder[0] != null) holder[0].showOpenSettings();
                        },
                        () -> com.limelight.binding.input.BluetoothRumblePermission.openAppSettings(this),
                        () -> com.limelight.binding.input.BluetoothRumblePermission.answered(this),
                        () -> {});
                holder[0].show();
            }, 400);
        } else if ("usb_dualsense".equals(state) || "usb_switch_pro".equals(state)) {
            com.limelight.binding.input.driver.UsbControllerPrompts.Kind kind = "usb_switch_pro".equals(state)
                    ? com.limelight.binding.input.driver.UsbControllerPrompts.Kind.SWITCH_PRO
                    : com.limelight.binding.input.driver.UsbControllerPrompts.Kind.DUALSENSE;
            list.postDelayed(() -> {
                if (isFinishing() || isDestroyed()) return;
                androidx.appcompat.app.AlertDialog dialog = new com.limelight.ui.NavigationDialogBuilder(this)
                        .setTitle(kind.titleRes)
                        .setMessage(kind.bodyRes)
                        .setPositiveButton(R.string.usb_prompt_turn_on, (d, which) ->
                                com.limelight.binding.input.driver.UsbControllerPrompts.turnOn(this, kind))
                        .setNegativeButton(R.string.usb_prompt_not_now, (d, which) ->
                                com.limelight.binding.input.driver.UsbControllerPrompts.notNow(this, kind))
                        .create();
                dialog.setCanceledOnTouchOutside(false);
                dialog.show();
            }, 400);
        }
    }

    /** Taps the Studio PC once the list has it. */
    private void tapStudio(AbsListView list, int attempt) {
        for (int i = 0; i < list.getCount(); i++) {
            ComputerObject computer = (ComputerObject) list.getItemAtPosition(i);
            if (computer.details.pairState == PairState.NOT_PAIRED) {
                list.getOnItemClickListener().onItemClick(list, null, i, 0);
                return;
            }
        }
        if (attempt < 30) list.postDelayed(() -> tapStudio(list, attempt + 1), 300);
    }

    @Override protected void doWakeOnLan(ComputerDetails computer) {
        Toast.makeText(this, R.string.demo_offline, Toast.LENGTH_SHORT).show();
    }

    private void open(ComputerObject computer) {
        if (computer.details.uuid.equals(DemoFixtures.PC_UUID)) {
            super.startActivityForResult(new Intent(this, DemoAppView.class)
                    .putExtra(AppView.UUID_EXTRA, computer.details.uuid)
                    .putExtra(AppView.NAME_EXTRA, computer.details.name), -1, null);
            return;
        }
        Toast.makeText(this, R.string.demo_offline, Toast.LENGTH_SHORT).show();
    }
}
