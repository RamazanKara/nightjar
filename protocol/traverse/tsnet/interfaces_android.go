// SPDX-License-Identifier: GPL-3.0-only
package main

// Android can deny net.Interfaces to app UIDs. Use tsnet's route-based
// interface detection when no Java interface getter is present.
import _ "tailscale.com/feature/androidbin"
