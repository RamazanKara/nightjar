package com.limelight;

import android.app.Activity;
import android.app.Service;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.res.Configuration;
import android.graphics.Rect;
import android.hardware.usb.UsbManager;
import android.os.Bundle;
import android.os.IBinder;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.limelight.binding.usb.UsbAnswers;
import com.limelight.binding.usb.UsbForwarding;
import com.limelight.binding.usb.UsbTable;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.HostActions;
import com.limelight.computers.HostNames;
import com.limelight.computers.UsbQuestions;
import com.limelight.nativeapi.UsbHostState;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.RowPage;
import com.limelight.preferences.SubPage;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.AdaptiveLayout;
import com.limelight.ui.NightjarActivity;
import com.limelight.ui.TopAppBar;
import com.limelight.ui.UsbDeviceList;
import com.limelight.ui.UsbDeviceMore;
import com.limelight.utils.UiHelper;

import java.util.ArrayList;
import java.util.List;

/**
 * The page "USB devices" of a PC: what the PC still needs, then every device plugged in here with its one button, and what "…" says
 * about it in a sheet. On an unfolded screen the crease parts the two instead: the list on the side read first, the chosen device on
 * the other.
 */
public final class UsbDevicesActivity extends NightjarActivity implements UsbDeviceList.Listener {
    static final String EXTRA_UUID = "host_uuid", EXTRA_NAME = "host_name";
    private static final String STATE_CHOSEN = "chosen";

    private ComputerDetails computer;
    private ComputerManagerService.ComputerManagerBinder manager;
    private boolean bound, foreground, polling;

    private Sides sides;
    private UsbDeviceList list;
    private TextView none;
    private LinearLayout about;
    private ActionSheet more;
    private final List<UsbTable.Row> devices = new ArrayList<>();
    /** The PC's own row stands first while it needs something. */
    private boolean pcRow;
    /** By usbfs path, whose rest stands beside the list on an unfolded screen. */
    private String chosen;
    private List<UsbDeviceList.Line> shown;

    private final HostActions hostActions = new HostActions(this, new HostActions.Callbacks() {
        @Override public ComputerManagerService.ComputerManagerBinder binder() { return manager; }
        @Override public boolean isForeground() { return foreground; }
        @Override public void onPaired(ComputerDetails details) { }
        @Override public void onRemoved(ComputerDetails details) { finish(); }
        @Override public void onRenamed(ComputerDetails details) { }
        @Override public void onWakeSent(ComputerDetails details) { }
        @Override public void pausePolling() { }
        @Override public void resumePolling() { }
    });
    private final UsbQuestions steps = UsbQuestions.under(this, new UsbQuestions.Page() {
        @Override public ComputerManagerService.ComputerManagerBinder binder() { return manager; }
        @Override public String pc() { return computer.uuid; }
    }, this::refresh);

    private final ServiceConnection connection = new ServiceConnection() {
        @Override public void onServiceConnected(ComponentName name, IBinder binder) {
            if (!(binder instanceof ComputerManagerService.ComputerManagerBinder now)) return;
            manager = now;
            poll();
        }

        @Override public void onServiceDisconnected(ComponentName name) {
            manager = null;
        }
    };

    public static void open(Activity from, ComputerDetails computer) {
        from.startActivity(new Intent(from, UsbDevicesActivity.class)
                .putExtra(EXTRA_UUID, computer.uuid).putExtra(EXTRA_NAME, computer.displayName()));
    }

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        UiHelper.setLocale(this);
        computer = new ComputerDetails();
        computer.uuid = getIntent().getStringExtra(EXTRA_UUID);
        computer.name = getIntent().getStringExtra(EXTRA_NAME);
        if (computer.uuid == null) {
            finish();
            return;
        }
        computer.alias = HostNames.get(this, computer.uuid);
        chosen = state == null ? null : state.getString(STATE_CHOSEN);
        fill();
        UiHelper.notifyNewRootView(this);
        bound = bindService(new Intent(this, ComputerManagerService.class), connection, Service.BIND_AUTO_CREATE);
    }

    @Override protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        state.putString(STATE_CHOSEN, chosen);
    }

    @Override protected void onResume() {
        super.onResume();
        foreground = true;
        poll();
        refresh();
    }

    @Override protected void onPause() {
        super.onPause();
        foreground = false;
        if (polling && manager != null) manager.stopPolling();
        polling = false;
    }

    @Override protected void onDestroy() {
        super.onDestroy();
        hostActions.destroy();
        if (bound) unbindService(connection);
        bound = false;
    }

    /** Where the PC stands with USB devices comes with what it says about itself. */
    private void poll() {
        if (polling || !foreground || manager == null) return;
        polling = true;
        manager.startPolling(details -> {
            if (!details.uuid.equalsIgnoreCase(computer.uuid)) return;
            ComputerDetails now = new ComputerDetails(details);
            runOnUiThread(() -> {
                if (isFinishing() || isDestroyed()) return;
                now.alias = HostNames.get(this, now.uuid);
                computer = now;
                refresh();
            });
        });
    }

    /** The margins and columns are the new window's; the chosen device, the focus, the scroll and an open question stay. */
    @Override public void onConfigurationChanged(Configuration changed) {
        super.onConfigurationChanged(changed);
        if (list == null) return;
        int focused = list.focused(), scrolled = ((ScrollView) list.getParent().getParent()).getScrollY();
        boolean onMore = focused >= 0 && list.row(focused).more != null && list.row(focused).more.isFocused();
        fill();
        UiHelper.notifyNewRootView(this);
        ((ScrollView) list.getParent().getParent()).post(() -> ((ScrollView) list.getParent().getParent()).scrollTo(0, scrolled));
        if (focused < 0 || focused >= list.getChildCount()) return;
        UsbDeviceList.Row row = list.row(focused);
        View again = onMore || row.action == null ? row.more : row.action;
        if (again != null) again.requestFocus();
    }

    private void fill() {
        FrameLayout page = SubPage.alone(this, R.string.stream_usb_devices, this::finish);
        list = new UsbDeviceList(this);
        LinearLayout rows = new LinearLayout(this);
        rows.setOrientation(LinearLayout.VERTICAL);
        LinearLayout.LayoutParams under = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        under.topMargin = getResources().getDimensionPixelSize(R.dimen.space_s);
        rows.addView(list, under);
        none = new RowPage(rows).text(getText(R.string.usb_none));
        about = new LinearLayout(this);
        about.setOrientation(LinearLayout.VERTICAL);
        sides = new Sides(this);
        for (View body : new View[] {rows, about}) {
            FrameLayout side = new FrameLayout(this);
            // The crease cuts a long list in the middle of the screen: it fades out there instead.
            ScrollView scroll = TopAppBar.addScrollingBody(side, body);
            scroll.setVerticalFadingEdgeEnabled(true);
            scroll.setFadingEdgeLength(getResources().getDimensionPixelSize(R.dimen.space_xl));
            sides.addView(side);
        }
        page.addView(sides, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        shown = null;
        refresh();
    }

    /** The PC and the devices as they are now. Nothing is drawn anew while nothing changed. */
    private void refresh() {
        if (list == null) return;
        UsbHostState state = UsbHostState.known(computer.uuid);
        boolean takes = state != null && state.takes();
        UsbAnswers answers = UsbAnswers.before(this, computer.uuid);
        devices.clear();
        if (UsbQuestions.hasUsb(this)) {
            UsbManager usbManager = (UsbManager) getSystemService(Context.USB_SERVICE);
            devices.addAll(UsbTable.rows(UsbForwarding.plugged(usbManager), answers,
                    device -> UsbForwarding.refused(usbManager, answers, device) ? UsbTable.Stand.FAILED : UsbTable.Stand.HERE,
                    false, state == null ? null : state.id(), false));
        }
        List<UsbDeviceList.Line> lines = new ArrayList<>();
        UsbDeviceList.Line pc = UsbDeviceList.pcLine(this, computer.displayName(), state);
        pcRow = pc != null;
        if (pcRow) lines.add(pc);
        for (UsbTable.Row row : devices) {
            UsbDeviceList.Line line = UsbDeviceList.line(this, row, why(row));
            lines.add(takes || line.press() != UsbDeviceList.Press.USE ? line : line.without());
        }
        if (lines.equals(shown)) return;
        shown = lines;
        list.show(lines, this);
        none.setVisibility(devices.isEmpty() ? View.VISIBLE : View.GONE);
        tell();
    }

    /** Before a stream only Android's no keeps a device that comes along here. */
    private String why(UsbTable.Row row) {
        return row.state == UsbTable.State.FAILED ? getString(R.string.usb_android_refused) : null;
    }

    /** The device whose rest stands beside the list: the chosen one, or the first. */
    private int chosen() {
        for (int i = 0; i < devices.size(); i++) if (devices.get(i).device.getDeviceName().equals(chosen)) return i;
        return devices.isEmpty() ? -1 : 0;
    }

    private UsbDeviceMore more(UsbTable.Row row) {
        UsbHostState state = UsbHostState.known(computer.uuid);
        boolean takes = state != null && state.takes();
        UsbAnswers answers = UsbAnswers.before(this, computer.uuid);
        return new UsbDeviceMore(this, row, why(row), answers.along(row.key), takes ? () -> steps.use(row, computer) : null,
                !answers.automatic() ? null : on -> {
                    if (on) steps.bringAlong(row, computer);
                    else UsbAnswers.before(this, computer.uuid).bringAlong(row.key, row.remembers, false);
                    refresh();
                    if (!on || UsbAnswers.before(this, computer.uuid).along(row.key)) return;
                    // Android asks first, and the switch would say yes before the answer.
                    if (more != null) more.dismiss();
                    tell();
                });
    }

    /** What "…" says about the chosen device, on the other side of the crease. */
    private void tell() {
        boolean focused = about.hasFocus();
        about.removeAllViews();
        int index = chosen();
        list.choose(sides.both() && index >= 0 ? index + (pcRow ? 1 : 0) : -1);
        if (index < 0) return;
        UsbTable.Row row = devices.get(index);
        more(row).fill(new RowPage(about), UsbDeviceList.line(this, row, why(row)).state());
        if (focused) about.requestFocus();
    }

    @Override public void press(int index, UsbDeviceList.Press press) {
        if (press == UsbDeviceList.Press.SET_UP) {
            hostActions.setUpUsb(computer);
            return;
        }
        UsbTable.Row row = devices.get(index - (pcRow ? 1 : 0));
        if (press == UsbDeviceList.Press.USE) {
            steps.use(row, computer);
            return;
        }
        UsbAnswers.before(this, computer.uuid).answer(row.key, row.remembers, false);
        refresh();
    }

    @Override public void more(int index) {
        UsbTable.Row row = devices.get(index - (pcRow ? 1 : 0));
        chosen = row.device.getDeviceName();
        if (sides.both()) {
            tell();
            return;
        }
        more = new ActionSheet(this, row.name);
        more.setSubtitle(UsbDeviceList.line(this, row, why(row)).state());
        more(row).fill(more);
        more.show();
    }

    /** One side for the list, or one on each side of a flat crease. A half-open fold leaves the page one half already. */
    private final class Sides extends ViewGroup {
        private final AdaptiveLayout layout;
        private boolean both;

        Sides(Activity page) {
            super(page);
            setClipChildren(false);
            layout = AdaptiveLayout.attach(page, page.findViewById(android.R.id.content));
            layout.setCreaseObserver(this::requestLayout);
        }

        boolean both() {
            return both;
        }

        @Override protected void onMeasure(int widthSpec, int heightSpec) {
            setMeasuredDimension(MeasureSpec.getSize(widthSpec), MeasureSpec.getSize(heightSpec));
        }

        @Override protected void onLayout(boolean changed, int l, int t, int r, int b) {
            int[] at = new int[2];
            getLocationInWindow(at);
            Rect[] parts = layout.besideCrease(new Rect(at[0], at[1], at[0] + r - l, at[1] + b - t),
                    getResources().getDimensionPixelSize(R.dimen.screen_gutter));
            both = parts.length == 2;
            int index = chosen();
            list.choose(both && index >= 0 ? index + (pcRow ? 1 : 0) : -1);
            // An open sheet says the same as the side that has just appeared.
            if (both && more != null && more.isShowing()) post(more::dismiss);
            for (int i = 0; i < 2; i++) {
                View side = getChildAt(i);
                side.setVisibility(i < parts.length ? VISIBLE : INVISIBLE);
                Rect part = i < parts.length ? parts[i] : new Rect();
                side.measure(MeasureSpec.makeMeasureSpec(part.width(), MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(part.height(), MeasureSpec.EXACTLY));
                side.layout(part.left - at[0], part.top - at[1], part.right - at[0], part.bottom - at[1]);
            }
        }
    }
}
