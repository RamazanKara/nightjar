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
import androidx.recyclerview.widget.GridLayoutManager;
import androidx.recyclerview.widget.RecyclerView;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.nativeapi.GameUpdate;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.ArtFit;
import com.limelight.ui.FastTravel;
import com.limelight.ui.GlassForm;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Function;

/**
 * The cards of one Home shelf, of All games and of the search: games as covers with their names, PCs as surfaces. Every shelf has its
 * own adapter and all share one {@link Env} and one view pool, so a card scrolled off one shelf serves the next.
 */
final class ShelfAdapter extends RecyclerView.Adapter<ShelfAdapter.CardHolder> {
    static final int COVER_GAME = 0;
    static final int HOST = 1;

    /** One card of a shelf: a game or a PC, found again across a refresh by its stable key. */
    static final class Item {
        final String key;
        final HomeModel.GameCard game;
        final HomeModel.HostCard host;

        Item(String key, HomeModel.GameCard game, HomeModel.HostCard host) {
            this.key = key;
            this.game = game;
            this.host = host;
        }

        int type() {
            return game != null ? COVER_GAME : HOST;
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
        /** Lines for the words under a look's covers: small ones have two. */
        int nameLines = 1;
        /** This many covers at a shelf's start are a pixel wider, so that its columns end where the page ends. */
        int widerCards;
        /** The width of a line that spans the page. */
        int pageWidthPx;
        FocusListener focus;
        /** Hears of a game a pointer rests on, where the stage turns to it. */
        java.util.function.Consumer<HomeModel.GameCard> rest;
        /** Restores Showcase's inline Play overlay when RecyclerView rebinds an already-armed cover. */
        java.util.function.BiConsumer<com.limelight.ui.CoverCard, HomeModel.GameCard> onBindCover;
        /** Covers have their names under them; not on a TV, whose stage names the one the keys are on. */
        final boolean names;
        /** Menu stars a game at once (a phone's grid) instead of opening its options. */
        boolean menuStars;
        /** True for grids of All games / Search / Home grid: Showcase shows poster covers with captions under them here. */
        boolean gridCovers;
        /** The covers have no words at all: the page names the game the player is at, and a mark says which cover that is. */
        boolean bare;
        /** That game's key. */
        String named;

        Env(Context context, CoverLoaders covers, Function<String, ComputerDetails> hosts, ConsoleHomeAdapter.Listener listener) {
            this.context = context;
            names = GlassForm.of(context) != GlassForm.TELEVISION;
            this.covers = covers;
            this.hosts = hosts;
            this.listener = listener;
        }
    }

    private final Env env;
    private String shelf = "";
    private List<Item> items = new ArrayList<>();
    private final Map<String, Long> ids = new HashMap<>();
    /** Some game of this shelf says what it is doing: every card then keeps the line, so the shelf's height holds as it scrolls. */
    private boolean stateLine;

    ShelfAdapter(Env env) {
        this.env = env;
        setHasStableIds(true);
    }

    /** The card at this place, or null outside of the shelf. */
    Item itemAt(int position) {
        return position < 0 || position >= items.size() ? null : items.get(position);
    }

    void setItems(String shelf, List<Item> next) {
        this.shelf = shelf;
        items = next;
        stateLine = false;
        for (Item item : next) {
            if (item.game != null && CardHolder.lineOf(env, item.game) != null) stateLine = true;
        }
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
        return items.get(position).type();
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
        boolean cover = type == COVER_GAME;
        View view = inflater.inflate(cover ? R.layout.console_card_cover : R.layout.console_card_host, parent, false);
        int width = cover && env.cardWidthPx > 0 ? env.cardWidthPx
                : view.getResources().getDimensionPixelSize(cover ? R.dimen.shelf_card_width : R.dimen.shelf_host_width);
        // A card's width includes its side margins, so covers keep their gap in a shelf and in a grid's columns.
        RecyclerView.LayoutParams params = view.getLayoutParams() instanceof ViewGroup.MarginLayoutParams
                ? new RecyclerView.LayoutParams((ViewGroup.MarginLayoutParams) view.getLayoutParams())
                : new RecyclerView.LayoutParams(width, ViewGroup.LayoutParams.WRAP_CONTENT);
        params.width = innerWidth(width, params);
        params.height = ViewGroup.LayoutParams.WRAP_CONTENT;
        view.setLayoutParams(params);
        return new CardHolder(env, view, cover);
    }

    @Override
    public void onBindViewHolder(@NonNull CardHolder holder, int position) {
        Item item = items.get(position);
        holder.wider = position < env.widerCards ? 1 : 0;
        if (item.game != null) holder.bindGame(shelf, item, stateLine);
        else holder.bindHost(shelf, item);
    }

    @Override
    public void onViewRecycled(@NonNull CardHolder holder) {
        holder.releaseTile();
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

    /** The height of a cover: its card's width less the inset on both sides, times 3/2. */
    static int coverHeight(Context context, boolean television) {
        return coverHeight(context, television, context.getResources().getDimensionPixelSize(R.dimen.shelf_card_width));
    }

    /** The same for a card of the given width. */
    static int coverHeight(Context context, boolean television, int cardWidthPx) {
        return coverHeight(context, television, cardWidthPx, false);
    }

    static int coverHeight(Context context, boolean television, int cardWidthPx, boolean gridCovers) {
        int inset = context.getResources().getDimensionPixelSize(R.dimen.cover_inset);
        int width = cardWidthPx - 2 * inset;
        return PluginLibrary.height(context, width, gridCovers);
    }

    /** A card's width without its side margins, so the margins stay inside the slot it was given. */
    static int innerWidth(int slotPx, ViewGroup.LayoutParams params) {
        if (!(params instanceof ViewGroup.MarginLayoutParams)) return slotPx;
        ViewGroup.MarginLayoutParams margins = (ViewGroup.MarginLayoutParams) params;
        return Math.max(0, slotPx - margins.leftMargin - margins.rightMargin);
    }

    /**
     * A row that comes in needs its cards before the row that leaves gives its own back. RecyclerView keeps five of a kind, so a grid
     * with more columns made the others anew in every row it scrolled.
     */
    static void keepRows(RecyclerView grid, int cardType, int columns) {
        grid.getRecycledViewPool().setMaxRecycledViews(cardType, Math.max(5, 3 * columns));
    }

    /** From this font size a cover's name has two lines. */
    private static final float LARGE_TYPE = 1.5f;

    static boolean largeType(Context context) {
        return context.getResources().getConfiguration().fontScale >= LARGE_TYPE;
    }

    static final class CardHolder extends RecyclerView.ViewHolder {
        private final Env env;
        final ImageView image;
        final TextView imageText;
        final TextView title;
        final TextView subtitle;
        /** What the game is doing, or that it is not installed: a word, with a dot where it is a state. */
        final TextView badge;
        final View frame;
        final View more;
        final boolean cover;
        /** The host's three dots while the D-pad has marked them; the card keeps focus. */
        private boolean moreMarked;

        private final boolean nameOver, banner, plugin, showcaseGrid;
        private BannerTile tile;
        private int wider;

        void releaseTile() {
            if (tile != null) tile.cancel();
            tile = null;
        }
        /** A line of a look's table, else null. */
        private final PluginLine line;
        private HomeModel.GameCard game;
        private final Runnable rest = this::rested;

        private void rested() {
            if (env.rest != null && game != null && itemView.isHovered()) env.rest.accept(game);
        }

        CardHolder(Env env, View view, boolean cover) {
            super(view);
            this.env = env;
            this.cover = cover;
            image = view.findViewById(cover ? R.id.console_cover : R.id.console_thumb);
            imageText = view.findViewById(R.id.console_cover_text);
            frame = view.findViewById(R.id.console_cover_frame);
            title = view.findViewById(R.id.console_title);
            subtitle = view.findViewById(R.id.console_subtitle);
            badge = view.findViewById(R.id.console_badge);
            more = view.findViewById(R.id.console_more);
            nameOver = cover && PluginLibrary.decorate(view, frame, title, subtitle, env.gridCovers);
            line = cover ? PluginLine.create(view, frame, title, subtitle, badge) : null;
            com.limelight.ui.PluginContext look = com.limelight.ui.PluginContext.of(view.getContext());
            plugin = look != null;
            showcaseGrid = env.gridCovers && look != null && look.showcase;
            banner = cover && subtitle == null && plugin && !showcaseGrid && ("wide".equals(look.home.optString("covers"))
                    || "square".equals(look.home.optString("covers")));
            if (banner && image instanceof com.limelight.ui.PosterImageView) {
                ((com.limelight.ui.PosterImageView) image).showWhole();
            }
            view.setOnHoverListener((card, event) -> {
                boolean on = event.getActionMasked() != android.view.MotionEvent.ACTION_HOVER_EXIT;
                // A pointer that rests on a game is at it, one on its way across is not.
                if (on != card.isHovered() && env.rest != null) {
                    card.removeCallbacks(rest);
                    if (on) card.postDelayed(rest, HomeAmbience.REST_MS);
                }
                card.setHovered(on);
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

        /**
         * Not installed, Not added (the host adds it on request) or Add it on the PC, or the update a game's store
         * still has to finish; null for a game that can start at once.
         */
        static CharSequence availabilityOf(Context context, HomeModel.GameCard card) {
            if (card.notAdded()) {
                return context.getString(card.addable ? R.string.console_chip_not_added : R.string.console_add_on_pc);
            }
            if (card.notInstalled()) return context.getString(R.string.console_chip_not_installed);
            GameUpdate update = card.update();
            return update == null ? null : update.words(context);
        }

        private void setFrameHeight() {
            ViewGroup.LayoutParams card = itemView.getLayoutParams();
            if (env.cardWidthPx > 0 && card != null && card.width != innerWidth(env.cardWidthPx, card) + wider) {
                card.width = innerWidth(env.cardWidthPx, card) + wider;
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

        /**
         * Large type leaves room for a word or less on one line. A shelf always keeps two for a name, so its height holds as it scrolls;
         * in a grid's row the cards may differ, and what a game is doing stands right under its name.
         */
        private void setLargeLines() {
            boolean grid = env.cardWidthPx > 0;
            title.setMinLines(grid ? 1 : 2);
            // The TV stage already speaks and displays the full name above a cropped banner.
            title.setMaxLines(!env.names && banner ? 1 : 2);
            badge.setMaxLines(grid ? 2 : 1);
        }

        /** Every cover of a look's row has as many lines for its words: a name alone has them all, else the last one says what the game does. */
        private void setNameLines(boolean said, boolean keepLine) {
            int lines = Math.max(env.nameLines, keepLine ? 2 : 1);
            if (said && env.names) lines = 1;
            title.setMinLines(lines);
            title.setMaxLines(lines);
        }

        /** The name as its lines hold it: under a look's covers it ends at a word. */
        private CharSequence fitted(String name) {
            if (!plugin || !cover || subtitle != null || env.cardWidthPx <= 0) return name;
            int width = innerWidth(env.cardWidthPx, itemView.getLayoutParams()) - title.getPaddingLeft() - title.getPaddingRight();
            // A word wider than the cover is not broken over two lines. Its place for the second one stays free.
            if (!com.limelight.ui.NameFit.words(title, name, width)) title.setMaxLines(1);
            return com.limelight.ui.NameFit.of(name, title.getPaint(), width, title.getMaxLines());
        }

        /** The line under a game's name: offline, running, suspended, not installed or not added; null when there is nothing to say. */
        static CharSequence lineOf(Env env, HomeModel.GameCard card) {
            if (OfflineLook.allAway(card.hostUuids, env.hosts)) return env.context.getString(R.string.console_host_offline);
            CharSequence state = stateOf(env.context, card);
            return state != null ? state : availabilityOf(env.context, card);
        }

        void bindGame(String shelf, Item item) {
            bindGame(shelf, item, false);
        }

        void bindGame(String shelf, Item item, boolean keepLine) {
            HomeModel.GameCard card = item.game;
            game = card;
            Context context = env.context;
            // A line of the List layout spans the page and keeps the small cover of its layout.
            if (itemView instanceof com.limelight.ui.CoverCard) {
                ((com.limelight.ui.CoverCard) itemView).reset();
                setFrameHeight();
                if (largeType(context)) setLargeLines();
                else if (plugin && cover && !nameOver && subtitle == null) setNameLines(lineOf(env, card) != null, keepLine);
            }
            image.setImageTintList(null);
            // Set once here, never animated: the art that loads later is drawn through it.
            image.setColorFilter(cover && card.notInstalled() ? NOT_INSTALLED : null);
            // A cover crops to fill its poster, whatever its shape (ArtFit).
            ArtFit.reset(image);
            releaseTile();
            if (card.appId == 0) {
                // A game not added has no app id, so no cover the host can send: its title on the poster's surface.
                image.setTag(null);
                com.limelight.grid.assets.CachedAppAssetLoader.clearBoundView(image);
                image.setImageDrawable(null);
                imageText.setText(card.title);
                imageText.setVisibility(View.VISIBLE);
            } else if (env.covers != null) {
                NvApp app = CoverLoaders.appOf(card.title, card.appId, card.source);
                ComputerDetails pc = env.hosts.apply(card.hostUuid);
                env.covers.bind(env.covers.coverHost(pc, app, card.source), app, image, imageText,
                        env.bare ? itemView.getLayoutParams().width : 0);
                // A small square shows the cover whole, with the name that is printed on it.
                if (banner && !env.bare) tile = BannerTile.bind(env.covers.heroArt(), pc, app, card.source,
                        image, imageText, itemView.getLayoutParams().width, frame.getLayoutParams().height);
            }
            String where = whereOf(context, card);
            title.setText(fitted(card.title));
            // A TV's posters carry their own titles. A square or wide crop of the banner does not, and Showcase's poster grid shows captions under covers.
            title.setVisibility(!env.bare && (env.names || nameOver || banner || showcaseGrid) ? View.VISIBLE : View.GONE);
            if (nameOver && imageText instanceof com.limelight.ui.NoArtTile) {
                ((com.limelight.ui.NoArtTile) imageText).setCaptioned(!env.bare);
            }
            boolean away = OfflineLook.allAway(card.hostUuids, env.hosts);
            // The cached running flag cannot be verified while offline.
            CharSequence state = away ? null : stateOf(context, card);
            CharSequence line = lineOf(env, card);
            badge.setText(line);
            // Under a look's cover the name has the free line.
            boolean keep = keepLine && (!plugin || largeType(context));
            badge.setVisibility(env.bare || nameOver || !env.names || line == null && !keep ? View.GONE : line == null ? View.INVISIBLE : View.VISIBLE);
            if (itemView instanceof com.limelight.ui.CoverCard) {
                ((com.limelight.ui.CoverCard) itemView).setMarks(env.bare && card.key.equals(env.named), env.bare && state != null && card.badge == HomeModel.Badge.RUNNING);
            }
            badge.setActivated(state != null && card.badge == HomeModel.Badge.RUNNING);
            badge.setCompoundDrawablesRelativeWithIntrinsicBounds(away ? R.drawable.dot_off : state == null ? 0
                    : card.badge == HomeModel.Badge.RUNNING ? R.drawable.dot_ok : R.drawable.dot_warn, 0, 0, 0);
            if (plugin && cover && line != null && subtitle == null && env.cardWidthPx > 0) {
                com.limelight.ui.NameFit.squeeze(badge, innerWidth(env.cardWidthPx, itemView.getLayoutParams()));
            }
            itemView.setContentDescription(away ? describe(context, card, where, null) + ", " + context.getString(R.string.console_host_offline)
                    : describe(context, card, where, state));
            if (env.onBindCover != null && itemView instanceof com.limelight.ui.CoverCard) {
                env.onBindCover.accept((com.limelight.ui.CoverCard) itemView, card);
            }
            CoverGlide.mark(itemView, card);
            itemView.setOnClickListener(v -> {
                CoverGlide.pressed(v);
                env.listener.onGamePressed(v, shelf, card, subtitle != null);
            });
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
                if (keyCode == KeyEvent.KEYCODE_MENU && env.menuStars) {
                    if (event.getAction() == KeyEvent.ACTION_UP) env.listener.onGameToggleFavourite(card);
                    return true;
                }
                if (keyCode == KeyEvent.KEYCODE_BUTTON_X || keyCode == KeyEvent.KEYCODE_MENU || com.limelight.ui.InputSource.isMoreKey(event)) {
                    // Y, F, X and Menu open the game's options (where it is starred), like a long press (Hold OK) and like a PC's card.
                    if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) env.listener.onGameMenu(card);
                    return true;
                }
                return false;
            });
        }

        /**
         * A line of the List layout: the game as its card is, its store and when it was last played under its name (the newest any of its
         * PCs says, as Recently played takes it), and its state at the end. A line has its name on a TV too.
         */
        void bindLine(String shelf, Item item) {
            HomeModel.GameCard card = item.game;
            bindGame(shelf, item, false);
            title.setVisibility(View.VISIBLE);
            String said = ConsoleHomeListAdapter.listLine(env.context, card.storeName(), card.lastPlayed, System.currentTimeMillis() / 1000);
            subtitle.setText(said);
            subtitle.setVisibility(subtitle.length() == 0 ? View.GONE : View.VISIBLE);
            badge.setVisibility(badge.length() == 0 ? View.GONE : View.VISIBLE);
            if (line != null) line.bind(card, env.pageWidthPx);
            if (!said.isEmpty()) itemView.setContentDescription(itemView.getContentDescription() + ", " + said);
        }

        /** A row's name, as its heading says it. */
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
            image.setImageTintList(ColorStateList.valueOf(
                    MaterialColors.getColor(image, com.google.android.material.R.attr.colorOnSurfaceVariant)));
            title.setText(card.name);
            String line = hostLine(context, card);
            subtitle.setText(line);
            itemView.setContentDescription(card.name + ", " + line);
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

        /** True when no card follows this one on its shelf or in its row of a grid, so the end direction has nowhere else to go. */
        private boolean atRowEnd() {
            int position = getBindingAdapterPosition();
            RecyclerView.Adapter<?> adapter = getBindingAdapter();
            if (position == RecyclerView.NO_POSITION) return false;
            if (adapter == null || position >= adapter.getItemCount() - 1) return true;
            RecyclerView.LayoutManager layout = itemView.getParent() instanceof RecyclerView ? ((RecyclerView) itemView.getParent()).getLayoutManager() : null;
            if (!(layout instanceof GridLayoutManager)) return false;
            GridLayoutManager grid = (GridLayoutManager) layout;
            int count = grid.getSpanCount();
            return grid.getSpanSizeLookup().getSpanIndex(position, count) + grid.getSpanSizeLookup().getSpanSize(position) >= count;
        }

        static String hostLine(Context context, HomeModel.HostCard card) {
            switch (card.line) {
                case GAMES:
                    return context.getString(R.string.console_host_games, card.gameCount);
                case SAVED_GAMES:
                    return context.getString(card.online ? R.string.console_host_cached_games
                            : R.string.console_host_saved_games, card.gameCount);
                case NO_LIBRARY:
                    return context.getString(R.string.console_host_no_library);
                default:
                    return context.getString(R.string.console_host_offline);
            }
        }
    }
}
