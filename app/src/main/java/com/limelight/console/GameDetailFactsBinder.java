package com.limelight.console;

import android.app.Activity;
import android.text.TextUtils;
import android.view.View;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.ui.IgdbRatingRingView;

import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/**
 * Binds expanded IGDB game facts into the modular {@code More details} glass cards on Game Detail:
 * Synopsis card (tap to expand), IGDB circular rating rings card (Members & Critics), and Release / Publisher /
 * Genres / Themes / Time-to-beat metadata card.
 */
final class GameDetailFactsBinder {
    private final Activity activity;
    private final View synopsisCard;
    private final TextView synopsisText;
    private final View ratingsCard;
    private final IgdbRatingRingView membersRing;
    private final IgdbRatingRingView criticsRing;
    private final View metadataCard;
    private final TextView releasePublisher;
    private final TextView factsLines;
    private boolean synopsisExpanded;

    GameDetailFactsBinder(Activity activity) {
        this.activity = activity;
        synopsisCard = activity.findViewById(R.id.detail_card_synopsis);
        synopsisText = activity.findViewById(R.id.detail_synopsis_text);
        ratingsCard = activity.findViewById(R.id.detail_card_ratings);
        membersRing = activity.findViewById(R.id.detail_rating_members);
        criticsRing = activity.findViewById(R.id.detail_rating_critics);
        metadataCard = activity.findViewById(R.id.detail_card_metadata);
        releasePublisher = activity.findViewById(R.id.detail_meta_release_publisher);
        factsLines = activity.findViewById(R.id.detail_meta_facts_lines);
        if (synopsisCard != null && synopsisText != null) {
            synopsisCard.setOnClickListener(v -> {
                synopsisExpanded = !synopsisExpanded;
                synopsisText.setMaxLines(synopsisExpanded ? Integer.MAX_VALUE : 5);
            });
        }
    }

    /** Hides all IGDB detail cards (e.g. while switching or before facts arrive). */
    void clear() {
        synopsisExpanded = false;
        if (synopsisCard != null) synopsisCard.setVisibility(View.GONE);
        if (ratingsCard != null) ratingsCard.setVisibility(View.GONE);
        if (metadataCard != null) metadataCard.setVisibility(View.GONE);
    }

    /** Populates the modular detail cards from a raw IGDB {@code facts} JSON object. */
    void bind(JSONObject facts) {
        GameInfoModel.Details details = GameInfoModel.details(facts);
        if (details == null || details.isEmpty()) {
            clear();
            return;
        }
        if (synopsisCard != null && synopsisText != null) {
            if (details.summary != null && !details.summary.isEmpty()) {
                synopsisText.setText(details.summary);
                synopsisText.setMaxLines(synopsisExpanded ? Integer.MAX_VALUE : 5);
                synopsisCard.setVisibility(View.VISIBLE);
            } else {
                synopsisCard.setVisibility(View.GONE);
            }
        }
        if (ratingsCard != null && membersRing != null && criticsRing != null) {
            boolean hasMembers = details.rating != null && details.rating > 0;
            boolean hasCritics = details.aggregatedRating != null && details.aggregatedRating > 0;
            if (hasMembers) {
                membersRing.setRating(details.rating, details.ratingCount, activity.getString(R.string.game_info_members));
                membersRing.setVisibility(View.VISIBLE);
            } else {
                membersRing.setVisibility(View.GONE);
            }
            if (hasCritics) {
                criticsRing.setRating(details.aggregatedRating, details.aggregatedRatingCount, activity.getString(R.string.game_info_critics));
                criticsRing.setVisibility(View.VISIBLE);
            } else {
                criticsRing.setVisibility(View.GONE);
            }
            ratingsCard.setVisibility(hasMembers || hasCritics ? View.VISIBLE : View.GONE);
        }
        if (metadataCard != null && releasePublisher != null && factsLines != null) {
            List<String> topParts = new ArrayList<>();
            if (details.releaseYear != null && details.releaseYear > 0) {
                topParts.add(activity.getString(R.string.game_info_released) + ": " + details.releaseYear);
            }
            if (details.publisher != null && !details.publisher.isEmpty()) {
                topParts.add(activity.getString(R.string.game_info_publisher) + ": " + details.publisher);
            }
            if (!topParts.isEmpty()) {
                releasePublisher.setText(TextUtils.join("  ·  ", topParts));
                releasePublisher.setVisibility(View.VISIBLE);
            } else {
                releasePublisher.setVisibility(View.GONE);
            }
            List<String> lines = GameInfo.describe(activity, facts);
            if (!lines.isEmpty()) {
                factsLines.setText(TextUtils.join("\n", lines));
                factsLines.setVisibility(View.VISIBLE);
            } else {
                factsLines.setVisibility(View.GONE);
            }
            metadataCard.setVisibility(!topParts.isEmpty() || !lines.isEmpty() ? View.VISIBLE : View.GONE);
        }
    }
}
