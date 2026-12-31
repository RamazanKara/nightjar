package com.limelight.computers;

import android.app.Application;
import android.content.Context;

import com.limelight.R;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.LimelightCryptoProvider;
import com.limelight.nvstream.http.TestHttpServer;
import com.limelight.nvstream.jni.NightjarHostsJni;
import com.limelight.nvstream.jni.NightjarHttpJni;

import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;

/** What a pairing the PC refused tells the player, from the PC's answer to the sentence. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class PairFailureTextTest {
    private static final String OFF = "Pairing is turned off on this PC. In the Rubylight console, open Devices and "
            + "choose Allow pairing.";

    private final Context context = RuntimeEnvironment.getApplication();

    /** Pairs with a PC that refuses with {@code words}; {@code stranger}: the saved PC has another certificate. */
    private String refused(String words, boolean stranger) throws Exception {
        try (TestHttpServer server = new TestHttpServer(req -> TestHttpServer.Response.xml(200,
                "/serverinfo".equals(req.path)
                        ? "<root status_code=\"200\"><uniqueid>host-1</uniqueid><state>SUNSHINE_SERVER_FREE</state>"
                                + "<PairStatus>0</PairStatus><appversion>7.1.431.-1</appversion></root>"
                        : "<root status_code=\"400\" status_message=\"" + words + "\"><paired>0</paired></root>"))) {
            LimelightCryptoProvider crypto = NativeApiFixtures.crypto();
            byte[] saved = stranger ? TestHttpServer.otherCert().getEncoded() : new byte[0];
            long client = NightjarHttpJni.clientCreate("127.0.0.1", server.httpPort(), server.httpsPort(), "client",
                    crypto.getClientCertificate().getEncoded(), crypto.getClientPrivateKey().getEncoded(), saved, "Phone");
            assertTrue(client > 0);
            JSONObject result;
            try {
                result = new JSONObject(NightjarHostsJni.hostFlowPair(
                        client, 0, null, 0, "0042", "", "", stranger, false));
            } finally {
                NightjarHttpJni.clientDestroy(client);
            }
            assertFalse(result.getBoolean("ok"));
            assertEquals(10, result.getInt("kind"));
            return HostFlowRoutes.pairFailureText(context, result);
        }
    }

    @Test
    public void aReasonThatSaysWhatToDoIsQuotedInsteadOfTheAdvice() throws Exception {
        assertEquals("The PC says: “" + OFF + "”", refused(OFF, false));
    }

    @Test
    public void withoutAReasonTheAdviceStays() throws Exception {
        assertEquals(context.getString(R.string.pair_fail), refused("", false));
    }

    @Test
    public void aPcWithoutTheNewerWayToPairIsToBeUpdated() throws Exception {
        assertEquals(context.getString(R.string.pair_older_way),
                HostFlowRoutes.pairFailureText(context, new JSONObject("{\"ok\":false,\"kind\":11}")));
    }

    @Test
    public void anotherHostsShortTextFollowsTheAdvice() throws Exception {
        assertEquals(context.getString(R.string.pair_fail) + "\n\nThe PC says: “pairing is disabled”",
                refused("pairing is disabled", false));
    }

    @Test
    public void aStrangerAtTheSavedAddressIsNotQuoted() throws Exception {
        assertEquals(context.getString(R.string.pair_fail), refused(OFF, true));
    }
}
