package com.limelight.console;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.ColorMatrix;
import android.graphics.ColorMatrixColorFilter;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ImageView;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.recyclerview.widget.RecyclerView;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.ArtFit;
import com.limelight.ui.FastTravel;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Function;

/**
 * The cards of one Home shelf: games as covers (posters on TV), hosts as wide cards. Every shelf has its own adapter and
 * regular shelves share one {@link Env} and one view pool, so a card scrolled off one shelf serves the next.
 */
final class ShelfAdapter extends RecyclerView.Adapter<ShelfAdapter.CardHolder> {
    static final int COVER_GAME = 0;
    static final int HOST = 1;
    static final int ALL_TILE = 2;
    /** The carousel's large cover, no caption. */
    static final int HERO_COVER = 3;
    /** A line of the hero's Continue panel. */
    static final int ROW_GAME = 4;
    /** Partial-bind payload updating only the active portrait hero overlay without replacing the ViewHolder. */
    static final Object PAYLOAD_ACTIVE_HERO = new Object();

    /** One card of a shelf: a game, a host or a row's "All N" tile, found again across a refresh by its stable key. */
    static final class Item {
        final String key;
        final HomeModel.GameCard game;
        final HomeModel.HostCard host;
        /** The row an "All N" tile opens in All games; null on other cards. */
        final HomeModel.Row all;

        Item(String key, HomeModel.GameCard game, HomeModel.HostCard host) {
            this(key, game, host, null);
        }

        private Item(String key, HomeModel.GameCard game, HomeModel.HostCard host, HomeModel.Row all) {
            this.key = key;
            this.game = game;
            this.host = host;
            this.all = all;
        }

        /** The tile that ends a row with more games than it shows. */
        static Item allOf(HomeModel.Row row) {
            return new Item("all:" + row.key, null, null, row);
        }

        int type() {
            return game != null ? COVER_GAME : host != null ? HOST : ALL_TILE;
        }
    }

    /** What a shelf tells Home when one of its cards takes focus. */
    interface FocusListener {
        void onCardFocus(String shelf, Item item, View card);
    }

    /** What every shelf shares. */
    static final class Env {
        final Context context;
        final Function<String, ComputerDetails> hosts;
        final ConsoleHomeAdapter.Listener listener;
        /** Tells a held D-pad key from a press, so a run across the covers does not queue a focus tween per card. */
        final FastTravel travel = new FastTravel();
        CoverLoaders covers;
        int coverHeightPx;
        /** A game card's width where a grid sets it (All games); 0 keeps a shelf's width. */
        int cardWidthPx;
        FocusListener focus;
        /** The covers that step back while one has focus. */
        final com.limelight.ui.CoverCard.Group coverGroup = new com.limelight.ui.CoverCard.Group();
        /** A game's second line where a shelf says something else than where it is; null keeps that. */
        Function<HomeModel.GameCard, CharSequence> line;
        /** On a handheld covers go without a caption: their art carries the title, as in the app grid. */
        final boolean captions;
        /** Active key in Portrait Home's Recently Played row (reveals inline title + Ruby quick-play button). */
        String activeHeroKey;
        /** Quick-play tap handler on the active Portrait Home hero card. */
        java.util.function.Consumer<HomeModel.GameCard> onQuickPlay;

        Env(Context context, CoverLoaders covers, Function<String, ComputerDetails> hosts, ConsoleHomeAdapter.Listener listener) {
            this.context = context;
            // Edge-to-edge cover cards stay pure art + corner store micro-badge; focused/hovered covers reveal title scrim.
            captions = false;
            this.covers = covers;
            this.hosts = hosts;
            this.listener = listener;
        }
    }

    private final Env env;
    private String shelf = "";
    private List<Item> items = new ArrayList<>();
    private final Map<String, Long> ids = new HashMap<>();
    /** The view type of this shelf's games. */
    private final int gameType;

    ShelfAdapter(Env env) {
        this(env, COVER_GAME);
    }

    ShelfAdapter(Env env, int gameType) {
        this.env = env;
        this.gameType = gameType;
        setHasStableIds(true);
    }

    void setItems(String shelf, List<Item> next) {
        this.shelf = shelf;
        items = next;
        notifyDataSetChanged();
    }

    Item item(int position) {
        return position >= 0 && position < items.size() ? items.get(position) : null;
    }

    int positionOfKey(String key) {
        for (int i = 0; i < items.size(); i++) {
            if (items.get(i).key.equals(key)) return i;
        }
        return -1;
    }

    @Override
    public int getItemCount() {
        return items.size();
    }

    @Override
    public int getItemViewType(int position) {
        Item item = items.get(position);
        return item.game != null ? gameType : item.type();
    }

    @Override
    public long getItemId(int position) {
        String key = items.get(position).key;
        Long id = ids.get(key);
        if (id == null) {
            id = (long) ids.size() + 1;
            ids.put(key, id);
        }
        return id;
    }

    @NonNull
    @Override
    public CardHolder onCreateViewHolder(@NonNull ViewGroup parent, int type) {
        LayoutInflater inflater = LayoutInflater.from(parent.getContext());
        boolean cover = type == COVER_GAME || type == HERO_COVER || type == ROW_GAME;
        int layout = type == COVER_GAME ? R.layout.console_card_cover : type == HERO_COVER ? R.layout.console_card_hero
                : type == ROW_GAME ? R.layout.console_card_row : type == ALL_TILE ? R.layout.console_card_all : R.layout.console_card_host;
        View view = inflater.inflate(layout, parent, false);
        if (type == ROW_GAME) return new CardHolder(env, view, true, false);
        if (type == HERO_COVER) {
            float density = view.getResources().getDisplayMetrics().density;
            ((com.limelight.ui.CoverCard) view).setShadow(18 * density, 8 * density);
        }
        int width = type != HOST && env.cardWidthPx > 0 ? env.cardWidthPx
                : view.getResources().getDimensionPixelSize(type == HOST ? R.dimen.shelf_host_width : R.dimen.shelf_card_width);
        // A card's width includes its inset: a phone card's margin (the TV poster draws its inset as padding) stays
        // inside the width, so cards keep their gap instead of touching (All games on a phone had none).
        RecyclerView.LayoutParams params = view.getLayoutParams() instanceof ViewGroup.MarginLayoutParams
                ? new RecyclerView.LayoutParams((ViewGroup.MarginLayoutParams) view.getLayoutParams())
                : new RecyclerView.LayoutParams(width, ViewGroup.LayoutParams.WRAP_CONTENT);
        params.width = innerWidth(width, params);
        params.height = ViewGroup.LayoutParams.WRAP_CONTENT;
        view.setLayoutParams(params);
        CardHolder holder = new CardHolder(env, view, cover, type == ALL_TILE);
        if (type == COVER_GAME && view instanceof com.limelight.ui.CoverCard) {
            ((com.limelight.ui.CoverCard) view).setLift(() -> liftAt(view, holder.getBindingAdapterPosition()));
        }
        return holder;
    }

    /**
     * Which side a shelf's card keeps still when focus lifts it. Every shelf/grid card lifts symmetrically about its
     * middle so the first and last cards' focus rings never shift across the inter-card gap onto a neighbor (#267).
     */
    int liftAt(View card, int position) {
        return com.limelight.ui.CoverCard.LIFT_MIDDLE;
    }

    @Override
    public void onBindViewHolder(@NonNull CardHolder holder, int position) {
        Item item = items.get(position);
        if (item.game != null) holder.bindGame(shelf, item);
        else if (item.all != null) holder.bindAll(shelf, item);
        else holder.bindHost(shelf, item);
    }

    @Override
    public void onBindViewHolder(@NonNull CardHolder holder, int position, @NonNull List<Object> payloads) {
        if (!payloads.isEmpty() && payloads.contains(PAYLOAD_ACTIVE_HERO)) {
            Item item = items.get(position);
            if (item.game != null) {
                holder.bindHeroActive(item.game);
                return;
            }
        }
        super.onBindViewHolder(holder, position, payloads);
    }

    @Override
    public void onViewRecycled(@NonNull CardHolder holder) {
        holder.clearMark();
        super.onViewRecycled(holder);
    }

    /** A poster in grey: a game the host lists but has not installed. One filter for every such card, set at bind. */
    static final ColorMatrixColorFilter NOT_INSTALLED;

    static {
        ColorMatrix grey = new ColorMatrix();
        grey.setSaturation(0f);
        // A little darker too, so it sits back from the installed games around it.
        ColorMatrix dim = new ColorMatrix();
        dim.setScale(0.72f, 0.72f, 0.72f, 1f);
        grey.postConcat(dim);
        NOT_INSTALLED = new ColorMatrixColorFilter(grey);
    }

    /** The height of a cover: its card's width less the inset on both sides, times 3/2 for a TV poster, 4/3 on a phone. */
    static int coverHeight(Context context, boolean television) {
        return coverHeight(context, television, context.getResources().getDimensionPixelSize(R.dimen.shelf_card_width));
    }

    /** The same for a card of the given width. */
    static int coverHeight(Context context, boolean television, int cardWidthPx) {
        int inset = context.getResources().getDimensionPixelSize(R.dimen.cover_inset);
        int width = cardWidthPx - 2 * inset;
        return Math.max(1, width * 3 / 2);
    }

    /** A card's width without its side margins, so the margins stay inside the slot it was given. */
    static int innerWidth(int slotPx, ViewGroup.LayoutParams params) {
        if (!(params instanceof ViewGroup.MarginLayoutParams)) return slotPx;
        ViewGroup.MarginLayoutParams margins = (ViewGroup.MarginLayoutParams) params;
        return Math.max(0, slotPx - margins.leftMargin - margins.rightMargin);
    }

    static final class CardHolder extends RecyclerView.ViewHolder {
        private final Env env;
        final ImageView image;
        final TextView imageText;
        /** A TV poster has neither: the hero names the focused game. */
        final TextView title;
        final TextView subtitle;
        final TextView badge;
        final View frame;
        final View more;
        final boolean cover;
        final boolean tile;
        /**
         * A TV poster's chips, all at its foot, clear of the title art at its top: the star of a favourite at the end, Not
         * installed or what adding takes at the start. The phone's cover has none of them.
         */
        final ImageView star;
        final ImageView storeBadge;
        final TextView store;
        /** Portrait Home active card inline bottom scrim, title, and circular Ruby quick-play CTA. */
        final View heroScrim;
        final TextView heroTitle;
        final View heroPlay;
        /** An "All N" tile's count, the row's name and the store's glyph. */
        final TextView allCount;
        final TextView allName;
        final ImageView allGlyph;
        /** The host's three dots while the D-pad has marked them; the card keeps focus. */
        private boolean moreMarked;

        CardHolder(Env env, View view, boolean cover) {
            this(env, view, cover, false);
        }

        CardHolder(Env env, View view, boolean cover, boolean tile) {
            super(view);
            this.env = env;
            this.cover = cover;
            this.tile = tile;
            image = view.findViewById(cover ? R.id.console_cover : R.id.console_thumb);
            imageText = view.findViewById(cover ? R.id.console_cover_text : R.id.console_thumb_text);
            frame = view.findViewById(cover ? R.id.console_cover_frame : tile ? R.id.console_all_frame : R.id.console_thumb_frame);
            title = view.findViewById(R.id.console_title);
            subtitle = view.findViewById(R.id.console_subtitle);
            badge = view.findViewById(R.id.console_badge);
            more = view.findViewById(R.id.console_more);
            star = view.findViewById(R.id.console_star);
            storeBadge = view.findViewById(R.id.console_store_badge);
            store = view.findViewById(R.id.console_store);
            heroScrim = view.findViewById(R.id.hero_card_scrim);
            heroTitle = view.findViewById(R.id.hero_card_title);
            heroPlay = view.findViewById(R.id.hero_card_play);
            allCount = view.findViewById(R.id.console_all_count);
            allName = view.findViewById(R.id.console_all_name);
            allGlyph = view.findViewById(R.id.console_all_glyph);
            view.setOnHoverListener((card, event) -> {
                card.setHovered(event.getActionMasked() != android.view.MotionEvent.ACTION_HOVER_EXIT);
                return false;
            });
        }

        /**
         * What a screen reader says for a game card, whether or not the card shows it: the title, the store, Running
         * or Suspended, Not installed or Not added, where it is and the star.
         */
        static String describe(Context context, HomeModel.GameCard card, String where, CharSequence state) {
            StringBuilder description = new StringBuilder(card.title);
            String storeName = card.storeName();
            if (storeName != null) description.append(", ").append(storeName);
            if (state != null) description.append(", ").append(state);
            CharSequence availability = availabilityOf(context, card);
            if (availability != null) description.append(", ").append(availability);
            description.append(", ").append(where);
            if (card.favourite) description.append(", ").append(context.getString(R.string.console_favourite_description));
            return description.toString();
        }

        /** The hero's line over the focused game's title: store · state · not installed · where. */
        static String metaOf(Context context, HomeModel.GameCard card) {
            StringBuilder meta = new StringBuilder();
            String storeName = card.storeName();
            if (storeName != null) meta.append(storeName).append(" · ");
            CharSequence state = stateOf(context, card);
            if (state != null) meta.append(state).append(" · ");
            CharSequence availability = availabilityOf(context, card);
            if (availability != null) meta.append(availability).append(" · ");
            return meta.append(whereOf(context, card)).toString();
        }

        /** Not installed, Not added (the host adds it on request) or Add it on the PC; null for a game that can start. */
        static CharSequence availabilityOf(Context context, HomeModel.GameCard card) {
            if (card.notAdded()) {
                return context.getString(card.addable ? R.string.console_chip_not_added : R.string.console_add_on_pc);
            }
            return card.notInstalled() ? context.getString(R.string.console_chip_not_installed) : null;
        }

        private void setFrameHeight() {
            ViewGroup.LayoutParams card = itemView.getLayoutParams();
            if (env.cardWidthPx > 0 && card != null && card.width != innerWidth(env.cardWidthPx, card)) {
                card.width = innerWidth(env.cardWidthPx, card);
                itemView.setLayoutParams(card);
            }
            if (env.coverHeightPx > 0 && frame != null) {
                ViewGroup.LayoutParams params = frame.getLayoutParams();
                if (params.height != env.coverHeightPx) {
                    params.height = env.coverHeightPx;
                    frame.setLayoutParams(params);
                }
            }
        }

        void bindGame(String shelf, Item item) {
            HomeModel.GameCard card = item.game;
            Context context = env.context;
            if (itemView instanceof com.limelight.ui.CoverCard) {
                com.limelight.ui.CoverCard cover = (com.limelight.ui.CoverCard) itemView;
                cover.setGroup(env.coverGroup);
                cover.setInstant(() -> env.travel.isActive(SystemClock.uptimeMillis()));
                cover.setFocusTitle(card.title);
                cover.reset();
            }
            setFrameHeight();
            image.setImageTintList(null);
            // Set once here, never animated: the art that loads later is drawn through it.
            image.setColorFilter(cover && card.notInstalled() ? NOT_INSTALLED : null);
            // A cover crops to fill its poster, whatever its shape (ArtFit).
            ArtFit.reset(image);
            if (card.appId == 0) {
                // A game not added has no app id, so no cover the host can send: its title on the poster's surface.
                image.setTag(null);
                com.limelight.grid.assets.CachedAppAssetLoader.clearBoundView(image);
                image.setImageDrawable(null);
                imageText.setText(card.title);
                imageText.setVisibility(View.VISIBLE);
            } else if (env.covers != null) {
                env.covers.bind(CoverLoaders.coverHost(env.hosts.apply(card.hostUuid), card.source), CoverLoaders.appOf(card.title, card.appId, card.source), image,
                        imageText);
            }
            String where = whereOf(context, card);
            if (title != null) {
                title.setText(card.title);
                if (itemView instanceof com.limelight.ui.CoverCard) title.setVisibility(env.captions ? View.VISIBLE : View.GONE);
            }
            if (subtitle != null) subtitle.setText(env.line != null ? env.line.apply(card) : where);
            boolean away = OfflineLook.allAway(card.hostUuids, env.hosts);
            // A PC that is away runs nothing now, whatever its last answer said.
            CharSequence state = away ? null : stateOf(context, card);
            badge.setText(state);
            badge.setVisibility(state == null ? View.GONE : View.VISIBLE);
            badge.setActivated(state != null && card.badge == HomeModel.Badge.RUNNING);
            if (star != null) {
                badge.setCompoundDrawablesRelativeWithIntrinsicBounds(
                        state != null && card.badge == HomeModel.Badge.RUNNING ? R.drawable.ic_live_dot : 0, 0, 0, 0);
                star.setVisibility(card.favourite ? View.VISIBLE : View.GONE);
            }
            if (storeBadge != null) {
                String storeKey = card.source == null ? null : card.source.storeSource;
                int glyph = Stores.badgeGlyph(storeKey);
                storeBadge.setImageResource(glyph);
                storeBadge.setBackground(Stores.badgeBackground(context, storeKey));
                storeBadge.setImageTintList(ColorStateList.valueOf(android.graphics.Color.WHITE));
                storeBadge.setVisibility(View.VISIBLE);
            }
            bindHeroActive(card);
            if (store != null) bindStore(context, card);
            itemView.setContentDescription(describe(context, card, where, state));
            OfflineLook.bind(itemView, subtitle, badge, away);
            itemView.setOnClickListener(v -> env.listener.onGame(card));
            itemView.setOnLongClickListener(v -> {
                env.listener.onGameMenu(card);
                return true;
            });
            itemView.setOnFocusChangeListener((v, hasFocus) -> {
                // The card's own focus tween is skipped while a key is held: the new card is focused at once, the old at rest.
                if (env.travel.isActive(SystemClock.uptimeMillis())) {
                    // Focus changes before the card's drawable state does; settle the state it is moving to.
                    v.refreshDrawableState();
                    FastTravel.settle(v);
                }
                if (hasFocus && env.focus != null) env.focus.onCardFocus(shelf, item, v);
            });
            itemView.setOnKeyListener((v, keyCode, event) -> {
                if (event.getAction() == KeyEvent.ACTION_DOWN && movesFocus(keyCode)) {
                    env.travel.onMove(event.getRepeatCount(), SystemClock.uptimeMillis());
                }
                if (keyCode == KeyEvent.KEYCODE_BUTTON_X || keyCode == KeyEvent.KEYCODE_MENU || com.limelight.ui.InputSource.isMoreKey(event)) {
                    // Y, F, X and Menu open the game's options (where it is starred), like a long press (Hold OK) and like a PC's card.
                    if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) env.listener.onGameMenu(card);
                    return true;
                }
                return false;
            });
        }

        /** Updates only the active Portrait Home scrim + Ruby quick-play overlay in place. */
        void bindHeroActive(HomeModel.GameCard card) {
            if (heroScrim == null || card == null) return;
            Context context = env.context;
            boolean active = card.key.equals(env.activeHeroKey);
            heroScrim.setVisibility(active ? View.VISIBLE : View.GONE);
            if (active && heroTitle != null) {
                heroTitle.setText(card.title);
            }
            if (heroPlay != null) {
                heroPlay.setContentDescription(context.getString(HomeHero.playLabel(card)) + ", " + card.title);
                heroPlay.setOnClickListener(active ? v -> {
                    com.limelight.ui.Haptics.feedback(v, com.limelight.ui.Haptics.Event.LAUNCH_START);
                    if (env.onQuickPlay != null) env.onQuickPlay.accept(card);
                } : null);
            }
        }

        /** The poster's foot says Not installed or what adding takes; the hero's line names the store. */
        private void bindStore(Context context, HomeModel.GameCard card) {
            CharSequence label = availabilityOf(context, card);
            store.setText(label);
            store.setVisibility(label == null ? View.GONE : View.VISIBLE);
        }

        /** A row's name, as its heading and its "All N" tile say it. */
        static CharSequence rowTitle(Context context, HomeModel.Row row) {
            switch (row.kind) {
                case STORE:
                case COLLECTION:
                    return row.storeName;
                case NO_COLLECTION:
                    return context.getString(R.string.console_row_no_collection);
                case RECENT:
                    return context.getString(R.string.console_row_recent);
                case UNADDED:
                    return context.getString(R.string.console_row_unadded);
                case GAMES:
                    return context.getString(R.string.console_row_games);
                case INSTALLED:
                    return context.getString(R.string.console_filter_installed);
                case NOT_INSTALLED:
                    return context.getString(R.string.console_chip_not_installed);
                default:
                    return context.getString(HomeModel.FILTER_ALL.equals(row.filter) || HomeModel.LIBRARY_ROW.equals(row.key)
                            ? R.string.console_section_library : R.string.console_row_other);
            }
        }

        /** What a screen reader says for a row's "All N" tile. */
        static String describeAll(Context context, HomeModel.Row row) {
            return context.getResources().getQuantityString(R.plurals.console_all_tile_description, row.total,
                    rowTitle(context, row), row.total);
        }

        void bindAll(String shelf, Item item) {
            HomeModel.Row row = item.all;
            Context context = env.context;
            setFrameHeight();
            allCount.setText(String.format(java.util.Locale.getDefault(), "%d", row.total));
            allName.setText(rowTitle(context, row));
            int glyph = Stores.glyph(row.store);
            if (glyph != 0) allGlyph.setImageResource(glyph);
            allGlyph.setVisibility(glyph != 0 ? View.VISIBLE : View.GONE);
            itemView.setContentDescription(describeAll(context, row));
            itemView.setOnClickListener(v -> env.listener.onAllGames(row.filter));
            itemView.setOnLongClickListener(null);
            itemView.setLongClickable(false);
            itemView.setOnFocusChangeListener((v, hasFocus) -> {
                if (env.travel.isActive(SystemClock.uptimeMillis())) {
                    v.refreshDrawableState();
                    FastTravel.settle(v);
                }
                if (hasFocus && env.focus != null) env.focus.onCardFocus(shelf, item, v);
            });
            itemView.setOnKeyListener((v, keyCode, event) -> {
                if (event.getAction() == KeyEvent.ACTION_DOWN && movesFocus(keyCode)) {
                    env.travel.onMove(event.getRepeatCount(), SystemClock.uptimeMillis());
                }
                return false;
            });
        }

        static String whereOf(Context context, HomeModel.GameCard card) {
            return card.hostCount > 1 ? context.getString(R.string.console_card_on_hosts, card.hostCount)
                    : context.getString(R.string.console_card_on_host, card.hostName);
        }

        static CharSequence stateOf(Context context, HomeModel.GameCard card) {
            if (card.badge == HomeModel.Badge.RUNNING) return context.getString(R.string.console_badge_running);
            if (card.badge == HomeModel.Badge.SUSPENDED) return context.getString(R.string.console_badge_suspended);
            return null;
        }

        private static boolean movesFocus(int keyCode) {
            return keyCode == KeyEvent.KEYCODE_DPAD_LEFT || keyCode == KeyEvent.KEYCODE_DPAD_RIGHT
                    || keyCode == KeyEvent.KEYCODE_DPAD_UP || keyCode == KeyEvent.KEYCODE_DPAD_DOWN;
        }

        void bindHost(String shelf, Item item) {
            HomeModel.HostCard card = item.host;
            Context context = env.context;
            imageText.setVisibility(View.GONE);
            image.setImageResource(R.drawable.ic_computer);
            image.setScaleType(ImageView.ScaleType.CENTER_INSIDE);
            image.setImageTintList(ColorStateList.valueOf(
                    MaterialColors.getColor(image, com.google.android.material.R.attr.colorOnSurfaceVariant)));
            image.setVisibility(View.VISIBLE);
            title.setText(card.name);
            String line = hostLine(context, card);
            subtitle.setText(line);
            badge.setVisibility(View.GONE);
            itemView.setContentDescription(card.name + ", " + line);
            itemView.setAlpha(card.online ? 1f : OfflineLook.DIMMED);
            itemView.setOnClickListener(v -> env.listener.onHost(card));
            itemView.setOnLongClickListener(v -> {
                env.listener.onHostOptions(card);
                return true;
            });
            // A mouse's right button.
            itemView.setOnContextClickListener(v -> {
                env.listener.onHostOptions(card);
                return true;
            });
            // The dots are marked by the D-pad, never a focus stop of their own (a style can make buttons focusable).
            more.setFocusable(false);
            more.setContentDescription(context.getString(R.string.library_more_for, card.name));
            more.setOnClickListener(v -> env.listener.onHostOptions(card));
            markMore(false);
            itemView.setOnFocusChangeListener((v, hasFocus) -> {
                if (!hasFocus) markMore(false);
                else if (env.focus != null) env.focus.onCardFocus(shelf, item, v);
            });
            itemView.setOnKeyListener((v, keyCode, event) -> {
                if (event.getAction() == KeyEvent.ACTION_DOWN && movesFocus(keyCode)) {
                    env.travel.onMove(event.getRepeatCount(), SystemClock.uptimeMillis());
                }
                return onHostKey(card, keyCode, event);
            });
        }

        void clearMark() {
            markMore(false);
        }

        private void markMore(boolean marked) {
            if (moreMarked == marked) {
                if (more != null) more.setHovered(marked);
                return;
            }
            moreMarked = marked;
            if (more != null) more.setHovered(marked);
            if (env.listener != null) env.listener.onHostMoreMark(this, marked ? () -> markMore(false) : null);
        }

        /**
         * Menu, X and Shift+F10 open the options at once. Toward the end of the row with nothing further
         * that way, the D-pad marks the three dots (the card keeps focus, as in the list of PCs); Center
         * opens them, the way back unmarks.
         */
        private boolean onHostKey(HomeModel.HostCard card, int keyCode, KeyEvent event) {
            boolean down = event.getAction() == KeyEvent.ACTION_DOWN;
            if (keyCode == KeyEvent.KEYCODE_MENU || keyCode == KeyEvent.KEYCODE_BUTTON_X || com.limelight.ui.InputSource.isMoreKey(event)
                    || (keyCode == KeyEvent.KEYCODE_F10 && event.isShiftPressed())) {
                markMore(false);
                if (!down && !event.isCanceled()) {
                    env.listener.onHostOptions(card);
                }
                return true;
            }
            if (!event.hasNoModifiers()) {
                return false;
            }
            boolean rtl = itemView.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL;
            int towardMore = rtl ? KeyEvent.KEYCODE_DPAD_LEFT : KeyEvent.KEYCODE_DPAD_RIGHT;
            int towardCard = rtl ? KeyEvent.KEYCODE_DPAD_RIGHT : KeyEvent.KEYCODE_DPAD_LEFT;
            if (!moreMarked) {
                if (keyCode == towardMore && atRowEnd()) {
                    if (down) markMore(true);
                    return true;
                }
                return false;
            }
            if (keyCode == towardMore) {
                // The press that marked the dots, and the ones after it, stay on them.
                return true;
            }
            if (keyCode == towardCard) {
                if (down) markMore(false);
                return true;
            }
            if (keyCode == KeyEvent.KEYCODE_DPAD_CENTER || keyCode == KeyEvent.KEYCODE_ENTER
                    || keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER || keyCode == KeyEvent.KEYCODE_SPACE
                    || keyCode == KeyEvent.KEYCODE_BUTTON_A) {
                if (!down && !event.isCanceled()) {
                    markMore(false);
                    more.performClick();
                }
                return true;
            }
            if (keyCode == KeyEvent.KEYCODE_BACK || keyCode == KeyEvent.KEYCODE_BUTTON_B
                    || keyCode == KeyEvent.KEYCODE_ESCAPE) {
                if (!down && !event.isCanceled()) markMore(false);
                return true;
            }
            markMore(false);
            return false;
        }

        /** True when no card follows this one on its shelf, so the end direction has nowhere else to go. */
        private boolean atRowEnd() {
            int position = getBindingAdapterPosition();
            if (position == RecyclerView.NO_POSITION) {
                return false;
            }
            RecyclerView.Adapter<?> adapter = getBindingAdapter();
            return adapter == null || position >= adapter.getItemCount() - 1;
        }

        static String hostLine(Context context, HomeModel.HostCard card) {
            switch (card.line) {
                case GAMES:
                    return context.getString(R.string.console_host_games, card.gameCount);
                case SAVED_GAMES:
                    return context.getString(R.string.console_host_saved_games, card.gameCount);
                case NO_LIBRARY:
                    return context.getString(R.string.console_host_no_library);
                default:
                    return context.getString(R.string.console_host_offline);
            }
        }
    }
}
