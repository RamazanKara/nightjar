/** SteamOS Quick Access Panel UI for Nightjar. */

import { Component, type ErrorInfo, type ReactNode, useCallback, useEffect, useState } from "react";
import { toaster } from "@decky/api";
import { ButtonItem, Field, PanelSection, PanelSectionRow } from "@decky/ui";
import {
  applyFlatpakUpdate,
  checkFlatpakUpdate,
  getStatus,
  launchHost,
  resumeGame,
  wakeHost,
} from "./backend";
import type {
  FlatpakUpdateCheckResponse,
  HostStatus,
  PluginStatusResponse,
} from "./types";

interface ErrorBoundaryState {
  hasError: boolean;
  message: string;
}

export class PluginErrorBoundary extends Component<
  { children: ReactNode },
  ErrorBoundaryState
> {
  state: ErrorBoundaryState = { hasError: false, message: "" };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { hasError: true, message: error.message || "Unexpected plugin error" };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    console.error("Nightjar Decky panel error:", error, info.componentStack);
  }

  render(): ReactNode {
    if (this.state.hasError) {
      return (
        <PanelSection title="Nightjar">
          <PanelSectionRow>
            <Field
              label="Panel Error"
              description={this.state.message}
              bottomSeparator="none"
            />
          </PanelSectionRow>
        </PanelSection>
      );
    }
    return this.props.children;
  }
}

function hostSummary(host: HostStatus): string {
  if (host.online && host.running_app_id > 0) {
    const label = host.running_app_name ?? `Game #${host.running_app_id}`;
    return `Online • Playing ${label}`;
  }
  if (host.online) {
    return host.address ? `Online • ${host.address}` : "Online";
  }
  return host.address ? `Offline • ${host.address}` : "Offline";
}

function notify(title: string, body: string): void {
  toaster.toast({ title, body });
}

export function NightjarPanel() {
  const [status, setStatus] = useState<PluginStatusResponse | null>(null);
  const [loading, setLoading] = useState<boolean>(true);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [expandedHost, setExpandedHost] = useState<string | null>(null);
  const [updateInfo, setUpdateInfo] = useState<FlatpakUpdateCheckResponse | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);

  const refresh = useCallback(async (quiet = false) => {
    if (!quiet) {
      setLoading(true);
    }
    try {
      const next = await getStatus();
      setStatus(next);
      setErrorText(null);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setErrorText(msg);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh(false);
  }, [refresh]);

  const handleOpenNightjar = async (hostId?: string | null, appRef?: string | null, _label?: string) => {
    const key = `launch:${hostId ?? "home"}:${appRef ?? ""}`;
    setBusyKey(key);
    try {
      const res = await launchHost(hostId ?? null, appRef ?? null);
      if (!res.ok) {
        notify("Nightjar Launch Failed", res.error ?? "Could not start Nightjar Flatpak");
      }
    } catch (err) {
      notify("Nightjar Launch Failed", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyKey(null);
    }
  };

  const handleResume = async (host: HostStatus) => {
    const key = `resume:${host.cli_ref}`;
    setBusyKey(key);
    try {
      const res = await resumeGame(host.cli_ref, host.running_app_ref);
      if (!res.ok) {
        notify("Resume Failed", res.error ?? "Could not resume stream");
      }
    } catch (err) {
      notify("Resume Failed", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyKey(null);
    }
  };

  const handleWake = async (host: HostStatus) => {
    const key = `wake:${host.cli_ref}`;
    setBusyKey(key);
    try {
      const res = await wakeHost(host.cli_ref);
      if (!res.ok) {
        notify("Wake-on-LAN Failed", res.error ?? "No MAC address configured");
      }
    } catch (err) {
      notify("Wake-on-LAN Failed", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyKey(null);
    }
  };

  const handleCheckUpdate = async () => {
    setBusyKey("check-update");
    try {
      const res = await checkFlatpakUpdate();
      setUpdateInfo(res);
      if (!res.checked) {
        notify("Flatpak Update Check", res.error ?? "Update check failed");
      }
      // An available update shows in this panel (the install button); up-to-date needs no toast.
    } catch (err) {
      notify("Flatpak Update Check", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyKey(null);
    }
  };

  const handleApplyUpdate = async () => {
    setBusyKey("apply-update");
    try {
      const res = await applyFlatpakUpdate();
      if (res.ok) {
        setUpdateInfo(null);
        await refresh(true);
      } else {
        notify("Flatpak Update Failed", res.error ?? "Update failed");
      }
    } catch (err) {
      notify("Flatpak Update Failed", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyKey(null);
    }
  };

  const hosts = status?.hosts ?? [];
  const flatpakInstalled = status?.flatpak.installed ?? false;
  const versionLabel = status?.flatpak.version
    ? `v${status.flatpak.version}`
    : flatpakInstalled
      ? "Installed"
      : "Not installed";

  return (
    <>
      <PanelSection title="Paired PCs">
        <PanelSectionRow>
          <ButtonItem
            layout="below"
            disabled={loading || busyKey !== null}
            onClick={() => void refresh(false)}
          >
            {loading ? "Refreshing PCs..." : "Refresh Status"}
          </ButtonItem>
        </PanelSectionRow>

        {errorText && (
          <PanelSectionRow>
            <Field label="Error" description={errorText} bottomSeparator="none" />
          </PanelSectionRow>
        )}

        {!loading && hosts.length === 0 && (
          <PanelSectionRow>
            <Field
              label="No paired PCs found"
              description={
                status?.config_dir
                  ? `Pair a PC in Nightjar first (${status.config_source} config).`
                  : "Launch Nightjar once and pair a PC to populate this panel."
              }
              bottomSeparator="none"
            />
          </PanelSectionRow>
        )}

        {hosts.map((host) => {
          const isExpanded = expandedHost === host.cli_ref;
          const isRunning = host.online && host.running_app_id > 0;
          const quickApps = host.apps.slice(0, 6);

          return (
            <div key={host.unique_id || host.cli_ref}>
              <PanelSectionRow>
                <Field
                  label={host.name}
                  description={hostSummary(host)}
                  bottomSeparator="none"
                />
              </PanelSectionRow>

              {isRunning && (
                <PanelSectionRow>
                  <ButtonItem
                    layout="below"
                    disabled={!flatpakInstalled || busyKey !== null}
                    onClick={() => void handleResume(host)}
                  >
                    {busyKey === `resume:${host.cli_ref}`
                      ? "Resuming..."
                      : `Resume ${host.running_app_name ?? "Running Game"}`}
                  </ButtonItem>
                </PanelSectionRow>
              )}

              {host.online && (
                <PanelSectionRow>
                  <ButtonItem
                    layout="below"
                    disabled={!flatpakInstalled || busyKey !== null}
                    onClick={() => void handleOpenNightjar(host.cli_ref, null, host.name)}
                  >
                    {busyKey === `launch:${host.cli_ref}:` ? "Opening..." : `Open ${host.name}`}
                  </ButtonItem>
                </PanelSectionRow>
              )}

              {!host.online && host.can_wake && (
                <PanelSectionRow>
                  <ButtonItem
                    layout="below"
                    disabled={busyKey !== null}
                    onClick={() => void handleWake(host)}
                  >
                    {busyKey === `wake:${host.cli_ref}` ? "Sending Wake Packet..." : "Wake PC"}
                  </ButtonItem>
                </PanelSectionRow>
              )}

              {host.online && quickApps.length > 0 && (
                <PanelSectionRow>
                  <ButtonItem
                    layout="below"
                    disabled={busyKey !== null}
                    onClick={() => setExpandedHost(isExpanded ? null : host.cli_ref)}
                  >
                    {isExpanded ? "Hide Games" : `Quick Launch (${quickApps.length})`}
                  </ButtonItem>
                </PanelSectionRow>
              )}

              {isExpanded &&
                quickApps.map((app) => {
                  const appRef = app.uuid || app.name;
                  return (
                    <PanelSectionRow key={`${host.cli_ref}:${app.id}`}>
                      <ButtonItem
                        layout="below"
                        disabled={!flatpakInstalled || busyKey !== null}
                        onClick={() => void handleOpenNightjar(host.cli_ref, appRef, app.name)}
                      >
                        {app.running ? `Resume: ${app.name}` : app.name}
                      </ButtonItem>
                    </PanelSectionRow>
                  );
                })}
            </div>
          );
        })}
      </PanelSection>

      <PanelSection title="Nightjar Flatpak">
        <PanelSectionRow>
          <Field
            label="Nightjar"
            description={
              flatpakInstalled
                ? `${versionLabel}${status?.flatpak.installation ? ` (${status.flatpak.installation})` : ""}`
                : status?.flatpak.error ?? "Install Nightjar Flatpak first"
            }
            bottomSeparator="none"
          />
        </PanelSectionRow>

        <PanelSectionRow>
          <ButtonItem
            layout="below"
            disabled={!flatpakInstalled || busyKey !== null}
            onClick={() => void handleOpenNightjar(null, null)}
          >
            {busyKey === "launch:home:" ? "Launching..." : "Open Nightjar"}
          </ButtonItem>
        </PanelSectionRow>

        <PanelSectionRow>
          <ButtonItem
            layout="below"
            disabled={!flatpakInstalled || busyKey !== null}
            onClick={() => void handleCheckUpdate()}
          >
            {busyKey === "check-update" ? "Checking for Updates..." : "Check Flatpak Update"}
          </ButtonItem>
        </PanelSectionRow>

        {updateInfo?.checked && updateInfo.update_available && (
          <PanelSectionRow>
            <ButtonItem
              layout="below"
              disabled={busyKey !== null}
              onClick={() => void handleApplyUpdate()}
            >
              {busyKey === "apply-update"
                ? "Updating Nightjar..."
                : `Install Update (${updateInfo.available_version ?? "latest"})`}
            </ButtonItem>
          </PanelSectionRow>
        )}
      </PanelSection>
    </>
  );
}
