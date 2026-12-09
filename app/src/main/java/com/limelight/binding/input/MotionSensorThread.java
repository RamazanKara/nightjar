package com.limelight.binding.input;

import android.hardware.Sensor;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Process;

import com.limelight.LimeLog;

/**
 * The thread a stream's motion sensor events arrive on. A listener registered without a handler is
 * called on the main thread, and a gyroscope and an accelerometer at the rate a host asks for make
 * several hundred calls a second there, between the touch, key and frame callbacks of the stream.
 * One thread serves every sensor of a stream, so the events of a sensor keep their order. It starts
 * with the first listener, since most streams never use a motion sensor, and ends with the stream.
 */
final class MotionSensorThread {
    static final String NAME = "Controller motion";

    private HandlerThread thread;
    private Handler handler;
    private boolean quit;

    /**
     * Registers the listener at the sampling period, to be called on this thread. Logs a warning
     * and retries at {@link SensorManager#SENSOR_DELAY_GAME} if the requested sampling period is
     * rejected by the HAL (nightjar#329). False when both registrations fail, or when the stream
     * has ended and nothing may be registered anymore.
     */
    synchronized boolean register(SensorManager sensors, Sensor sensor, SensorEventListener listener,
                                  int samplingPeriodUs) {
        if (quit) {
            return false;
        }
        if (thread == null) {
            // Motion is input: it runs ahead of background work, as it did on the main thread.
            thread = new HandlerThread(NAME, Process.THREAD_PRIORITY_DISPLAY);
            thread.start();
            handler = new Handler(thread.getLooper());
        }
        if (sensors.registerListener(listener, sensor, samplingPeriodUs, handler)) {
            return true;
        }
        String sensorLabel = sensor != null ? sensor.getName() + " (type=" + sensor.getType() + ")" : "null";
        LimeLog.warning("Sensor registerListener failed for " + sensorLabel
                + " at samplingPeriodUs=" + samplingPeriodUs + "; retrying with SENSOR_DELAY_GAME");
        if (samplingPeriodUs != SensorManager.SENSOR_DELAY_GAME
                && sensors.registerListener(listener, sensor, SensorManager.SENSOR_DELAY_GAME, handler)) {
            return true;
        }
        LimeLog.warning("Sensor registerListener retry with SENSOR_DELAY_GAME also failed for " + sensorLabel);
        return false;
    }

    /** Ends the thread; events it had not delivered yet are dropped. */
    synchronized void quit() {
        quit = true;
        if (thread != null) {
            thread.quit();
            thread = null;
            handler = null;
        }
    }

    /** The handler listeners are called on, or null while no listener was registered. */
    synchronized Handler handler() {
        return handler;
    }
}
