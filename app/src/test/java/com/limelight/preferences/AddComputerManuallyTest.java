package com.limelight.preferences;

import org.junit.Test;

import java.net.InetAddress;

import static org.junit.Assert.*;

public class AddComputerManuallyTest {
    @Test
    public void portErrorsDoNotMisidentifyIpv6OrMalformedHostNames() {
        for (String value : new String[]{"pc.local:0", "127.0.0.1:99999", "my_pc:no", "[::1]:65536",
                "pc.local:", "[::1]:"}) {
            assertNull(value, AddComputerManually.parseHostInput(value));
            assertEquals(value, com.limelight.R.string.add_pc_port_error, AddComputerManually.addressError(value));
        }
        for (String value : new String[]{"invalid host:0", "pc.local/path", "not:a:pc", ":0", "[::1"}) {
            assertEquals(value, com.limelight.R.string.add_pc_address_error, AddComputerManually.addressError(value));
        }
        for (String value : new String[]{"::", "2001:db8::", "pc.local:1", "[::1]:65535"}) {
            assertNotNull(value, AddComputerManually.parseHostInput(value));
        }
    }

    @Test
    public void pastedConsoleUrlsAreCleanedWhileStrictParserStaysStrict() {
        AddComputerManually.HostPort consoleHttps = AddComputerManually.parseEnteredAddress("https://192.168.1.20:47990");
        assertNotNull(consoleHttps);
        assertEquals("192.168.1.20", consoleHttps.host);
        assertEquals(-1, consoleHttps.port);

        AddComputerManually.HostPort slashConsole = AddComputerManually.parseEnteredAddress("homepc:47990/");
        assertNotNull(slashConsole);
        assertEquals("homepc", slashConsole.host);
        assertEquals(-1, slashConsole.port);

        AddComputerManually.HostPort ipv6Console = AddComputerManually.parseEnteredAddress("https://[fe80::1]:47990/devices");
        assertNotNull(ipv6Console);
        assertEquals("[fe80::1]", ipv6Console.host);
        assertEquals(-1, ipv6Console.port);

        AddComputerManually.HostPort moonlightPort = AddComputerManually.parseEnteredAddress("homepc:47989");
        assertNotNull(moonlightPort);
        assertEquals("homepc", moonlightPort.host);
        assertEquals(47989, moonlightPort.port);

        AddComputerManually.HostPort httpMoonlight = AddComputerManually.parseEnteredAddress("http://192.168.1.20:47989/pin");
        assertNotNull(httpMoonlight);
        assertEquals("192.168.1.20", httpMoonlight.host);
        assertEquals(-1, httpMoonlight.port);

        for (String bad : new String[]{
                "https://user@192.168.1.20:47990",
                "user@homepc",
                "ftp://192.168.1.20",
                "ssh://homepc",
                "https://192.168.1.20:99999",
                "https://",
                "pc.local/path",
                "192.168.1.20/24",
                "https://192.168.1.20:47990/my games",
        }) {
            assertNull(bad, AddComputerManually.parseEnteredAddress(bad));
        }
    }

    @Test
    public void hostInputAcceptsNamesAndIpv6ButRejectsIgnoredUrlPartsAndInvalidPorts() {
        for (String value : new String[]{"gaming-pc", "pc.local",
                "192.168.1.10:47989", "[::1]:47989", "::1"}) {
            assertNotNull(value, AddComputerManually.parseRawUserInputToUri(value));
        }
        assertEquals("my_pc", AddComputerManually.parseHostInput("my_pc:47989").host);
        assertEquals(47989, AddComputerManually.parseHostInput("my_pc:47989").port);
        assertEquals("my_pc.local", AddComputerManually.parseHostInput("my_pc.local").host);
        assertEquals(-1, AddComputerManually.parseHostInput("my_pc.local").port);
        assertEquals("gaming_pc", AddComputerManually.parseHostInput("gaming_pc").host);
        assertEquals(-1, AddComputerManually.parseHostInput("gaming_pc").port);
        for (String value : new String[]{"", "bad host", "pc.local:0", "pc.local:65536", "pc.local/path",
                "user@pc.local", "pc.local?port=10", "pc.local#anything", "https://pc.local"}) {
            assertNull(value, AddComputerManually.parseRawUserInputToUri(value));
        }
    }

    @Test
    public void nonByteAlignedSubnetsCompareMostSignificantBitsFirst() throws Exception {
        byte[] local = InetAddress.getByName("172.16.8.10").getAddress();
        assertTrue(AddComputerManually.isInSubnet(InetAddress.getByName("172.31.2.20").getAddress(), local, 12));
        assertFalse(AddComputerManually.isInSubnet(InetAddress.getByName("172.32.8.10").getAddress(), local, 12));
        local = InetAddress.getByName("192.168.1.130").getAddress();
        assertTrue(AddComputerManually.isInSubnet(InetAddress.getByName("192.168.1.200").getAddress(), local, 25));
        assertFalse(AddComputerManually.isInSubnet(InetAddress.getByName("192.168.1.2").getAddress(), local, 25));
    }

    @Test
    public void byteAlignedAndHostRoutesStillMatch() throws Exception {
        byte[] local = InetAddress.getByName("192.168.1.10").getAddress();
        assertTrue(AddComputerManually.isInSubnet(InetAddress.getByName("192.168.1.200").getAddress(), local, 24));
        assertFalse(AddComputerManually.isInSubnet(InetAddress.getByName("192.168.2.10").getAddress(), local, 24));
        assertTrue(AddComputerManually.isInSubnet(local, local, 32));
        assertFalse(AddComputerManually.isInSubnet(InetAddress.getByName("192.168.1.11").getAddress(), local, 32));
    }
}
