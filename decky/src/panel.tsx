/** The plugin's page in the Quick Access menu. */

import { PanelSection, useQuickAccessVisible } from "@decky/ui";
import { Component, type ErrorInfo, type ReactNode, useCallback, useEffect, useState } from "react";
import {
  checkUpdate,
  getHosts,
  getNightjar,
  installNightjar,
  updateNightjar,
  wakeHost,
} from "./backend";
import { HostPage } from "./games";
import { play } from "./play";
import { SettingsSection } from "./settings";
import { StreamSection, useNightjarState } from "./stream";
import type { Host, NightjarCopy, NightjarState, Refusal } from "./types";
import { Button, Note, tell, useWork, wordsOf } from "./ui";
import { stillWaking, type Waking } from "./wake";

/** A PC that is starting up is asked this often, for this long. */
const WAKE_ASK_MS = 5000;
const WAKE_LIMIT_MS = 120000;

export class PluginErrorBoundary extends Component<{ children: ReactNode }, { problem: string | null }> {
  state = { problem: null };

  static getDerivedStateFromError(error: Error) {
    return { problem: wordsOf(error) };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    console.error("Nightjar panel:", error, info.componentStack);
  }

  render(): ReactNode {
    if (this.state.problem === null) {
      return this.props.children;
    }
    return (
      <PanelSection title="Nightjar">
        <Note label="The panel stopped working">{this.state.problem}</Note>
      </PanelSection>
    );
  }
}

/** A PC's state in words. */
export function stateOf(host: Host, state: NightjarState | null): string {
  if (state?.stream?.host === host.id) {
    return `Streaming ${state.stream.game_name || "to this device"}`;
  }
  switch (host.state) {
    case "playing":
      return `On, playing ${host.running?.name ?? "a game"}`;
    case "on":
      return "On";
    case "unpaired":
      return "Not paired. Open Nightjar to pair it.";
    default:
      return host.can_wake ? "Asleep or off" : "Not reachable";
  }
}

function Hosts(props: { state: NightjarState | null; onOpen: (host: Host) => void }) {
  const [hosts, setHosts] = useState<Host[] | null>(null);
  const [problem, setProblem] = useState<Refusal | null>(null);
  const [waking, setWaking] = useState<Waking | null>(null);
  const { busy, work } = useWork();

  const read = useCallback(async () => {
    const answer = await getHosts();
    setProblem(answer.ok ? null : answer.error);
    if (answer.ok) {
      setHosts(answer.hosts);
    }
    setWaking((now) => stillWaking(now, Date.now(), answer.ok ? answer.hosts : null));
  }, []);
  // Again when a stream starts or ends: its PC's state changed.
  const streaming = props.state?.stream?.host ?? null;
  useEffect(() => void read().catch(() => undefined), [read, streaming]);
  useEffect(() => {
    if (!waking) {
      return;
    }
    const timer = setTimeout(() => void read().catch(() => setWaking(null)), WAKE_ASK_MS);
    const deadline = setTimeout(() => setWaking(null), Math.max(0, waking.until - Date.now()));
    return () => {
      clearTimeout(timer);
      clearTimeout(deadline);
    };
  }, [waking, read]);

  const wake = (host: Host) =>
    void work("wake", async () => {
      const answer = await wakeHost(host.id);
      if (!answer.ok) {
        throw new Error(answer.error.message);
      }
      setWaking({ id: host.id, until: Date.now() + WAKE_LIMIT_MS });
    });

  return (
    <PanelSection title="PCs">
      {problem && <Note label={problem.message} />}
      {!hosts && !problem && <Note label="Looking for your PCs…" />}
      {hosts?.length === 0 && (
        <Note label="No PC yet">Open Nightjar and pair your PC. It shows up here afterwards.</Note>
      )}
      {hosts?.map((host) => {
        const isWaking = waking?.id === host.id;
        const canWake = host.state === "away" && host.can_wake;
        return (
          <Button
            key={host.id}
            label={host.name}
            description={isWaking ? "Waking up…" : stateOf(host, props.state)}
            disabled={busy !== null || isWaking || host.state === "unpaired"}
            onClick={() => (canWake ? wake(host) : props.onOpen(host))}
          >
            {canWake ? "Wake" : "Games"}
          </Button>
        );
      })}
      {hosts && (
        <Button disabled={busy !== null} onClick={() => void work("read", read)}>
          {busy === "read" ? "Refreshing…" : "Refresh"}
        </Button>
      )}
    </PanelSection>
  );
}

function NightjarSection(props: { copy: NightjarCopy | null; onChange: (copy: NightjarCopy | null) => void }) {
  const { copy, onChange } = props;
  const [newer, setNewer] = useState<string | null>(null);
  const { busy, work } = useWork();
  const change = (name: string, run: typeof checkUpdate, done: (newer: string | null) => void) =>
    void work(name, async () => {
      const answer = await run();
      if (!answer.ok) {
        throw new Error(answer.error.message);
      }
      onChange(answer.copy);
      setNewer(answer.newer);
      done(answer.newer);
    });

  if (!copy) {
    return (
      <PanelSection title="Nightjar">
        <Note label="Nightjar is not installed yet">
          The Flatpak updates with your other apps. The first installation can take some minutes.
        </Note>
        <Button
          disabled={busy !== null}
          onClick={() =>
            change("flatpak", () => installNightjar("flatpak"), () => tell("Nightjar", "Installed."))
          }
        >
          {busy === "flatpak" ? "Installing…" : "Install Nightjar"}
        </Button>
        <Button
          disabled={busy !== null}
          onClick={() =>
            change("appimage", () => installNightjar("appimage"), () => tell("Nightjar", "Installed."))
          }
        >
          {busy === "appimage" ? "Installing…" : "Install as AppImage"}
        </Button>
      </PanelSection>
    );
  }
  return (
    <PanelSection title="Nightjar">
      <Button
        label={`Nightjar ${copy.version ?? ""}`.trim()}
        description={copy.kind === "flatpak" ? "Flatpak" : "AppImage"}
        disabled={busy !== null}
        onClick={() => void work("open", () => play(null, null))}
      >
        {busy === "open" ? "Opening…" : "Open Nightjar"}
      </Button>
      {newer ? (
        <Button
          disabled={busy !== null}
          onClick={() => change("update", updateNightjar, () => tell("Nightjar", "Updated."))}
        >
          {busy === "update" ? "Updating…" : `Update to ${newer}`}
        </Button>
      ) : (
        <Button
          disabled={busy !== null}
          onClick={() =>
            change("check", checkUpdate, (found) => found ?? tell("Nightjar", "This is the latest version."))
          }
        >
          {busy === "check" ? "Checking…" : "Check for updates"}
        </Button>
      )}
    </PanelSection>
  );
}

export function NightjarPanel() {
  const visible = useQuickAccessVisible();
  // Undefined until the backend has looked for it.
  const [copy, setCopy] = useState<NightjarCopy | null | undefined>(undefined);
  const [open, setOpen] = useState<Host | null>(null);
  const state = useNightjarState(visible && Boolean(copy));

  useEffect(() => {
    void getNightjar().then(
      (answer) => setCopy(answer.ok ? answer.copy : null),
      () => setCopy(null),
    );
  }, []);

  if (copy === undefined) {
    return (
      <PanelSection title="Nightjar">
        <Note label="Looking for Nightjar…" />
      </PanelSection>
    );
  }
  if (open) {
    return <HostPage host={open} onBack={() => setOpen(null)} />;
  }
  // The version is the key: after an update everything is read again.
  return (
    <>
      {state?.stream && <StreamSection stream={state.stream} />}
      {copy && <Hosts key={`pcs ${copy.version}`} state={state} onOpen={setOpen} />}
      {copy && <SettingsSection key={`settings ${copy.version}`} />}
      <NightjarSection copy={copy} onChange={setCopy} />
    </>
  );
}
