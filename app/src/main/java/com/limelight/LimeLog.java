package com.limelight;

import java.util.logging.Logger;

public class LimeLog {
    private static final Logger LOGGER = Logger.getLogger(LimeLog.class.getName());
    private static final com.limelight.utils.RedactedLog REPORT_LOG = new com.limelight.utils.RedactedLog(System::currentTimeMillis);

    public static void info(String msg) {
        REPORT_LOG.add("INFO", msg);
        LOGGER.info(msg);
    }
    
    public static void warning(String msg) {
        REPORT_LOG.add("WARNING", msg);
        LOGGER.warning(msg);
    }
    
    public static void severe(String msg) {
        REPORT_LOG.add("SEVERE", msg);
        LOGGER.severe(msg);
    }

    public static void severe(String msg, Throwable throwable) {
        if (throwable == null) {
            severe(msg);
            return;
        }
        java.io.StringWriter trace = new java.io.StringWriter();
        throwable.printStackTrace(new java.io.PrintWriter(trace));
        // RedactedLog redacts and truncates like every entry; the exception and its first
        // frames survive, and the full stack goes to the platform log.
        REPORT_LOG.add("SEVERE", msg + ": " + trace);
        LOGGER.log(java.util.logging.Level.SEVERE, msg, throwable);
    }

    public static String getRedactedLog() {
        return REPORT_LOG.snapshot();
    }
}
