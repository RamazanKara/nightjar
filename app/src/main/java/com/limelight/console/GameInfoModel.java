package com.limelight.console;

import androidx.annotation.VisibleForTesting;

import com.limelight.nvstream.jni.NightjarJni;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.function.LongSupplier;

/**
 * Artwork and game facts, the same lookup desktop Nightjar runs: nightjar-policy's game_info (protocol/policy), reached
 * through libnightjar_core (protocol/android/src/game_info.rs). The library only plans the requests; this class carries
 * them over a {@link Transport} and keeps nothing. Every call is one JSON request in, one answer out.
 */
public final class GameInfoModel {
    private GameInfoModel() { }

    /** What came back from one HTTPS request: status 0 when no answer came. */
    public static final class Reply {
        public final int status;
        public final String body;
        /** The Retry-After header in seconds, or null. */
        public final Long retryAfter;

        public Reply(int status, String body, Long retryAfter) {
            this.status = status;
            this.body = body;
            this.retryAfter = retryAfter;
        }
    }

    /** Sends one planned request ({@code service, method, url, headers, body}); never throws: no answer is status 0. */
    public interface Transport {
        Reply send(JSONObject request);
    }

    public interface Sleeper {
        void sleep(long millis) throws InterruptedException;
    }

    /** The three keys; a service is on when its key (IGDB: both) is set. */
    public static final class Keys {
        public final String steamgriddb;
        public final String igdbClientId;
        public final String igdbClientSecret;

        public Keys(String steamgriddb, String igdbClientId, String igdbClientSecret) {
            this.steamgriddb = trim(steamgriddb);
            this.igdbClientId = trim(igdbClientId);
            this.igdbClientSecret = trim(igdbClientSecret);
        }

        private static String trim(String s) {
            return s == null ? "" : s.trim();
        }

        public boolean art() {
            return !steamgriddb.isEmpty();
        }

        public boolean info() {
            return !igdbClientId.isEmpty() && !igdbClientSecret.isEmpty();
        }

        public boolean any() {
            return art() || info();
        }

        /** The keys of the services that are both set and wanted; the others blank, so a record that skipped them stays fresh. */
        public JSONObject json(boolean wantArt, boolean wantInfo) {
            try {
                return new JSONObject()
                        .put("steamgriddb", wantArt ? steamgriddb : "")
                        .put("igdb_client_id", wantInfo ? igdbClientId : "")
                        .put("igdb_client_secret", wantInfo ? igdbClientSecret : "");
            } catch (JSONException e) {
                throw new IllegalStateException(e);
            }
        }

        String[] secrets() {
            return new String[] {steamgriddb, igdbClientId, igdbClientSecret};
        }
    }

    @VisibleForTesting
    static JSONObject parseAnswer(String raw) throws JSONException {
        if (raw == null) throw new JSONException("game info call failed: null");
        JSONObject answer = new JSONObject(raw);
        JSONObject ok = answer.optJSONObject("ok");
        if (ok == null) throw new JSONException("game info call failed: " + answer.optString("error"));
        return ok;
    }

    /** The {@code ok} object of one call; throws when the library cannot answer. */
    static JSONObject ask(JSONObject request) throws JSONException {
        return parseAnswer(NightjarJni.gameInfoCall(request.toString()));
    }

    /** A game's cleaned name and key. */
    public static final class Cleaned {
        public final String clean;
        public final String key;
        /** The Steam app id, or null. */
        public final Long steam;
        /** False for an entry of the PC that is no game, such as its desktop: never looked up by itself. */
        public final boolean game;

        Cleaned(String clean, String key, Long steam, boolean game) {
            this.clean = clean;
            this.key = key;
            this.steam = steam;
            this.game = game;
        }
    }

    /** {@code storeSource} and {@code storeId} are the library's store entry; a "steam" one gives the Steam app id. */
    static Cleaned clean(String name, String gameId, String storeSource, String storeId) throws JSONException {
        JSONObject request = new JSONObject().put("op", "clean").put("name", name)
                .put("game_id", gameId == null ? JSONObject.NULL : gameId);
        if (storeSource != null && storeId != null) {
            request.put("store", new JSONObject().put("source", storeSource).put("id", storeId));
        }
        JSONObject ok = ask(request);
        return new Cleaned(ok.getString("clean"), ok.getString("key"), ok.isNull("steam") ? null : ok.getLong("steam"),
                ok.getBoolean("game"));
    }

    /** The pictures a PC brings itself (its grey box, its desktop, Steam's mark): their SHA-256 by their length in bytes. */
    public static Map<Long, Set<String>> builtInPictures() {
        try {
            JSONArray pictures = ask(new JSONObject().put("op", "built_in")).getJSONArray("pictures");
            Map<Long, Set<String>> byLength = new HashMap<>();
            for (int i = 0; i < pictures.length(); i++) {
                JSONObject picture = pictures.getJSONObject(i);
                Set<String> digests = byLength.get(picture.getLong("bytes"));
                if (digests == null) byLength.put(picture.getLong("bytes"), digests = new HashSet<>());
                digests.add(picture.getString("sha256"));
            }
            return byLength;
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    static boolean fresh(JSONObject record, long nowSecs, Keys keys, boolean wantArt, boolean wantInfo) throws JSONException {
        return ask(new JSONObject().put("op", "fresh").put("record", record).put("now_secs", nowSecs)
                .put("keys", keys.json(wantArt, wantInfo))).getBoolean("fresh");
    }

    /** The new record with what the older one held that the new lookup did not ask for or could not repeat. */
    static JSONObject merge(JSONObject record, JSONObject older) throws JSONException {
        return ask(new JSONObject().put("op", "merge").put("record", record)
                .put("older", older == null ? JSONObject.NULL : older)).getJSONObject("record");
    }

    /** Steam's facts and IGDB's as one: the source asked last comes first, the other fills its gaps. Either may be null. */
    static JSONObject shown(JSONObject steam, JSONObject igdb) throws JSONException {
        if (steam == null || igdb == null) return steam != null ? steam : igdb;
        JSONObject facts = ask(new JSONObject().put("op", "shown").put("steam", steam).put("igdb", igdb)).optJSONObject("facts");
        if (facts != null && facts.has("steam_id")) facts.put("nightjar_source", "steam");
        return facts;
    }

    /** The record's file name and, for a URL, the image's (null without a URL). */
    static String[] files(String key, String url) throws JSONException {
        JSONObject ok = ask(new JSONObject().put("op", "files").put("key", key).put("url", url == null ? JSONObject.NULL : url));
        return new String[] {ok.getString("record"), ok.isNull("image") ? null : ok.getString("image")};
    }

    /** What one lookup ended with. */
    public static final class Finished {
        public final JSONObject record;
        public final JSONObject session;
        public final List<String> log;

        Finished(JSONObject record, JSONObject session, List<String> log) {
            this.record = record;
            this.session = session;
            this.log = log;
        }
    }

    /** No lookup takes this many steps; a library that never finishes cannot hold the worker. */
    private static final int MAX_STEPS = 400;

    /**
     * Runs one lookup to its end: {@code start}, then each planned request through {@code transport}, each wait through
     * {@code sleeper}, until {@code done}. Returns null when the library cannot answer, the thread is interrupted or the
     * steps run out.
     */
    static Finished lookup(Transport transport, Sleeper sleeper, LongSupplier wallSecs, LongSupplier nowMs,
                           JSONObject game, Keys keys, boolean cover, boolean facts, JSONObject session) {
        try {
            JSONObject step = ask(new JSONObject().put("op", "start").put("game", game).put("keys", keys.json(true, true))
                    .put("wants", new JSONObject().put("cover", cover).put("hero", cover).put("logo", false).put("facts", facts))
                    .put("session", session == null ? JSONObject.NULL : session)
                    .put("wall_secs", wallSecs.getAsLong()).put("now_ms", nowMs.getAsLong()));
            for (int i = 0; i < MAX_STEPS; i++) {
                JSONObject job = step.getJSONObject("job");
                JSONObject what = step.getJSONObject("step");
                Object reply = JSONObject.NULL;
                if (what.has("done")) {
                    JSONObject done = what.getJSONObject("done");
                    List<String> log = new ArrayList<>();
                    JSONArray lines = done.optJSONArray("log");
                    for (int j = 0; lines != null && j < lines.length(); j++) log.add(lines.getString(j));
                    return new Finished(done.getJSONObject("record"), done.getJSONObject("session"), log);
                } else if (what.has("wait")) {
                    sleeper.sleep(what.getLong("wait"));
                } else if (what.has("send")) {
                    reply = json(transport.send(what.getJSONObject("send")));
                } else {
                    return null;
                }
                step = ask(new JSONObject().put("op", "next").put("job", job).put("reply", reply).put("now_ms", nowMs.getAsLong()));
            }
            return null;
        } catch (JSONException | LinkageError | RuntimeException e) {
            return null;
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return null;
        }
    }

    /** One game's time to beat in hours as text and its length; each null when missing. */
    public static final class TimeToBeat {
        public final String length;
        public final String hastily;
        public final String normally;
        public final String completely;

        TimeToBeat(String length, String hastily, String normally, String completely) {
            this.length = length;
            this.hastily = hastily;
            this.normally = normally;
            this.completely = completely;
        }
    }

    /** Expanded IGDB facts parsed from {@code Call::Facts} JSON for Game Detail modular cards. */
    public static final class Details {
        public final String summary;
        public final Double rating;
        public final Integer ratingCount;
        public final Double aggregatedRating;
        public final Integer aggregatedRatingCount;
        public final Integer releaseYear;
        public final String publisher;
        public final List<String> genres;
        public final List<String> themes;
        public final TimeToBeat timeToBeat;

        Details(String summary, Double rating, Integer ratingCount, Double aggregatedRating,
                Integer aggregatedRatingCount, Integer releaseYear, String publisher,
                List<String> genres, List<String> themes, TimeToBeat timeToBeat) {
            this.summary = summary;
            this.rating = rating;
            this.ratingCount = ratingCount;
            this.aggregatedRating = aggregatedRating;
            this.aggregatedRatingCount = aggregatedRatingCount;
            this.releaseYear = releaseYear;
            this.publisher = publisher;
            this.genres = genres;
            this.themes = themes;
            this.timeToBeat = timeToBeat;
        }

        public boolean hasRatings() {
            return (rating != null && rating > 0) || (aggregatedRating != null && aggregatedRating > 0);
        }

        public boolean hasMetadata() {
            return releaseYear != null || (publisher != null && !publisher.isEmpty())
                    || !genres.isEmpty() || !themes.isEmpty()
                    || (timeToBeat != null && (timeToBeat.hastily != null || timeToBeat.normally != null || timeToBeat.completely != null));
        }

        public boolean isEmpty() {
            return (summary == null || summary.isEmpty()) && !hasRatings() && !hasMetadata();
        }
    }

    static TimeToBeat timeToBeat(JSONObject facts) throws JSONException {
        JSONObject ok = ask(new JSONObject().put("op", "facts").put("facts", facts));
        return readTimeToBeat(ok);
    }

    private static TimeToBeat readTimeToBeat(JSONObject ok) {
        return new TimeToBeat(
                optStringOrNull(ok, "length"),
                optStringOrNull(ok, "hastily"),
                optStringOrNull(ok, "normally"),
                optStringOrNull(ok, "completely"));
    }

    /**
     * Extracts expanded IGDB metadata (synopsis, member & critic ratings, release year, publisher,
     * genres, themes, and formatted time-to-beat) via {@code Call::Facts} with safe JSON fallback.
     */
    public static Details details(JSONObject facts) {
        if (facts == null) return null;
        JSONObject ok = null;
        try {
            ok = ask(new JSONObject().put("op", "facts").put("facts", facts));
        } catch (JSONException | LinkageError | RuntimeException ignored) {
            // Fall back to reading raw facts fields directly when JNI policy is unavailable.
        }
        JSONObject src = ok != null ? ok : facts;
        String summary = optStringOrNull(src, "summary");
        if (summary == null) summary = optStringOrNull(facts, "summary");
        Double rating = optDoubleOrNull(src, "rating");
        if (rating == null) rating = optDoubleOrNull(facts, "rating");
        Integer ratingCount = optIntOrNull(src, "rating_count");
        if (ratingCount == null) ratingCount = optIntOrNull(facts, "rating_count");
        Double aggRating = optDoubleOrNull(src, "aggregated_rating");
        if (aggRating == null) aggRating = optDoubleOrNull(facts, "aggregated_rating");
        Integer aggCount = optIntOrNull(src, "aggregated_rating_count");
        if (aggCount == null) aggCount = optIntOrNull(facts, "aggregated_rating_count");
        Integer year = optIntOrNull(src, "release_year");
        if (year == null) year = optIntOrNull(facts, "release_year");
        String publisher = optStringOrNull(src, "publisher");
        if (publisher == null) publisher = optStringOrNull(facts, "publisher");
        TimeToBeat ttb = ok != null ? readTimeToBeat(ok) : new TimeToBeat(null, null, null, null);
        return new Details(summary, rating, ratingCount, aggRating, aggCount, year, publisher,
                stringList(facts, "genres"), stringList(facts, "themes"), ttb);
    }

    private static String optStringOrNull(JSONObject obj, String key) {
        if (obj == null || !obj.has(key) || obj.isNull(key)) return null;
        String value = obj.optString(key, "").trim();
        return value.isEmpty() ? null : value;
    }

    private static Double optDoubleOrNull(JSONObject obj, String key) {
        if (obj == null || !obj.has(key) || obj.isNull(key)) return null;
        double v = obj.optDouble(key, Double.NaN);
        return Double.isNaN(v) || Double.isInfinite(v) ? null : v;
    }

    private static Integer optIntOrNull(JSONObject obj, String key) {
        if (obj == null || !obj.has(key) || obj.isNull(key)) return null;
        return obj.optInt(key);
    }

    private static List<String> stringList(JSONObject obj, String key) {
        List<String> out = new ArrayList<>();
        if (obj == null) return out;
        JSONArray arr = obj.optJSONArray(key);
        for (int i = 0; arr != null && i < arr.length(); i++) {
            String v = arr.optString(i, "").trim();
            if (!v.isEmpty()) out.add(v);
        }
        return out;
    }

    /** One value of a filter chip's list and how many games have it. */
    public static final class Count {
        public final String value;
        public final int count;

        Count(String value, int count) {
            this.value = value;
            this.count = count;
        }
    }

    /** The genres and lengths present in a library, and the places of the games a choice shows. */
    public static final class Library {
        public final List<Count> genres;
        public final List<Count> lengths;
        public final int[] shown;

        Library(List<Count> genres, List<Count> lengths, int[] shown) {
            this.genres = genres;
            this.lengths = lengths;
            this.shown = shown;
        }

        /** True when at least one game has facts: the filter chips show. */
        public boolean any() {
            return !genres.isEmpty() || !lengths.isEmpty();
        }
    }

    /** {@code facts} holds one entry per game, null for a game without facts. */
    static Library library(List<JSONObject> facts, String genre, String length) throws JSONException {
        JSONArray games = new JSONArray();
        for (JSONObject f : facts) games.put(f == null ? JSONObject.NULL : f);
        JSONObject ok = ask(new JSONObject().put("op", "library").put("games", games)
                .put("genre", genre == null ? JSONObject.NULL : genre).put("length", length == null ? JSONObject.NULL : length));
        return readLibrary(ok);
    }

    static Library readLibrary(JSONObject ok) throws JSONException {
        JSONArray shown = ok.getJSONArray("shown");
        int[] at = new int[shown.length()];
        for (int i = 0; i < at.length; i++) at[i] = shown.getInt(i);
        return new Library(counts(ok.getJSONArray("genres")), counts(ok.getJSONArray("lengths")), at);
    }

    private static List<Count> counts(JSONArray array) throws JSONException {
        List<Count> out = new ArrayList<>(array.length());
        for (int i = 0; i < array.length(); i++) {
            JSONObject c = array.getJSONObject(i);
            out.add(new Count(c.getString("value"), c.getInt("count")));
        }
        return out;
    }

    // Choosing a cover at SteamGridDB: nightjar-policy's game_info::choices says what to ask and reads the answers.

    /** Why SteamGridDB shows nothing: no key it accepts, no way to it, or no answer now. */
    public enum Trouble { KEY, OFFLINE, BUSY }

    /** What a question came to: {@link #got}, or the {@link #trouble} in its way. */
    public static final class Answer<T> {
        public final T got;
        public final Trouble trouble;
        /** After trouble, how long a list asks nothing more by itself. */
        public final long waitMs;

        Answer(T got) {
            this(got, null, 0);
        }

        Answer(T got, Trouble trouble, long waitMs) {
            this.got = got;
            this.trouble = trouble;
            this.waitMs = waitMs;
        }
    }

    /** A game to show covers of; the year is null when SteamGridDB has none. */
    public static final class FoundGame {
        public final long id;
        public final String name;
        public final Integer year;

        FoundGame(long id, String name, Integer year) {
            this.id = id;
            this.name = name;
            this.year = year;
        }

        /** Two games of one name are told apart by their year. */
        public String label() {
            return year == null ? name : name + " (" + year + ")";
        }
    }

    /** The games a name found; {@link #first} is the one whose covers show at first, null when there is none. */
    public static final class FoundGames {
        public final List<FoundGame> games;
        public final FoundGame first;

        FoundGames(List<FoundGame> games, FoundGame first) {
            this.games = games;
            this.first = first;
        }
    }

    /** A cover to choose: the picture, a small copy for the list, and who made it (null when not named). */
    public static final class Cover {
        public final long id;
        public final String url;
        public final String thumb;
        public final String author;

        Cover(long id, String url, String thumb, String author) {
            this.id = id;
            this.url = url;
            this.thumb = thumb;
            this.author = author;
        }
    }

    /** One page of a game's covers, and whether another follows. */
    public static final class Covers {
        public final List<Cover> covers;
        public final boolean more;

        Covers(List<Cover> covers, boolean more) {
            this.covers = covers;
            this.more = more;
        }
    }

    /** The games for {@code words}; {@code steam} is the game's Steam number while the words are its own name, else null. */
    static Answer<FoundGames> findGames(Transport transport, Keys keys, String words, Long steam) throws JSONException {
        JSONArray replies = new JSONArray();
        JSONObject request = new JSONObject().put("op", "find_games").put("key", keys.steamgriddb).put("words", words)
                .put("steam", steam == null ? JSONObject.NULL : steam).put("replies", replies);
        JSONObject next = ask(request);
        while (next.has("send")) {
            replies.put(json(transport.send(next.getJSONObject("send"))));
            next = ask(request);
        }
        if (next.has("trouble")) return trouble(next.getJSONObject("trouble"));
        JSONObject got = next.getJSONObject("got");
        JSONArray list = got.getJSONArray("games");
        long firstId = got.optLong("first", -1);
        List<FoundGame> games = new ArrayList<>(list.length());
        FoundGame first = null;
        for (int i = 0; i < list.length(); i++) {
            JSONObject game = list.getJSONObject(i);
            FoundGame found = new FoundGame(game.getLong("id"), game.getString("name"), optIntOrNull(game, "year"));
            games.add(found);
            if (found.id == firstId) first = found;
        }
        return new Answer<>(new FoundGames(games, first));
    }

    /** One page of the covers of a game, the first being 0. */
    static Answer<Covers> findCovers(Transport transport, Keys keys, long game, int page) throws JSONException {
        JSONObject request = new JSONObject().put("op", "find_covers").put("key", keys.steamgriddb).put("game", game).put("page", page);
        JSONObject next = ask(request);
        if (next.has("send")) next = ask(request.put("reply", json(transport.send(next.getJSONObject("send")))));
        if (next.has("trouble")) return trouble(next.getJSONObject("trouble"));
        JSONObject got = next.getJSONObject("got");
        JSONArray list = got.getJSONArray("covers");
        List<Cover> covers = new ArrayList<>(list.length());
        for (int i = 0; i < list.length(); i++) {
            JSONObject cover = list.getJSONObject(i);
            covers.add(new Cover(cover.getLong("id"), cover.getString("url"), cover.getString("thumb"), optStringOrNull(cover, "author")));
        }
        return new Answer<>(new Covers(covers, got.getBoolean("more")));
    }

    private static <T> Answer<T> trouble(JSONObject trouble) throws JSONException {
        String why = trouble.getString("why");
        return new Answer<>(null, "key".equals(why) ? Trouble.KEY : "offline".equals(why) ? Trouble.OFFLINE : Trouble.BUSY,
                trouble.getLong("wait_ms"));
    }

    private static JSONObject json(Reply reply) throws JSONException {
        return new JSONObject().put("status", reply.status).put("body", reply.body == null ? "" : reply.body)
                .put("retry_after", reply.retryAfter == null ? JSONObject.NULL : reply.retryAfter);
    }
}
