package com.limelight.ui;

import android.content.Context;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.atomic.AtomicInteger;

/** Test double for the SoundPool seam in {@link UiSoundscape}. */
final class SoundPoolProbe implements UiSoundscape.Pool {
    static final class Played {
        final int soundId;
        final int streamId;
        final Haptics.Event event;
        final float left, right, rate;
        final long atNs;

        Played(int soundId, int streamId, Haptics.Event event, float left, float right, float rate) {
            this.soundId = soundId;
            this.streamId = streamId;
            this.event = event;
            this.left = left;
            this.right = right;
            this.rate = rate;
            this.atNs = System.nanoTime();
        }
    }

    static final class Volume {
        final float left, right;
        final long atNs;

        Volume(float left, float right) {
            this.left = left;
            this.right = right;
            this.atNs = System.nanoTime();
        }
    }

    static final class Stopped {
        final int streamId;
        final long atNs;

        Stopped(int streamId) {
            this.streamId = streamId;
            this.atNs = System.nanoTime();
        }
    }

    static final class Factory implements UiSoundscape.PoolFactory {
        final List<SoundPoolProbe> created = Collections.synchronizedList(new ArrayList<>());
        volatile boolean autoComplete = true;
        volatile int loadStatus;
        volatile boolean failLoad;
        volatile boolean failPlay;

        @Override
        public SoundPoolProbe create(int maxStreams) {
            SoundPoolProbe probe = new SoundPoolProbe(maxStreams, autoComplete, loadStatus, failLoad, failPlay);
            created.add(probe);
            return probe;
        }

        SoundPoolProbe only() {
            synchronized (created) {
                if (created.size() != 1) {
                    throw new AssertionError("expected one SoundPool, got " + created.size());
                }
                return created.get(0);
            }
        }

        SoundPoolProbe latest() {
            synchronized (created) {
                if (created.isEmpty()) {
                    throw new AssertionError("expected at least one SoundPool");
                }
                return created.get(created.size() - 1);
            }
        }
    }

    final int maxStreams;
    private final Map<Integer, Haptics.Event> eventsByRes = new HashMap<>();
    private final Map<Integer, Integer> resBySample = new HashMap<>();
    private final Map<Integer, Integer> active = new LinkedHashMap<>();
    private final List<Integer> loadedResources = new ArrayList<>();
    private final List<Played> plays = new ArrayList<>();
    private final List<Stopped> stops = new ArrayList<>();
    private final List<Volume>[] volumesByStream = newVolumes();
    private final AtomicInteger nextSample = new AtomicInteger(1);
    private final AtomicInteger nextStream = new AtomicInteger(1);
    private final boolean autoComplete;
    private final int loadStatus;
    private final boolean failLoad;
    private final boolean failPlay;
    private UiSoundscape.LoadListener listener;
    private int releases;
    private int maxActive;
    volatile java.util.function.Consumer<Played> onPlay;

    @SuppressWarnings("unchecked")
    private static List<Volume>[] newVolumes() {
        return new List[64];
    }

    SoundPoolProbe(int maxStreams, boolean autoComplete, int loadStatus, boolean failLoad, boolean failPlay) {
        this.maxStreams = maxStreams;
        this.autoComplete = autoComplete;
        this.loadStatus = loadStatus;
        this.failLoad = failLoad;
        this.failPlay = failPlay;
        eventsByRes.put(com.limelight.R.raw.calm_focus_2, Haptics.Event.FOCUS_TICK);
        eventsByRes.put(com.limelight.R.raw.calm_focus_3, Haptics.Event.FOCUS_TICK);
        eventsByRes.put(com.limelight.R.raw.calm_focus_4, Haptics.Event.FOCUS_TICK);
        for (Haptics.Event event : Haptics.Event.values()) {
            eventsByRes.put(UiSoundscape.resIdFor(event), event);
        }
    }

    @Override
    public int load(Context context, int resId, int priority) {
        if (failLoad) return 0;
        int sampleId = nextSample.getAndIncrement();
        UiSoundscape.LoadListener complete;
        synchronized (this) {
            loadedResources.add(resId);
            resBySample.put(sampleId, resId);
            complete = autoComplete ? listener : null;
            notifyAll();
        }
        if (complete != null) complete.onLoadComplete(sampleId, loadStatus);
        return sampleId;
    }

    @Override
    public void setOnLoadCompleteListener(UiSoundscape.LoadListener listener) {
        synchronized (this) {
            this.listener = listener;
        }
    }

    @Override
    public int play(int soundId, float left, float right, int priority, int loop, float rate) {
        if (failPlay) return 0;
        Played played;
        java.util.function.Consumer<Played> notify;
        synchronized (this) {
            int streamId = nextStream.getAndIncrement();
            Haptics.Event event = eventsByRes.get(resBySample.getOrDefault(soundId, -1));
            played = new Played(soundId, streamId, event, left, right, rate);
            plays.add(played);
            active.put(streamId, soundId);
            maxActive = Math.max(maxActive, active.size());
            notify = onPlay;
            notifyAll();
        }
        if (notify != null) notify.accept(played);
        return played.streamId;
    }

    @Override
    public void setVolume(int streamId, float left, float right) {
        synchronized (this) {
            List<Volume> list = volumesByStream[streamId % volumesByStream.length];
            if (list == null) {
                list = new ArrayList<>();
                volumesByStream[streamId % volumesByStream.length] = list;
            }
            list.add(new Volume(left, right));
            notifyAll();
        }
    }

    @Override
    public void stop(int streamId) {
        synchronized (this) {
            stops.add(new Stopped(streamId));
            active.remove(streamId);
            notifyAll();
        }
    }

    @Override
    public void release() {
        synchronized (this) {
            releases++;
            active.clear();
            notifyAll();
        }
    }

    void completeAllLoads() {
        List<Integer> ids;
        UiSoundscape.LoadListener complete;
        synchronized (this) {
            ids = new ArrayList<>(resBySample.keySet());
            complete = listener;
        }
        if (complete != null) {
            for (int id : ids) complete.onLoadComplete(id, loadStatus);
        }
    }

    synchronized int loadCount() {
        return loadedResources.size();
    }

    synchronized List<Integer> loadedResources() {
        return new ArrayList<>(loadedResources);
    }

    synchronized List<Played> plays() {
        return new ArrayList<>(plays);
    }

    synchronized List<Stopped> stops() {
        return new ArrayList<>(stops);
    }

    synchronized List<Volume> volumesFor(int streamId) {
        List<Volume> list = volumesByStream[streamId % volumesByStream.length];
        return list == null ? new ArrayList<>() : new ArrayList<>(list);
    }

    synchronized int stopCount(int streamId) {
        int count = 0;
        for (Stopped stop : stops) if (stop.streamId == streamId) count++;
        return count;
    }

    synchronized int releases() {
        return releases;
    }

    synchronized List<Integer> activeStreams() {
        return new ArrayList<>(active.keySet());
    }

    synchronized int maxActive() {
        return maxActive;
    }

    synchronized boolean awaitPlays(int count, long timeoutMs) {
        long deadline = System.nanoTime() + timeoutMs * 1_000_000L;
        while (plays.size() < count) {
            long remainingMs = (deadline - System.nanoTime()) / 1_000_000L;
            if (remainingMs <= 0) return false;
            try {
                wait(remainingMs);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return false;
            }
        }
        return true;
    }

    synchronized boolean awaitStops(int count, long timeoutMs) {
        long deadline = System.nanoTime() + timeoutMs * 1_000_000L;
        while (stops.size() < count) {
            long remainingMs = (deadline - System.nanoTime()) / 1_000_000L;
            if (remainingMs <= 0) return false;
            try {
                wait(remainingMs);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return false;
            }
        }
        return true;
    }

    synchronized boolean awaitReleases(int count, long timeoutMs) {
        long deadline = System.nanoTime() + timeoutMs * 1_000_000L;
        while (releases < count) {
            long remainingMs = (deadline - System.nanoTime()) / 1_000_000L;
            if (remainingMs <= 0) return false;
            try {
                wait(remainingMs);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return false;
            }
        }
        return true;
    }
}
