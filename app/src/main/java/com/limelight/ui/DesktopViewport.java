package com.limelight.ui;

/** Free zoom/pan transform across container borders and edges, with a matching inverse for absolute input. */
public final class DesktopViewport {
    public static final float MIN_SCALE = 0.5f;
    public static final float MAX_SCALE = 4.0f;
    private static final float MIN_VISIBLE_FRACTION = 0.2f;

    private float width = 1, height = 1;
    private float containerWidth = 1, containerHeight = 1;
    private float offsetX, offsetY;
    /** What a keyboard or the controls below hide of the container's bottom; only a followed pointer keeps clear of it. */
    private float covered;
    private float scale = 1, x, y;

    public float scale() { return scale; }
    public float x() { return x; }
    public float y() { return y; }
    public boolean isTransformed() { return scale != 1f || x != 0f || y != 0f; }

    public boolean resize(float width, float height) {
        return setBounds(width, height, width, height, 0, 0);
    }

    /** False when they are the same as before. */
    public boolean setBounds(float width, float height, float containerWidth, float containerHeight,
                          float offsetX, float offsetY) {
        if (!(width > 0 && height > 0 && containerWidth > 0 && containerHeight > 0) ||
                !Float.isFinite(width) || !Float.isFinite(height) ||
                !Float.isFinite(containerWidth) || !Float.isFinite(containerHeight) ||
                !Float.isFinite(offsetX) || !Float.isFinite(offsetY)) {
            return false;
        }
        boolean changed = width != this.width || height != this.height || containerWidth != this.containerWidth
                || containerHeight != this.containerHeight || offsetX != this.offsetX || offsetY != this.offsetY;
        x *= width / this.width;
        y *= height / this.height;
        this.width = width;
        this.height = height;
        this.containerWidth = containerWidth;
        this.containerHeight = containerHeight;
        this.offsetX = offsetX;
        this.offsetY = offsetY;
        clamp();
        return changed;
    }

    /** False when it is the same as before. */
    boolean setCovered(float bottom) {
        float next = Math.max(0, Math.min(containerHeight * 0.75f, bottom));
        boolean changed = next != covered;
        covered = next;
        return changed;
    }

    public void reset() { scale = 1; x = y = 0; }

    public void zoom(float factor, float focusX, float focusY) {
        zoom(factor, focusX, focusY, MIN_SCALE, MAX_SCALE);
    }

    public void zoom(float factor, float focusX, float focusY, float minScale, float maxScale) {
        zoomAndPan(factor, focusX, focusY, 0f, 0f, minScale, maxScale);
    }

    /**
     * Atomically scales by {@code factor} around {@code (focusX, focusY)} and shifts that focus point by {@code (dx, dy)},
     * clamping pan once so simultaneous pinch-zoom and two-finger drag never drift against bounds.
     */
    public void zoomAndPan(float factor, float focusX, float focusY, float dx, float dy) {
        zoomAndPan(factor, focusX, focusY, dx, dy, MIN_SCALE, MAX_SCALE);
    }

    public void zoomAndPan(float factor, float focusX, float focusY, float dx, float dy, float minScale, float maxScale) {
        if (!Float.isFinite(factor) || factor <= 0 || !Float.isFinite(focusX) || !Float.isFinite(focusY) ||
                !Float.isFinite(dx) || !Float.isFinite(dy) ||
                !Float.isFinite(minScale) || !Float.isFinite(maxScale) || minScale <= 0 || minScale > maxScale) {
            return;
        }
        float low = Math.max(MIN_SCALE, minScale);
        float high = Math.min(MAX_SCALE, maxScale);
        if (low > high) return;
        float next = Math.max(low, Math.min(high, scale * factor));
        float ratio = next / scale;
        x = (focusX + dx) - (focusX - x) * ratio;
        y = (focusY + dy) - (focusY - y) * ratio;
        scale = next;
        clamp();
    }

    public void pan(float dx, float dy) {
        if (!Float.isFinite(dx) || !Float.isFinite(dy)) return;
        x += dx;
        y += dy;
        clamp();
    }

    /**
     * Where the picture goes so that the point at {@code fraction} of its width is in the middle of the container. The
     * picture stops at its edges, and one narrower than the container keeps its place between the borders.
     */
    float centredX(float fraction) {
        return centred(fraction, width, width * scale, containerWidth, containerWidth, offsetX);
    }

    /** {@link #centredX} for the height, in what {@link #setCovered} leaves free. */
    float centredY(float fraction) {
        return centred(fraction, height, height * scale, containerHeight, containerHeight - covered, offsetY);
    }

    private static float centred(float fraction, float laidOut, float size, float container, float room, float offset) {
        if (size >= room) {
            return Math.max(room - size, Math.min(0, room / 2 - fraction * size)) - offset;
        }
        float free = container - laidOut;
        float share = free > 0 ? Math.max(0, Math.min(1, offset / free)) : 0.5f;
        return share * (room - size) - offset;
    }

    /** False when the picture is there already. */
    boolean place(float x, float y) {
        if (x == this.x && y == this.y) return false;
        this.x = x;
        this.y = y;
        clamp();
        return true;
    }

    /** Where the point at {@code fraction} of the picture's width is now. */
    float shownX(float fraction) { return x + fraction * width * scale; }
    float shownY(float fraction) { return y + fraction * height * scale; }

    public float inputX(float screenX) { return Math.max(0, Math.min(width, (screenX - x) / scale)); }
    public float inputY(float screenY) { return Math.max(0, Math.min(height, (screenY - y) / scale)); }

    private void clamp() {
        float scaledW = width * scale;
        float scaledH = height * scale;
        float keepX = Math.min(scaledW, containerWidth) * MIN_VISIBLE_FRACTION;
        float keepY = Math.min(scaledH, containerHeight) * MIN_VISIBLE_FRACTION;
        float minX = -offsetX + keepX - scaledW;
        float maxX = containerWidth - offsetX - keepX;
        float minY = -offsetY + keepY - scaledH;
        float maxY = containerHeight - offsetY - keepY;
        x = Math.max(minX, Math.min(maxX, x));
        y = Math.max(minY, Math.min(maxY, y));
    }
}
