/** A game-page PC selection uses the same cached copies as Home, without launching or waking a game. */
package com.limelight.console;

import android.content.Intent;

import com.limelight.LimeLog;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;

import java.util.Collections;
import java.util.List;
import java.util.concurrent.Executor;

final class GamePcChoice {
    private GamePcChoice() {}

    static void open(GameDetailActivity page, HomeModel.HostCard picked, GameDetailModel model, ConsoleRepository repo,
                     List<ComputerDetails> hosts, Executor worker) {
        if (model != null && picked.uuid.equals(model.hostUuid)) {
            HostCapsule.openLibrary(page, picked.uuid, picked.name);
            return;
        }
        worker.execute(() -> {
            ConsoleSnapshot.Source other = copy(picked.uuid, model, repo, hosts);
            page.runOnUiThread(() -> {
                if (page.isFinishing() || page.isDestroyed()) return;
                if (other != null) {
                    page.startActivity(new Intent(page, page.getClass()).putExtra(GameDetailActivity.EXTRA_HOST_UUID, other.hostUuid)
                            .putExtra(GameDetailActivity.EXTRA_HOST_NAME, other.hostName).putExtra(GameDetailActivity.EXTRA_APP_ID, other.appId)
                            .putExtra(GameDetailActivity.EXTRA_STABLE_ID, other.stableId()).putExtra(GameDetailActivity.EXTRA_TITLE, other.title));
                } else {
                    HomeHostFilter.set(page, picked.uuid);
                    page.startActivity(new Intent(page, ConsoleHomeActivity.class));
                }
            });
        });
    }

    private static ConsoleSnapshot.Source copy(String uuid, GameDetailModel model, ConsoleRepository repo, List<ComputerDetails> hosts) {
        if (model == null || model.source == null || repo == null) return null;
        try {
            for (ConsoleSnapshot.Source copy : HomeModel.of(repo.cached(hosts), Collections.emptySet()).copiesOf(model.source)) {
                if (uuid.equals(copy.hostUuid) && !copy.hidden && copy.appId != 0) return copy;
            }
        } catch (RuntimeException e) {
            LimeLog.warning("Could not read the game's other copies: " + e);
        }
        return null;
    }
}
