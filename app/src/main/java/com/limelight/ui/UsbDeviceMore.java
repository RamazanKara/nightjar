package com.limelight.ui;

import android.content.Context;
import android.view.ViewGroup;

import com.limelight.R;
import com.limelight.binding.usb.UsbTable;
import com.limelight.preferences.RowPage;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.function.Consumer;

/**
 * What "…" says about a USB device, in a sheet or beside the list on an unfolded screen: why it stands where it stands, what
 * lending it costs, whether it comes along by itself, and its number for who needs it. Desktop Nightjar opens the same under the row.
 */
public final class UsbDeviceMore {
    private final Context context;
    private final UsbTable.Row row;
    private final String why;
    private final boolean along, lend;
    private final Runnable use;
    private final Consumer<Boolean> bringAlong;

    /** {@code use} is null while the PC takes no devices, {@code bringAlong} where the game's settings keep them all here. */
    public UsbDeviceMore(Context context, UsbTable.Row row, String why, boolean along, Runnable use, Consumer<Boolean> bringAlong) {
        this.context = context;
        this.row = row;
        this.why = why;
        this.along = along;
        this.use = use;
        this.bringAlong = bringAlong;
        lend = use != null && row.act == null;
    }

    private List<CharSequence> notes() {
        List<CharSequence> notes = new ArrayList<>();
        if (why != null) notes.add(why);
        if (row.stopsHere) notes.add(context.getText(R.string.usb_stops_here));
        else if (row.kind == UsbTable.Kind.DRIVE) notes.add(context.getText(R.string.usb_eject_first));
        else if (row.way == UsbTable.Way.STREAM) notes.add(context.getText(R.string.usb_in_stream_note));
        return notes;
    }

    private String id() {
        return String.format(Locale.ROOT, "%04x:%04x", row.device.getVendorId(), row.device.getProductId());
    }

    private boolean maySwitch() {
        return bringAlong != null && (row.mayComeAlong || along);
    }

    /** Into a sheet or a page of one. */
    public void fill(ActionSheet sheet) {
        for (CharSequence note : notes()) sheet.addNote(sheet.addGroup(), note, false);
        if (maySwitch()) {
            var toggle = sheet.addSwitchRow(sheet.addRowGroup(), context.getText(R.string.usb_by_itself), along);
            toggle.setOnClickListener(view -> bringAlong.accept(toggle.isChecked()));
        }
        if (lend) {
            sheet.addAction(R.drawable.ic_usb, context.getText(R.string.usb_use)).setOnClickListener(view -> {
                sheet.dismiss();
                use.run();
            });
        }
        sheet.addInfo(context.getText(R.string.usb_id), id());
    }

    /** Beside the list. */
    public void fill(RowPage page, String state) {
        ViewGroup group = page.group(null);
        page.row(group, row.name, state, null);
        for (CharSequence note : notes()) page.text(note);
        group = page.group(null);
        if (maySwitch()) page.toggle(group, context.getText(R.string.usb_by_itself), null, along, bringAlong);
        page.row(group, context.getText(R.string.usb_id), id(), null);
        if (lend) page.button(page.buttons(), R.string.usb_use, false, use);
    }
}
