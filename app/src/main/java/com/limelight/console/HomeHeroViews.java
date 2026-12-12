package com.limelight.console;

import android.content.Context;
import android.view.KeyEvent;
import android.view.View;
import android.widget.ImageView;
import android.widget.TextView;

import androidx.recyclerview.widget.RecyclerView;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.AppTheme;
import com.limelight.ui.CoverCard;
import com.limelight.ui.InputSource;
import com.limelight.ui.Motion;

import java.util.function.Consumer;
import java.util.function.Function;
import java.util.function.Supplier;

/**
 * A hero's views for its game. On a portrait phone the upper viewport showcases unobstructed sharp full-bleed hero art
 * melting directly into the 3-across Recently Played row where the active card reveals its bold title and circular
 * Rubylight Ruby quick-play button; on a landscape handheld the hero art fills the viewport behind the left-anchored
 * title, Play/Favourite actions, and bottom horizontal cover strip. The active game hangs on the item as a tag, where
 * {@link HomeHeroStage} finds whose art to show.
 */
abstract class HomeHeroViews {
    final MaterialButton play;
    final ConsoleHomeAdapter.Listener listener;
    final Context context;
    private final View item;
    private final TextView name;
    private final TextView line;
    HomeModel.GameCard game;

    HomeHeroViews(View root, ConsoleHomeAdapter.Listener listener) {
        this.item = root;
        this.name = root.findViewById(R.id.hero_title);
        this.line = root.findViewById(R.id.hero_line);
        this.play = root.findViewById(R.id.hero_play);
        this.listener = listener;
        this.context = root.getContext();
        if (play != null) {
            play.setOnClickListener(v -> {
                if (game != null) listener.onHeroPlay(game);
            });
            play.setOnLongClickListener(v -> {
                if (game != null) listener.onGameMenu(game);
                return game != null;
            });
            // The first key after a finger lands on Play, not on whatever comes first in the tree.
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) play.setFocusedByDefault(true);
            play.setOnFocusChangeListener((v, focused) -> {
                if (focused && game != null) listener.onHeroShown(game);
                listener.onHeroFocus(focused ? "" : null);
            });
        }
    }

    /** Primary focus target inside this hero (Play button on wide layouts, active cover card on portrait phone). */
    View focusTarget() {
        return play;
    }

    /**
     * Updates the active hero game tag (and optional headline/metadata views on wide layouts).
     * {@code keepLine} keeps the line's place when there is nothing to say.
     */
    void name(HomeModel.GameCard card, boolean keepLine) {
        if (name != null) name.setText(card.title);
        if (line != null) {
            CharSequence said = wideLineOf(context, card, System.currentTimeMillis());
            line.setText(said);
            line.setVisibility(said != null && said.length() > 0 ? View.VISIBLE : keepLine ? View.INVISIBLE : View.GONE);
        }
        item.setTag(HomeHeroStage.GAME, card);
    }

    /** {@code animate}: the game changed under a press, so the new one comes in; a refresh just writes. */
    abstract void show(HomeHero hero, String key, boolean animate);

    /** A line of the panel: when it was last played, else where it is. */
    static CharSequence lineOf(Context context, HomeModel.GameCard card, long now) {
        if (card.lastPlayed != null && card.lastPlayed > 0) {
            // The host's time is in seconds.
            return PlayedWhen.of(context, card.lastPlayed * 1000L, now);
        }
        return ShelfAdapter.CardHolder.whereOf(context, card);
    }

    /** Concise single-line metadata for wide hero: store · last played (or host), avoiding floating chip clutter. */
    private static CharSequence wideLineOf(Context context, HomeModel.GameCard card, long now) {
        CharSequence when = lineOf(context, card, now);
        String store = card.storeName();
        if (store != null && !store.isEmpty() && when != null && when.length() > 0) {
            return store + " · " + when;
        }
        if (store != null && !store.isEmpty()) return store;
        return when;
    }

    static HomeHeroViews phone(View root, RecyclerView cards, ShelfLayoutManager layout, ShelfAdapter adapter,
                               ShelfAdapter.Env heroEnv, ConsoleHomeAdapter.Listener listener,
                               Consumer<HomeModel.GameCard> onActive) {
        return new Phone(root, cards, layout, adapter, heroEnv, listener, onActive);
    }

    static HomeHeroViews wide(View root, Context context, ConsoleHomeAdapter.Listener listener, Supplier<CoverLoaders> covers,
                              Function<String, ComputerDetails> hosts) {
        return new Wide(root, listener, covers, hosts);
    }

    private static final class Phone extends HomeHeroViews {
        private final View artSpacer;
        private final RecyclerView cards;
        private final ShelfLayoutManager layout;
        private final ShelfAdapter adapter;
        private final ShelfAdapter.Env heroEnv;
        private final Consumer<HomeModel.GameCard> onActive;
        private HomeHero hero;

        Phone(View root, RecyclerView cards, ShelfLayoutManager layout, ShelfAdapter adapter,
              ShelfAdapter.Env heroEnv, ConsoleHomeAdapter.Listener listener, Consumer<HomeModel.GameCard> onActive) {
            super(root, listener);
            this.artSpacer = root.findViewById(R.id.hero_art_spacer);
            this.cards = cards;
            this.layout = layout;
            this.adapter = adapter;
            this.heroEnv = heroEnv;
            this.onActive = onActive;
        }

        @Override
        View focusTarget() {
            if (hero == null || game == null) return cards.getChildAt(0);
            int pos = hero.indexOf(game.key);
            RecyclerView.ViewHolder vh = cards.findViewHolderForAdapterPosition(pos);
            return vh != null ? vh.itemView : cards.getChildAt(0);
        }

        @Override
        void show(HomeHero next, String key, boolean animate) {
            HomeModel.GameCard before = game;
            // Reserve the banner once per row so changing the selection never moves the
            // cards under a finger. Most classic libraries supply only portrait covers.
            if (hero != next) {
                boolean reserve = !AppTheme.isHighContrast(context) && hasWideArtSource(next);
                artSpacer.setVisibility(reserve ? View.VISIBLE : View.GONE);
            }
            hero = next;
            int position = next.indexOf(key);
            HomeModel.GameCard active = next.games.get(position);
            game = active;
            String prevKey = heroEnv.activeHeroKey;
            heroEnv.activeHeroKey = active.key;
            name(active, false);
            onActive.accept(active);
            if (!active.key.equals(prevKey)) {
                updateActiveOverlay(prevKey, active.key);
            }
            if (!animate && (before == null || !before.key.equals(active.key))) {
                listener.onHeroShown(active);
            }
            if (animate) {
                View target = layout.findViewByPosition(position);
                if (target == null) {
                    layout.scrollToPositionWithOffset(position, 0);
                }
            }
        }

        private boolean hasWideArtSource(HomeHero row) {
            for (HomeModel.GameCard card : row.games) {
                if (card.source != null && card.source.heroPath != null && !card.source.heroPath.isEmpty()) return true;
            }
            return GameInfo.coverWanted(context);
        }

        /**
         * Updates only the previous and newly active hero cards without calling synchronous
         * {@code notifyDataSetChanged()} inside focus/layout callbacks. Attached ViewHolders update
         * in place (preserving focus and springs); detached cached positions receive a deferred payload rebind.
         */
        private void updateActiveOverlay(String prevKey, String nextKey) {
            int oldPos = prevKey == null ? -1 : adapter.positionOfKey(prevKey);
            int newPos = adapter.positionOfKey(nextKey);
            boolean oldUpdated = bindVisibleHeroActive(oldPos);
            boolean newUpdated = newPos != oldPos && bindVisibleHeroActive(newPos);
            if ((oldPos >= 0 && !oldUpdated) || (newPos >= 0 && newPos != oldPos && !newUpdated)) {
                cards.post(() -> {
                    if (oldPos >= 0 && oldPos < adapter.getItemCount()) {
                        adapter.notifyItemChanged(oldPos, ShelfAdapter.PAYLOAD_ACTIVE_HERO);
                    }
                    if (newPos >= 0 && newPos != oldPos && newPos < adapter.getItemCount()) {
                        adapter.notifyItemChanged(newPos, ShelfAdapter.PAYLOAD_ACTIVE_HERO);
                    }
                });
            }
        }

        private boolean bindVisibleHeroActive(int pos) {
            if (pos < 0 || pos >= adapter.getItemCount()) return false;
            RecyclerView.ViewHolder vh = cards.findViewHolderForAdapterPosition(pos);
            if (!(vh instanceof ShelfAdapter.CardHolder)) return false;
            ShelfAdapter.Item item = adapter.item(pos);
            if (item == null || item.game == null) return false;
            ((ShelfAdapter.CardHolder) vh).bindHeroActive(item.game);
            return true;
        }
    }

    /** The hairlines between a panel's lines: from the covers' left edge to the panel's right, as a group's rows are. */
    static final class PanelLines extends RecyclerView.ItemDecoration {
        private final android.graphics.Paint line = new android.graphics.Paint();
        private final int start;

        PanelLines(Context context) {
            line.setColor(com.google.android.material.color.MaterialColors.getColor(context, R.attr.glassSeparator, 0));
            android.content.res.Resources res = context.getResources();
            line.setStrokeWidth(Math.max(1f, res.getDisplayMetrics().density * .75f));
            start = Math.round(12 * res.getDisplayMetrics().density);
        }

        @Override
        public void onDraw(android.graphics.Canvas canvas, RecyclerView parent, RecyclerView.State state) {
            boolean rtl = parent.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL;
            int count = parent.getChildCount();
            for (int i = 0; i < count; i++) {
                View row = parent.getChildAt(i);
                if (parent.getChildAdapterPosition(row) <= 0) continue;
                float y = row.getTop() + row.getTranslationY();
                canvas.drawLine(rtl ? 0 : start, y, rtl ? parent.getWidth() - start : parent.getWidth(), y, line);
            }
        }
    }

    private static final class Wide extends HomeHeroViews {
        private final CoverCard cover;
        private final ImageView image;
        private final TextView imageText;
        private final TextView stateChip;
        private final TextView storeChip;
        private final TextView title;
        private final MaterialButton favourite;
        private final MaterialButton quit;
        private final View panel;
        private final RecyclerView rows;
        private final Supplier<CoverLoaders> covers;
        private final Function<String, ComputerDetails> hosts;
        private String shownKey;

        Wide(View root, ConsoleHomeAdapter.Listener listener, Supplier<CoverLoaders> covers, Function<String, ComputerDetails> hosts) {
            super(root, listener);
            this.covers = covers;
            this.hosts = hosts;
            cover = root.findViewById(R.id.hero_cover);
            image = root.findViewById(R.id.hero_cover_image);
            imageText = root.findViewById(R.id.hero_cover_text);
            stateChip = root.findViewById(R.id.hero_chip_state);
            storeChip = root.findViewById(R.id.hero_chip_store);
            title = root.findViewById(R.id.hero_title);
            favourite = root.findViewById(R.id.hero_favourite);
            quit = root.findViewById(R.id.hero_quit);
            panel = root.findViewById(R.id.hero_panel);
            rows = root.findViewById(R.id.shelf_cards);
            float density = context.getResources().getDisplayMetrics().density;
            cover.setShadow(32 * density, 12 * density);
            cover.setOnClickListener(v -> {
                if (game != null) listener.onGame(game);
            });
            cover.setOnLongClickListener(v -> {
                if (game != null) listener.onGameMenu(game);
                return game != null;
            });
            favourite.setOnClickListener(v -> {
                if (game != null) listener.onGameToggleFavourite(game);
            });
            quit.setOnClickListener(v -> {
                if (game != null) listener.onHeroQuit(game);
            });
            View.OnKeyListener more = (v, keyCode, event) -> {
                if (!InputSource.isMoreKey(event) && keyCode != KeyEvent.KEYCODE_BUTTON_X && keyCode != KeyEvent.KEYCODE_MENU) return false;
                if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled() && game != null) listener.onGameMenu(game);
                return true;
            };
            play.setOnKeyListener(more);
            cover.setOnKeyListener(more);
            favourite.setOnKeyListener(more);
            quit.setOnKeyListener(more);
            View.OnFocusChangeListener word = (v, focused) -> listener.onHeroFocus(focused ? ((TextView) v).getText() : null);
            favourite.setOnFocusChangeListener(word);
            quit.setOnFocusChangeListener(word);
            cover.setOnFocusChangeListener((v, focused) ->
                    listener.onHeroFocus(focused ? context.getString(R.string.console_hint_open) : null));
        }

        @Override
        void show(HomeHero hero, String key, boolean animate) {
            HomeModel.GameCard card = hero.games.get(hero.indexOf(key));
            boolean changed = shownKey != null && !shownKey.equals(card.key);
            game = card;
            shownKey = card.key;
            if (changed && !animate) listener.onHeroShown(card);
            ComputerDetails host = hosts.apply(card.hostUuid);
            CoverLoaders loaders = covers.get();
            if (loaders != null) {
                loaders.bind(CoverLoaders.coverHost(host, card.source), CoverLoaders.appOf(card.title, card.appId, card.source), image, imageText);
            }
            cover.setContentDescription(ShelfAdapter.CardHolder.describe(context, card, ShelfAdapter.CardHolder.whereOf(context, card),
                    ShelfAdapter.CardHolder.stateOf(context, card)));
            name(card, false);
            boolean away = OfflineLook.allAway(card.hostUuids, hosts);
            CharSequence state = away ? context.getString(R.string.console_badge_asleep) : ShelfAdapter.CardHolder.stateOf(context, card);
            if (state == null) state = ShelfAdapter.CardHolder.availabilityOf(context, card);
            stateChip.setText(state);
            stateChip.setVisibility(state == null ? View.GONE : View.VISIBLE);
            stateChip.setCompoundDrawablesRelativeWithIntrinsicBounds(!away && card.badge == HomeModel.Badge.RUNNING ? R.drawable.ic_live_dot : 0, 0, 0, 0);
            // Store name lives cleanly inside hero_line ("Steam · Today") so no boxed pill floats above the title.
            storeChip.setVisibility(View.GONE);
            play.setText(HomeHero.playLabel(card));
            if (play.isFocused()) listener.onHeroFocus("");
            favourite.setVisibility(card.notAdded() ? View.GONE : View.VISIBLE);
            favourite.setIconResource(card.favourite ? R.drawable.ic_star_filled : R.drawable.ic_glass_star);
            favourite.setSelected(card.favourite);
            favourite.setContentDescription(context.getString(card.favourite ? R.string.console_favourite_remove : R.string.console_favourite_add));
            if (quit.isFocused()) play.requestFocus();
            quit.setVisibility(View.GONE);
            int lines = rows.getAdapter() == null ? 0 : rows.getAdapter().getItemCount();
            panel.setVisibility(lines > 0 ? View.VISIBLE : View.GONE);
            if (animate && changed) {
                if (rows.hasFocus()) play.requestFocus();
                enter();
            }
        }

        private void enter() {
            if (Motion.reduced(context)) return;
            for (View part : new View[] {cover, title, stateChip}) {
                part.animate().cancel();
                part.setAlpha(0f);
                part.animate().alpha(1f).setDuration(140).start();
            }
        }
    }
}
