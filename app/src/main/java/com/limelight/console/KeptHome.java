package com.limelight.console;

import android.app.Activity;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;

import androidx.lifecycle.ViewModel;
import androidx.lifecycle.ViewModelProvider;
import androidx.lifecycle.ViewModelStoreOwner;

import com.limelight.computers.ComputerManagerService;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;

import org.json.JSONObject;

import java.util.List;

/**
 * What Home, All games or a game's page showed, for the page that takes its place when the screen is folded, opened, turned or split: it
 * starts with the same games at the same place instead of an empty page that waits for the PCs. It is used once and holds no view.
 */
public final class KeptHome extends ViewModel {
    /** How long what is known of the PCs outlives the old page: the new one is there within a second. */
    private static final long HOLD_MS = 10_000;

    /** Everything a new page needs for its first frame. */
    static final class Page {
        final HomeModel model;
        final ConsoleSnapshot snapshot;
        final List<ComputerDetails> hosts;
        final String uniqueId, heroKey;
        final HomeFocusManager.Place place;
        final boolean atStart;

        Page(HomeModel model, ConsoleSnapshot snapshot, List<ComputerDetails> hosts, String uniqueId, String heroKey, HomeFocusManager.Place place, boolean atStart) {
            this.model = model;
            this.snapshot = snapshot;
            this.hosts = hosts;
            this.uniqueId = uniqueId;
            this.heroKey = heroKey;
            this.place = place;
            this.atStart = atStart;
        }
    }

    /** The same for All games. The list keeps its own place. */
    static final class Library {
        final HomeModel model;
        final List<ComputerDetails> hosts;
        final String uniqueId;

        Library(HomeModel model, List<ComputerDetails> hosts, String uniqueId) {
            this.model = model;
            this.hosts = hosts;
            this.uniqueId = uniqueId;
        }
    }

    /** The same for a game's page. */
    static final class Detail {
        final GameDetailModel model;
        final ComputerDetails computer;
        final List<ComputerDetails> hosts;
        final String uniqueId;
        final ConsoleSnapshot.Host similar;
        final JSONObject facts;
        final boolean favourite, hidden;

        Detail(GameDetailModel model, ComputerDetails computer, List<ComputerDetails> hosts, String uniqueId, ConsoleSnapshot.Host similar, JSONObject facts,
                boolean favourite, boolean hidden) {
            this.model = model;
            this.computer = computer;
            this.hosts = hosts;
            this.uniqueId = uniqueId;
            this.similar = similar;
            this.facts = facts;
            this.favourite = favourite;
            this.hidden = hidden;
        }
    }

    private Object page;

    static KeptHome of(Activity activity) {
        return new ViewModelProvider((ViewModelStoreOwner) activity).get(KeptHome.class);
    }

    void put(Object page) {
        this.page = page;
    }

    /** What the page before this one left, or null. */
    <T> T take(Class<T> kind) {
        Object kept = page;
        page = null;
        return kind.isInstance(kept) ? kind.cast(kept) : null;
    }

    /** The service that knows the PCs would end with the old page and ask every PC again: it is held until the new page has it. */
    static void holdPcs(Context context) {
        Context app = context.getApplicationContext();
        ServiceConnection hold = new ServiceConnection() {
            @Override public void onServiceConnected(ComponentName name, IBinder service) { }

            @Override public void onServiceDisconnected(ComponentName name) { }
        };
        if (!app.bindService(new Intent(app, ComputerManagerService.class), hold, Context.BIND_AUTO_CREATE)) return;
        new Handler(Looper.getMainLooper()).postDelayed(() -> app.unbindService(hold), HOLD_MS);
    }
}
