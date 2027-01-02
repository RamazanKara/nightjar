/**
 * First-press Play behaviour on Showcase's Home: a first press on a game brings Play onto the stage (for
 * "Your games" while stage Play is in view) or directly onto the cover, and a second press starts it.
 * Outside taps, Back, focus movement or leaving Home dismiss the armed cover cleanly.
 */
package com.limelight.console;

import android.app.Activity;
import android.graphics.Rect;
import android.view.MotionEvent;
import android.view.View;

import androidx.core.view.ViewCompat;

import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.CoverCard;

import java.lang.ref.WeakReference;

final class ShowcaseCoverPlay {
    interface Host {
        Activity activity();
        ComputerDetails host(String uuid);
        boolean resumes(HomeModel.GameCard card);
        String playingOn(HomeModel.GameCard card);
        void turnStage(HomeModel.GameCard card);
        void centerYoursCard(View card);
        View stagePlay();
        View stageView();
        View yoursCardFor(String key);
        void play(HomeModel.GameCard card);
        void wake(HomeModel.GameCard card);
        void openGame(HomeModel.GameCard card);
        void openMenu(HomeModel.GameCard card);
        void onBackStateChanged(boolean active);
    }

    private final Host host;
    private String armedKey;
    private WeakReference<CoverCard> armedCard;
    private CharSequence armedBaseDescription;
    private int armedOptionsActionId = View.NO_ID;
    /** Card key in "Your games" that moved D-pad focus to stage Play; Back returns to it while focus stays on stage. */
    private String pressedFromKey;

    ShowcaseCoverPlay(Host host) {
        this.host = host;
    }

    boolean hasActiveBack() {
        if (armedKey != null) return true;
        return pressedFromKey != null && isFocusOnStage();
    }

    boolean onCardPress(View view, String shelf, HomeModel.GameCard card, boolean listLine) {
        if (listLine) return false;
        if (card.key.equals(armedKey)) {
            disarm(false);
            launchOrOpen(card);
            return true;
        }
        disarm(false);
        host.turnStage(card);
        boolean inYours = ConsoleHomeListAdapter.YOURS_SHELF.equals(shelf);
        boolean touchMode = view.isInTouchMode();
        if (inYours && touchMode) {
            host.centerYoursCard(view);
        }
        boolean stageVisible = isStagePlayVisible();
        if (inYours && stageVisible) {
            if (!touchMode) {
                View play = host.stagePlay();
                if (play != null && play.requestFocus()) {
                    pressedFromKey = card.key;
                    notifyBack();
                    return true;
                }
            } else {
                // One Play is enough: the stage already shows Play for this game.
                return true;
            }
        }
        if (view instanceof CoverCard) {
            arm((CoverCard) view, card, touchMode);
            return true;
        }
        return false;
    }

    private void arm(CoverCard cardView, HomeModel.GameCard card, boolean touchMode) {
        applyArmed(cardView, card, touchMode, true);
        notifyBack();
    }

    /** Re-applies the armed Play overlay and TalkBack label when RecyclerView rebinds an already-armed cover. */
    void rebindIfArmed(CoverCard cardView, HomeModel.GameCard card) {
        if (armedKey == null || cardView == null || card == null || !armedKey.equals(card.key)) return;
        applyArmed(cardView, card, cardView.isInTouchMode(), false);
    }

    private void applyArmed(CoverCard cardView, HomeModel.GameCard card, boolean touchMode, boolean fresh) {
        Activity activity = host.activity();
        ComputerDetails pc = host.host(card.hostUuid);
        boolean away = pc == null || pc.state != ComputerDetails.State.ONLINE;
        boolean opens = HomeHero.opensPage(card, pc);
        int iconRes;
        String actionLabel;
        if (away && card.hostCount == 1 && pc != null && card.hostUuid.equals(pc.uuid)
                && !card.notAdded() && !card.notInstalled() && HostWaker.canWake(activity, pc)) {
            iconRes = R.drawable.ic_glass_power;
            actionLabel = activity.getString(R.string.console_wake_and_play);
        } else if (opens) {
            iconRes = R.drawable.ic_glass_right;
            actionLabel = activity.getString(R.string.console_hint_open);
        } else if (host.playingOn(card) != null) {
            iconRes = R.drawable.ic_glass_play;
            actionLabel = activity.getString(R.string.continue_here_action);
        } else {
            iconRes = R.drawable.ic_glass_play;
            actionLabel = activity.getString(HomeHero.playLabel(host.resumes(card)));
        }
        if (fresh && !touchMode && !cardView.hasFocus()) cardView.requestFocus();
        if (armedOptionsActionId != View.NO_ID) {
            CoverCard prev = armedCard == null ? null : armedCard.get();
            if (prev != null) ViewCompat.removeAccessibilityAction(prev, armedOptionsActionId);
        }
        armedKey = card.key;
        armedCard = new WeakReference<>(cardView);
        armedBaseDescription = cardView.getContentDescription();
        cardView.setCoverPlay(true, iconRes, touchMode, fresh, () -> {
            disarm(false);
            host.openMenu(card);
        });
        String base = armedBaseDescription == null ? card.title : armedBaseDescription.toString();
        cardView.setContentDescription(actionLabel + ", " + base);
        armedOptionsActionId = ViewCompat.addAccessibilityAction(cardView,
                activity.getString(R.string.console_hint_options), (v, args) -> {
                    disarm(false);
                    host.openMenu(card);
                    return true;
                });
        if (fresh) cardView.announceForAccessibility(actionLabel + ", " + card.title);
    }

    private void launchOrOpen(HomeModel.GameCard card) {
        ComputerDetails pc = host.host(card.hostUuid);
        boolean away = pc == null || pc.state != ComputerDetails.State.ONLINE;
        if (away && card.hostCount == 1 && pc != null && card.hostUuid.equals(pc.uuid)
                && !card.notAdded() && !card.notInstalled() && HostWaker.canWake(host.activity(), pc)) {
            host.wake(card);
            return;
        }
        if (HomeHero.opensPage(card, pc)) {
            host.openGame(card);
            return;
        }
        host.play(card);
    }

    void onTouchDown(MotionEvent event) {
        if (armedKey == null) return;
        CoverCard card = armedCard == null ? null : armedCard.get();
        if (card == null || !card.isAttachedToWindow()) {
            disarm(false);
            return;
        }
        int[] loc = new int[2];
        card.getLocationOnScreen(loc);
        float x = event.getRawX(), y = event.getRawY();
        if (x < loc[0] || x > loc[0] + card.getWidth() || y < loc[1] || y > loc[1] + card.getHeight()) {
            disarm(false);
        }
    }

    void onFocusChanged(View newFocus) {
        if (armedKey != null) {
            CoverCard card = armedCard == null ? null : armedCard.get();
            if (card == null || (newFocus != null && newFocus != card && !card.isInTouchMode())) {
                disarm(false);
            }
        }
        if (pressedFromKey != null && !isUnder(host.stageView(), newFocus)) {
            pressedFromKey = null;
            notifyBack();
        }
    }

    boolean onBackPressed() {
        if (armedKey != null) {
            CoverCard card = armedCard == null ? null : armedCard.get();
            boolean keepFocus = card != null && !card.isInTouchMode();
            disarm(false);
            if (keepFocus && card.isAttachedToWindow()) card.requestFocus();
            return true;
        }
        if (pressedFromKey != null && isFocusOnStage()) {
            String key = pressedFromKey;
            pressedFromKey = null;
            notifyBack();
            View target = host.yoursCardFor(key);
            if (target != null) target.requestFocus();
            return true;
        }
        return false;
    }

    void disarm() {
        disarm(true);
    }

    private void disarm(boolean clearFrom) {
        CoverCard card = armedCard == null ? null : armedCard.get();
        if (card != null) {
            card.clearCoverPlay();
            if (armedBaseDescription != null) card.setContentDescription(armedBaseDescription);
            if (armedOptionsActionId != View.NO_ID) {
                ViewCompat.removeAccessibilityAction(card, armedOptionsActionId);
            }
        }
        armedKey = null;
        armedCard = null;
        armedBaseDescription = null;
        armedOptionsActionId = View.NO_ID;
        if (clearFrom) pressedFromKey = null;
        notifyBack();
    }

    private boolean isStagePlayVisible() {
        View play = host.stagePlay();
        if (play == null || !play.isShown() || play.getWidth() <= 0 || play.getHeight() <= 0) return false;
        Rect visible = new Rect();
        return play.getGlobalVisibleRect(visible)
                && visible.width() >= play.getWidth() - 2
                && visible.height() >= play.getHeight() - 2;
    }

    private boolean isFocusOnStage() {
        View stage = host.stageView();
        View focused = host.activity().getCurrentFocus();
        return stage != null && focused != null && isUnder(stage, focused);
    }

    private static boolean isUnder(View parent, View child) {
        for (View at = child; at != null && parent != null; at = at.getParent() instanceof View ? (View) at.getParent() : null) {
            if (at == parent) return true;
        }
        return false;
    }

    private void notifyBack() {
        host.onBackStateChanged(hasActiveBack());
    }
}
