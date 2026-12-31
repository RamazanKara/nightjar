package com.limelight.nvstream.http;

import com.limelight.nvstream.jni.Json;

import java.io.InputStream;
import java.nio.charset.StandardCharsets;

/** Host capabilities for tests, read from serverinfo the way NvHTTP reads them. */
public final class TestHosts {
    private TestHosts() {
    }

    /** A fixture from src/test/resources/protocol. */
    public static String serverInfo(String fixture) {
        try (InputStream input = TestHosts.class.getResourceAsStream("/protocol/" + fixture)) {
            if (input == null) {
                throw new IllegalArgumentException("No fixture " + fixture);
            }
            return new String(input.readAllBytes(), StandardCharsets.UTF_8);
        } catch (java.io.IOException e) {
            throw new IllegalStateException(e);
        }
    }

    public static HostCapabilities caps(String serverInfoXml) {
        try {
            return HostCapabilities.fromServerInfo(serverInfoXml);
        } catch (Exception e) {
            throw new IllegalArgumentException(e);
        }
    }

    public static HostCapabilities fixture(String fixture) {
        return caps(serverInfo(fixture));
    }

    /** A launch with its own stream ID and no foreground game, as projected by http_launch.rs. */
    public static GameQuitTarget separateGame(String target) {
        return GameQuitTarget.read(Json.obj().put("targeted_quit", true).put("game_quit_target", target));
    }

    /** A paired PC that names its running game for Quit: "none" for a device that may not quit it. */
    public static HostCapabilities quitTarget(String target) {
        return caps("<root status_code=\"200\"><RustHostVersion>3.0.0</RustHostVersion>"
                + "<PairStatus>1</PairStatus><GameQuitTarget>" + target + "</GameQuitTarget></root>");
    }

    /** {@link #quitTarget} on a PC that says what it runs is its desktop. */
    public static HostCapabilities desktopTarget(String target) {
        return caps("<root status_code=\"200\"><RustHostVersion>3.0.0</RustHostVersion><PairStatus>1</PairStatus>"
                + "<GameQuitTarget>" + target + "</GameQuitTarget><GameIsDesktop>1</GameIsDesktop></root>");
    }

    /** Paired Rubylight 2.2.21 with every permission and feature. */
    public static HostCapabilities rubylight() {
        return fixture("rubylight-serverinfo.xml");
    }

    /** {@link #rubylight()} with DisplayScaleVersion, so it reads rlDisplayScale. */
    public static HostCapabilities rubylightWithDisplayScale() {
        return caps(serverInfo("rubylight-serverinfo.xml")
                .replace("</root>", "<DisplayScaleVersion>1</DisplayScaleVersion></root>"));
    }

    /** Capabilities, permissions, server commands and encoder bitrate of a fixture, as a stream sees them. */
    public static ComputerDetails details(String fixture) {
        ComputerDetails details = new ComputerDetails();
        try {
            NvHTTP.readClientCapabilities(details, serverInfo(fixture));
        } catch (Exception e) {
            throw new IllegalArgumentException(e);
        }
        details.httpsPort = 47984;
        return details;
    }
}
