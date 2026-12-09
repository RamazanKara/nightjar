package com.limelight.console;

import android.graphics.Bitmap;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.Drawable;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ImageView;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.core.content.ContextCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.StreamProfilePicker;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.AppTheme;
import com.limelight.ui.BackdropView;
import com.limelight.ui.GlassButton;
import com.limelight.ui.HeroStageView;
import com.limelight.ui.Motion;
import com.limelight.ui.TopAppBar;

/**
 * View binding, ambient backdrop, chip line, facts lookup, profile row and quit-on-leave rendering
 * for {@link GameDetailActivity}.
 */
final class GameDetailView {
    private final GameDetailActivity activity;

    private View loading;
    private ImageView cover;
    private TextView coverText;
    private TextView title;
    private TextView status;
    private TextView host;
    /** Genres, themes and time to beat from IGDB; gone without a record or IGDB keys. */
    private TextView factsView;
    private String factsShownFor;
    private TextView note;
    private MaterialButton play;
    private MaterialButton end;
    private MaterialButton streamOptions;
    private MaterialButton favourite;
    private MaterialButton topFavPill;
    private GlassButton backButton;
    private View heroSpacer;
    private HeroStageView heroStage;
    private GameDetailFactsBinder factsBinder;
    private GameInfoModel.Details lastDetails;
    private View profileRow;
    private TextView profileValues;
    private TextView profileLayers;
    private View quitOnLeave;
    private com.google.android.material.materialswitch.MaterialSwitch quitOnLeaveSwitch;
    private TextView quitOnLeaveNote;
    private GameDetailModel quitOnLeaveGame;
    private ComputerDetails quitOnLeaveComputer;
    /** The backdrop, and the chip line with the installed and HDR chips. A layout without them (none today) leaves these null and shows the state chip alone. */
    private BackdropView backdrop;
    private View chips;
    private TextView installed;
    private TextView hdr;
    private TextView store;
    private ComputerDetails shownComputer;

    GameDetailView(GameDetailActivity activity) {
        this.activity = activity;
    }

    void bind(String hostUuid, int appId, String titleExtra, String hostNameExtra,
              Runnable onPlay, Runnable onEnd, Runnable onFavourite) {
        // The page heads itself with the game's title beside the cover; Phone/Handheld show a clean Back pill, TV has no nav bar.
        if (titleExtra != null) activity.setTitle(titleExtra);
        TopAppBar.setUpNavigation(TopAppBar.configure(activity, R.id.detail_toolbar, "", 0),
                View.NO_ID, v -> activity.getOnBackPressedDispatcher().onBackPressed());
        View back = activity.findViewById(R.id.detail_back);
        if (back != null) {
            if (back instanceof GlassButton) {
                backButton = (GlassButton) back;
                backButton.setOverArt();
                boolean padActive = com.limelight.ui.InputSource.last() == com.limelight.ui.InputSource.PAD
                        || com.limelight.ui.StreamMenuHint.hasGamepad();
                updateBackBadge(padActive, 0);
            }
            back.setOnClickListener(v -> {
                v.performHapticFeedback(android.view.HapticFeedbackConstants.VIRTUAL_KEY);
                com.limelight.ui.UiSoundscape.play(v.getContext(), com.limelight.ui.Haptics.Event.BACK);
                activity.getOnBackPressedDispatcher().onBackPressed();
            });
        }
        topFavPill = activity.findViewById(R.id.detail_top_fav_pill);
        if (topFavPill != null) {
            if (topFavPill instanceof GlassButton) ((GlassButton) topFavPill).setOverArt();
            topFavPill.setOnClickListener(v -> onFavourite.run());
        }
        heroSpacer = activity.findViewById(R.id.detail_hero_spacer);
        heroStage = activity.findViewById(R.id.detail_hero_stage);
        factsBinder = new GameDetailFactsBinder(activity);
        if (activity.findViewById(R.id.detail_sheet) != null) {
            ScrollView scroller = activity.findViewById(R.id.detail_scroll);
            View root = activity.findViewById(R.id.detail_root);
            DetailSwipeDismissHelper.attach(activity, scroller, root);
        }
        loading = activity.findViewById(R.id.detail_loading);
        cover = activity.findViewById(R.id.detail_cover);
        coverText = activity.findViewById(R.id.detail_cover_text);
        title = activity.findViewById(R.id.detail_title);
        status = activity.findViewById(R.id.detail_status);
        host = activity.findViewById(R.id.detail_host);
        factsView = new TextView(activity);
        androidx.core.widget.TextViewCompat.setTextAppearance(factsView, R.style.TextAppearance_Nightjar_Supporting);
        factsView.setTextColor(host.getTextColors());
        factsView.setPadding(0, activity.getResources().getDimensionPixelSize(R.dimen.space_xs), 0, 0);
        factsView.setVisibility(View.GONE);
        ViewGroup hostParent = (ViewGroup) host.getParent();
        hostParent.addView(factsView, hostParent.indexOfChild(host) + 1);
        note = activity.findViewById(R.id.detail_note);
        play = activity.findViewById(R.id.detail_play);
        end = activity.findViewById(R.id.detail_end);
        if (end instanceof com.limelight.ui.GlassButton) ((com.limelight.ui.GlassButton) end).setDanger();
        streamOptions = activity.findViewById(R.id.detail_stream_options);
        if (streamOptions != null) {
            streamOptions.setOnClickListener(v -> openStreamOptions());
        }
        favourite = activity.findViewById(R.id.detail_favourite);
        profileRow = activity.findViewById(R.id.detail_profile);
        profileValues = activity.findViewById(R.id.detail_profile_values);
        profileLayers = activity.findViewById(R.id.detail_profile_layers);
        profileRow.setOnClickListener(v -> chooseProfile());
        quitOnLeave = activity.findViewById(R.id.detail_quit_on_leave);
        quitOnLeaveSwitch = activity.findViewById(R.id.detail_quit_on_leave_switch);
        quitOnLeaveNote = activity.findViewById(R.id.detail_quit_on_leave_note);
        quitOnLeave.setOnClickListener(v -> onQuitOnLeave());
        // The controller editor, Settings' Controller section: its settings hold for every game.
        activity.findViewById(R.id.detail_controller).setOnClickListener(v -> com.limelight.preferences.StreamSettings.open(
                activity, com.limelight.preferences.StreamSettings.CONTROLLER_SECTION, null));
        androidx.core.view.ViewCompat.setAccessibilityDelegate(quitOnLeave, new androidx.core.view.AccessibilityDelegateCompat() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View host,
                    androidx.core.view.accessibility.AccessibilityNodeInfoCompat info) {
                super.onInitializeAccessibilityNodeInfo(host, info);
                info.setClassName(android.widget.Switch.class.getName());
                info.setCheckable(true);
                info.setChecked(quitOnLeaveSwitch.isChecked());
            }
        });
        chips = activity.findViewById(R.id.detail_chips);
        installed = activity.findViewById(R.id.detail_installed);
        hdr = activity.findViewById(R.id.detail_hdr);
        store = activity.findViewById(R.id.detail_store);
        backdrop = activity.findViewById(R.id.detail_backdrop);
        if (backdrop != null) setUpAmbience(hostUuid, appId, titleExtra);
        play.setOnClickListener(v -> onPlay.run());
        end.setOnClickListener(v -> onEnd.run());
        favourite.setOnClickListener(v -> onFavourite.run());
        title.setText(titleExtra);
        host.setText(hostNameExtra);
        play.setEnabled(false);
        // The first D-pad press after a touch (or an adb start) lands on Play, not on the back arrow at the top.
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) play.setFocusedByDefault(true);
    }

    boolean hasBackdrop() {
        return backdrop != null;
    }

    void setLoading(boolean visible) {
        loading.setVisibility(visible ? View.VISIBLE : View.GONE);
    }

    /**
     * The page sits on the game's backdrop on every form. Opened from Home, it is the picture Home was showing for the game,
     * shown at once, so the page change keeps the screen's light; otherwise it fades in when the cover is loaded.
     */
    private void setUpAmbience(String hostUuid, int appId, String titleExtra) {
        com.limelight.ui.GlassForm form = com.limelight.ui.GlassForm.of(activity);
        boolean tv = form == com.limelight.ui.GlassForm.TELEVISION;
        int canvas = tv ? AppTheme.tvCanvas(activity)
                : com.google.android.material.color.MaterialColors.getColor(backdrop, R.attr.glassCanvas);
        // Held sideways the page is Home's hero grown to a page: the ambient bakes for the theme and fades as Home's does.
        // That layout is the sideways one whatever the device, so a phone turned on its side bakes as a handheld does.
        // Held upright the page is the sheet: the ambient is a phone Home's, the art at the top where the cover is.
        boolean sideways = activity.getResources().getConfiguration().orientation == android.content.res.Configuration.ORIENTATION_LANDSCAPE;
        if (!tv) HomeChrome.setUpBackdrop(activity, sideways ? com.limelight.ui.GlassForm.HANDHELD : com.limelight.ui.GlassForm.PHONE, backdrop, canvas);
        activity.getWindow().setBackgroundDrawable(new ColorDrawable(canvas));
        ((ViewGroup) activity.findViewById(android.R.id.content)).setClipChildren(false);
        // The system bars' padding sits on the content view as well: the backdrop reaches under the status bar, as Home's does.
        if (!tv) ((ViewGroup) activity.findViewById(android.R.id.content)).setClipToPadding(false);
        // Nothing on the page clips its children, so a focus halo and the sheet's foot can draw past their views. Scrolled,
        // the page would then run over the bar above it: the scrolling part is cut at its own top edge, and only there.
        View scroll = activity.findViewById(R.id.detail_scroll);
        if (scroll != null) {
            int far = activity.getResources().getDisplayMetrics().heightPixels;
            scroll.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) ->
                    v.setClipBounds(new android.graphics.Rect(-far, 0, r - l + far, b - t + far)));
        }
        backdrop.setCanvasColor(canvas);
        backdrop.setDim(AppTheme.isHighContrast(activity) ? 0.85f : 1f);
        backdrop.setOnCovered(() -> activity.getWindow().setBackgroundDrawable(null));
        backdrop.adopt(HomeAmbience.gameKey(hostUuid, appId, titleExtra));
        if (heroStage != null) {
            heroStage.setCanvasColor(canvas);
            heroStage.setHeroShare(tv || sideways ? 0.56f : 0.48f);
            if (tv) heroStage.setInk(ContextCompat.getColor(activity, R.color.nj_color_label));
            if (heroSpacer != null && !tv && !sideways) {
                View root = activity.findViewById(R.id.detail_root);
                if (root != null) {
                    root.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
                        if (b - t != ob - ot) fitPortraitHeroSpacer(b - t, true);
                    });
                }
                fitPortraitHeroSpacer(activity.getResources().getDisplayMetrics().heightPixels, false);
            }
        }
    }

    /** Asks the backdrop and full-bleed sharp hero stage for this game's artwork. */
    void askBackdrop() {
        GameDetailModel m = activity.model;
        if (backdrop == null || activity.covers == null || m == null) return;
        NvApp app = CoverLoaders.appOf(m.title, m.appId, m.source);
        ComputerDetails from = CoverLoaders.coverHost(shownComputer, m.source);
        Bitmap coverArt = activity.covers.peek(from, app);
        backdrop.focus(HomeAmbience.gameKey(activity.hostUuid, activity.appId, activity.titleExtra),
                coverArt, activity.covers.lacksArt(from, app), m.title, false);
        if (heroStage != null) {
            Bitmap heroArt = activity.covers.heroArt().peek(shownComputer, app, m.source);
            if (heroArt != null) {
                heroStage.show(heroArt, false);
            } else {
                if (coverArt != null) heroStage.show(coverArt, false);
                final int expectedAppId = m.appId;
                activity.covers.heroArt().load(shownComputer, app, m.source, ready -> {
                    if (!activity.isFinishing() && !activity.isDestroyed()
                            && activity.model != null && activity.model.appId == expectedAppId && ready != null) {
                        heroStage.show(ready, !Motion.reduced(activity));
                    }
                });
            }
        }
    }

    /**
     * Sizes the portrait unobstructed sharp hero window: ~38-42% of tall viewports (letting the top ~44-46% hero art
     * dissolve seamlessly right behind the mini-cover and title), scaling down cleanly on short 640dp phones or large
     * accessibility font scales so Play stays above the fold without scrolling.
     */
    private void fitPortraitHeroSpacer(int viewportHeightPx, boolean deferLayout) {
        if (heroSpacer == null || viewportHeightPx <= 0) return;
        float density = activity.getResources().getDisplayMetrics().density;
        float fontScale = activity.getResources().getConfiguration().fontScale;
        float heightDp = viewportHeightPx / density;
        // Reserve room for header (~96dp * fontScale) + Play (68dp) + padding (~36dp) so Play stays visible on first screen.
        float neededBelowDp = 128f * Math.max(1f, fontScale) + 124f;
        float targetDp = Math.min(heightDp * 0.40f, Math.max(116f, heightDp - neededBelowDp));
        int px = Math.round(Math.max(96f, targetDp) * density);
        ViewGroup.LayoutParams lp = heroSpacer.getLayoutParams();
        if (lp != null && Math.abs(lp.height - px) > 2) {
            if (deferLayout) {
                heroSpacer.post(() -> {
                    ViewGroup.LayoutParams p = heroSpacer.getLayoutParams();
                    if (p != null && Math.abs(p.height - px) > 2) {
                        p.height = px;
                        heroSpacer.setLayoutParams(p);
                    }
                });
            } else {
                lp.height = px;
                heroSpacer.setLayoutParams(lp);
            }
        }
        if (heroStage != null) {
            float share = Math.max(0.32f, Math.min(0.50f, (px + Math.round(76f * density)) / (float) viewportHeightPx));
            heroStage.setHeroShare(share);
        }
    }

    /** Shows "Back · B" (or vendor back glyph) only when a gamepad is active; clean circular < on touch-only phones. */
    void updateBackBadge(boolean padActive, int padVendor) {
        if (backButton == null) return;
        float density = activity.getResources().getDisplayMetrics().density;
        if (padActive) {
            String glyph = com.limelight.ui.InputSource.PAD.backKey(activity, padVendor);
            if (glyph == null || glyph.isEmpty()) glyph = "B";
            backButton.setText(activity.getString(R.string.sheet_back) + " · " + glyph);
            int padH = Math.round(14f * density);
            backButton.setPaddingRelative(padH, 0, padH, 0);
            backButton.setIconPadding(Math.round(6f * density));
        } else {
            backButton.setText("");
            backButton.setPaddingRelative(0, 0, 0, 0);
            backButton.setIconPadding(0);
        }
        backButton.setContentDescription(activity.getString(R.string.sheet_back));
    }

    /** Updates the back pill when input switches between touch and gamepad. */
    void onInput(com.limelight.ui.InputSource source, int vendor) {
        if (source == null) return;
        com.limelight.ui.InputSource.remember(source);
        updateBackBadge(source == com.limelight.ui.InputSource.PAD, vendor);
    }

    private void openStreamOptions() {
        if (StreamProfilePicker.inUse(activity) != null) {
            chooseProfile();
            return;
        }
        ScrollView scroller = activity.findViewById(R.id.detail_scroll);
        View studio = activity.findViewById(R.id.detail_studio_card);
        if (scroller != null && studio != null) {
            scroller.smoothScrollTo(0, studio.getTop());
        }
    }

    HeroStageView heroStage() {
        return heroStage;
    }

    /** Directly binds an IGDB facts JSON object into the modular detail cards (used by async lookup & tests). */
    void applyFacts(org.json.JSONObject facts) {
        lastDetails = GameInfoModel.details(facts);
        if (factsBinder != null) factsBinder.bind(facts);
        updateEditorialMetaLine(activity.model);
        if (factsView != null) {
            if (factsBinder != null) {
                // Modular cards replace the legacy inline facts text block.
                factsView.setVisibility(View.GONE);
            } else {
                java.util.List<String> lines = GameInfo.describe(activity, facts);
                if (!lines.isEmpty()) {
                    factsView.setText(android.text.TextUtils.join("\n", lines));
                    factsView.setVisibility(View.VISIBLE);
                }
            }
        }
    }

    /** Enriches the compact single-line metadata beside the portrait mini-cover (e.g. 2020 · CD PROJEKT RED · Gaming Rig). */
    private void updateEditorialMetaLine(GameDetailModel m) {
        if (host == null || m == null) return;
        if (activity.findViewById(R.id.detail_header_row) == null) {
            host.setText(m.hostName);
            return;
        }
        java.util.List<String> parts = new java.util.ArrayList<>();
        if (lastDetails != null) {
            if (lastDetails.releaseYear != null && lastDetails.releaseYear > 0) {
                parts.add(String.valueOf(lastDetails.releaseYear));
            }
            if (lastDetails.publisher != null && !lastDetails.publisher.isEmpty()) {
                parts.add(lastDetails.publisher);
            }
        }
        // Only include store name here if no store chip sits directly below, avoiding duplicate "Steam".
        if (parts.isEmpty() && (store == null || store.getVisibility() != View.VISIBLE)) {
            String storeName = m.source == null ? null : Stores.name(m.source.storeSource, m.source.storeName);
            if (storeName != null && !storeName.isEmpty()) parts.add(storeName);
        }
        if (m.hostName != null && !m.hostName.isEmpty()) {
            parts.add(m.hostName);
        }
        host.setText(android.text.TextUtils.join(" · ", parts));
    }

    void render(GameDetailModel m, ComputerDetails computer) {
        title.setText(m.title);
        updateEditorialMetaLine(m);
        activity.setTitle(m.title);
        activity.covers.bind(CoverLoaders.coverHost(computer, m.source), CoverLoaders.appOf(m.title, m.appId, m.source), cover, coverText);
        renderFacts(m);

        CharSequence chip = null;
        if (m.state == GameDetailModel.State.RUNNING) {
            chip = activity.getString(R.string.console_badge_running);
        } else if (m.state == GameDetailModel.State.SUSPENDED) {
            chip = activity.getString(R.string.console_badge_suspended);
        }
        status.setText(chip);
        status.setVisibility(chip == null ? View.GONE : View.VISIBLE);
        if (chips == null) {
            // As on the library cards: a running game's chip leads with the green dot.
            status.setCompoundDrawablesRelativeWithIntrinsicBounds(
                    m.state == GameDetailModel.State.RUNNING ? R.drawable.status_dot_ok : 0, 0, 0, 0);
        }
        if (chips != null) {
            shownComputer = computer;
            renderChips(m, chip != null);
            askBackdrop();
        }

        renderPlay(m);
        if (!m.hostOnline) {
            note.setText(activity.isWakeWaiting() ? activity.getString(R.string.console_wake_waiting, m.hostName)
                    : activity.getString(R.string.library_offline));
            note.setVisibility(View.VISIBLE);
        } else if (m.blockedNote() != 0) {
            // Play is off: say why ("Not installed on Living-room PC").
            note.setText(activity.getString(m.blockedNote(), m.hostName));
            note.setVisibility(View.VISIBLE);
        } else if (m.otherRunningTitle != null) {
            note.setText(activity.getString(R.string.console_detail_replaces, m.otherRunningTitle));
            note.setVisibility(View.VISIBLE);
        } else {
            note.setVisibility(View.GONE);
        }

        switch (m.endAction) {
            case CLOSE_GAME:
            case QUIT:
                end.setText(R.string.applist_menu_quit);
                end.setVisibility(View.VISIBLE);
                if (streamOptions != null) streamOptions.setVisibility(View.GONE);
                break;
            default:
                end.setVisibility(View.GONE);
                if (streamOptions != null) streamOptions.setVisibility(View.VISIBLE);
                break;
        }

        renderFavourite(activity.favouriteCache);

        StreamProfileSummary profile = StreamProfileSummary.of(activity, computer,
                m.source != null ? m.source.appUuid : null, m.appId);
        profileValues.setText(profile.values);
        profileLayers.setText(profile.layersOrMain(activity));
        // The profile is the player's to change here, as in the library's menu; without profiles the row only tells.
        boolean choosable = StreamProfilePicker.inUse(activity) != null;
        profileRow.setClickable(choosable);
        profileRow.setFocusable(choosable);
        renderQuitOnLeave(m, computer);

        if (activity.focusPending && play.isEnabled() && !play.isInTouchMode()) {
            activity.focusPending = false;
            play.requestFocus();
        }
    }

    /** Opens the profile chooser; a choice is the active profile, and the values above follow it. */
    private void chooseProfile() {
        ActionSheet picker = StreamProfilePicker.chooser(activity, activity::rerender);
        if (picker != null) {
            picker.show();
        }
    }

    /** The game's own quit-on-leave switch, under the conditions of the library's long-press menu. */
    private void renderQuitOnLeave(GameDetailModel m, ComputerDetails computer) {
        boolean offered = offersQuitOnLeave(m, computer);
        quitOnLeave.setVisibility(offered ? View.VISIBLE : View.GONE);
        View divider = activity.findViewById(R.id.detail_quit_divider);
        if (divider != null) divider.setVisibility(offered ? View.VISIBLE : View.GONE);
        quitOnLeaveGame = offered ? m : null;
        quitOnLeaveComputer = offered ? computer : null;
        if (!offered) return;
        boolean enabled = com.limelight.preferences.AppQuitOnLeave.isEnabled(activity, activity.hostUuid, m.source.appUuid, m.appId);
        quitOnLeaveSwitch.setChecked(enabled);
        quitOnLeaveNote.setText(enabled ? R.string.library_quit_on_leave_on : R.string.library_quit_on_leave_off);
    }

    /**
     * Only for a game the host has added and this device may start: without the launch permission every Disconnect would
     * ask the PC to quit and fail. It also needs the game's entry in the library, whose UUID is the key the library,
     * AppQuitOnLeave and the stream check on a host that reports one; a page without it would write the id-only key.
     */
    static boolean offersQuitOnLeave(GameDetailModel m, ComputerDetails computer) {
        return computer != null && computer.hasPermission(ComputerDetails.PERMISSION_LAUNCH)
                && m.appId > 0 && m.source != null && m.source.added;
    }

    /** Flips it in place, as the library's menu does; the note and a spoken line say what leaving now does. */
    private void onQuitOnLeave() {
        GameDetailModel m = quitOnLeaveGame;
        if (m == null) return;
        boolean enabled = !quitOnLeaveSwitch.isChecked();
        com.limelight.preferences.AppQuitOnLeave.setEnabled(activity, activity.hostUuid, m.source.appUuid, m.appId, enabled);
        renderQuitOnLeave(m, quitOnLeaveComputer);
        quitOnLeave.announceForAccessibility(quitOnLeaveNote.getText());
    }

    /** The game's facts under the host line, from a record kept on disk or a lookup that runs in the background. */
    private void renderFacts(GameDetailModel m) {
        if (factsView == null || !GameInfo.factsWanted(activity)) return;
        GameInfo.Game game = new GameInfo.Game(m.title, m.source == null ? null : m.source.gameId,
                m.source == null ? null : m.source.storeSource, m.source == null ? null : m.source.storeId);
        String id = game.name + "\n" + game.gameId + "\n" + game.storeSource + "\n" + game.storeId;
        if (id.equals(factsShownFor)) return;
        factsShownFor = id;
        lastDetails = null;
        factsView.setVisibility(View.GONE);
        if (factsBinder != null) factsBinder.clear();
        java.util.function.Consumer<org.json.JSONObject> show = facts -> {
            if (activity.isFinishing() || activity.isDestroyed() || !id.equals(factsShownFor)) return;
            applyFacts(facts);
        };
        GameInfo info = GameInfo.get(activity);
        Thread thread = new Thread(() -> {
            org.json.JSONObject kept = info.cachedFacts(game);
            if (kept != null) activity.runOnUiThread(() -> show.accept(kept));
            else info.facts(game, show);
        }, "game-info-facts");
        thread.setDaemon(true);
        thread.start();
    }

    /** Status chips capped at <= 2: omits redundant Installed whenever Running or Suspended is shown. */
    private void renderChips(GameDetailModel m, boolean hasState) {
        int dot = m.state == GameDetailModel.State.RUNNING ? R.drawable.tv_dot_live : R.drawable.tv_dot_suspended;
        status.setCompoundDrawablesRelativeWithIntrinsicBounds(hasState ? dot : 0, 0, 0, 0);
        int shown = hasState ? 1 : 0;
        Boolean isInstalled = m.source != null ? m.source.installed : null;
        boolean showNotInstalled = Boolean.FALSE.equals(isInstalled) && shown < 2;
        if (showNotInstalled) shown++;
        if (store != null) {
            renderStore(m.source);
            if (store.getVisibility() == View.VISIBLE) {
                if (shown < 2) shown++;
                else store.setVisibility(View.GONE);
            }
        }
        boolean showHdr = m.source != null && m.source.hdrSupported && shown < 2;
        hdr.setVisibility(showHdr ? View.VISIBLE : View.GONE);
        if (showHdr) shown++;
        boolean showInstalled = showNotInstalled || (Boolean.TRUE.equals(isInstalled) && !hasState && shown < 2);
        installed.setText(showNotInstalled ? R.string.console_chip_not_installed : R.string.console_detail_installed);
        installed.setVisibility(showInstalled ? View.VISIBLE : View.GONE);
        if (showInstalled && !showNotInstalled) shown++;
        chips.setVisibility(shown > 0 ? View.VISIBLE : View.GONE);
        chips.setContentDescription(chipsDescription((ViewGroup) chips));
    }

    /** The store chip (TV layout only): the store's glyph, at the chip text's size, beside its name; gone for a game no store owns. */
    private void renderStore(ConsoleSnapshot.Source source) {
        String key = source == null ? null : source.storeSource;
        String name = source == null ? null : Stores.name(key, source.storeName);
        store.setText(name);
        store.setVisibility(name == null ? View.GONE : View.VISIBLE);
        int glyph = Stores.glyph(key);
        Drawable icon = glyph == 0 ? null : ContextCompat.getDrawable(activity, glyph);
        if (icon != null) {
            icon = icon.mutate();
            icon.setTint(store.getCurrentTextColor());
            int size = Math.round(store.getTextSize());
            icon.setBounds(0, 0, size, size);
        }
        store.setCompoundDrawablesRelative(icon, null, null, null);
    }

    /** What a screen reader hears for the chip line, read as one stop: the shown chips' texts, in order. */
    static CharSequence chipsDescription(ViewGroup chips) {
        StringBuilder spoken = new StringBuilder();
        for (int i = 0; i < chips.getChildCount(); i++) {
            View child = chips.getChildAt(i);
            if (child.getVisibility() != View.VISIBLE || !(child instanceof TextView)) continue;
            CharSequence text = ((TextView) child).getText();
            if (text == null || text.length() == 0) continue;
            if (spoken.length() > 0) spoken.append(", ");
            spoken.append(text);
        }
        return spoken.length() == 0 ? null : spoken.toString();
    }

    /** Play, Resume, or for a PC that is away Wake PC and play (Waking PC while the wait lasts); never greyed out then. */
    void renderPlay(GameDetailModel m) {
        boolean waiting = activity.isWakeWaiting();
        if (activity.wakeable(m)) {
            play.setText(waiting ? R.string.wol_waking_pc : R.string.console_wake_and_play);
        } else {
            play.setText(m.resumes() ? R.string.applist_menu_resume : R.string.library_play);
        }
        play.setEnabled(m.canStart() || activity.wakeable(m));
    }

    void renderFavourite(boolean favouriteCache) {
        boolean portraitEditorial = activity.findViewById(R.id.detail_header_row) != null;
        if (portraitEditorial) {
            favourite.setText(R.string.console_favourite_description);
            favourite.setSelected(favouriteCache);
            favourite.setContentDescription(activity.getString(
                    favouriteCache ? R.string.console_favourite_remove : R.string.console_favourite_add));
        } else {
            favourite.setText(favouriteCache ? R.string.console_favourite_remove : R.string.console_favourite_add);
        }
        favourite.setIconResource(favouriteCache ? R.drawable.ic_star_filled : R.drawable.ic_star);
        if (topFavPill != null) {
            topFavPill.setIconResource(favouriteCache ? R.drawable.ic_star_filled : R.drawable.ic_star);
            topFavPill.setContentDescription(activity.getString(
                    favouriteCache ? R.string.console_favourite_remove : R.string.console_favourite_add));
        }
    }
}
