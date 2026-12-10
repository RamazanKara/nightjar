package com.limelight;

import org.junit.Test;
import static org.junit.Assert.*;

public class LimeLogTest {
    @Test
    public void severeWithThrowableKeepsTheFailureInTheReport() {
        LimeLog.severe("Cert setup failed", new IllegalStateException("boom"));
        String report = LimeLog.getRedactedLog();
        assertTrue(report, report.contains("Cert setup failed"));
        assertTrue(report, report.contains("IllegalStateException"));
        assertTrue(report, report.contains("boom"));
    }

    @Test
    public void severeWithNullThrowableBehavesLikeTheMessageOnlySevere() {
        LimeLog.severe("Plain failure", null);
        assertTrue(LimeLog.getRedactedLog().contains("Plain failure"));
    }
}
