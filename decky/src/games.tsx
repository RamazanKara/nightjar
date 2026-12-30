/** One PC: its running game, and its games by their covers. */

import { Focusable, PanelSection, PanelSectionRow } from "@decky/ui";
import { useCallback, useEffect, useState } from "react";
import { cover } from "./art";
import { getGames, quitGame } from "./backend";
import { dropFromLibrary, gameRef, keepInLibrary, play } from "./play";
import { hasLibraryEntry } from "./steam";
import type { Game, Host } from "./types";
import { Button, Note, tell, useWork } from "./ui";

/** Four rows of covers. */
const FIRST = 12;

/** The running game, favourites, then what was played last; the rest by name. */
export function inOrder(games: Game[]): Game[] {
  const rank = (game: Game) => (game.running ? 2 : 0) + (game.favourite ? 1 : 0);
  return games
    .filter((game) => !game.hidden)
    .sort(
      (a, b) =>
        rank(b) - rank(a) ||
        (b.last_played ?? 0) - (a.last_played ?? 0) ||
        a.name.localeCompare(b.name),
    );
}

function Tile(props: {
  game: Game;
  kept: boolean;
  busy: boolean;
  onPlay: () => void;
  onKeep: () => void;
}) {
  const { game, kept, busy } = props;
  const [picture, setPicture] = useState<string | null>(null);
  useEffect(() => {
    let here = true;
    setPicture(null);
    if (game.cover) {
      void cover(game.cover).then((url) => here && setPicture(url));
    }
    return () => {
      here = false;
    };
  }, [game.cover]);
  const start = () => !busy && props.onPlay();
  return (
    <Focusable
      onActivate={start}
      onClick={start}
      onOKActionDescription={game.running ? "Resume" : "Play"}
      onSecondaryButton={() => !busy && props.onKeep()}
      onSecondaryActionDescription={kept ? "Remove from Steam" : "Add to Steam"}
      style={{
        position: "relative",
        aspectRatio: "2 / 3",
        borderRadius: "4px",
        overflow: "hidden",
        background: "#23262e",
        opacity: busy ? 0.5 : 1,
      }}
    >
      {picture ? (
        <img
          src={picture}
          alt={game.name}
          style={{ width: "100%", height: "100%", objectFit: "cover", display: "block" }}
        />
      ) : (
        <div style={{ padding: "6px", fontSize: "11px", lineHeight: "14px", overflowWrap: "anywhere" }}>
          {game.name}
        </div>
      )}
      {(game.running || kept) && (
        <div
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            bottom: 0,
            padding: "2px 4px",
            fontSize: "10px",
            textAlign: "center",
            background: "rgba(0, 0, 0, 0.75)",
          }}
        >
          {game.running ? "Running" : "In Steam"}
        </div>
      )}
    </Focusable>
  );
}

export function HostPage({ host, onBack }: { host: Host; onBack: () => void }) {
  const [games, setGames] = useState<Game[] | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [all, setAll] = useState(false);
  const { busy, work } = useWork();

  const read = useCallback(
    async (covers: boolean) => {
      const answer = await getGames(host.id, covers);
      if (!answer.ok) {
        setProblem(answer.error.message);
        return;
      }
      setProblem(null);
      setGames(inOrder(answer.games));
      if (!covers && answer.live && answer.games.some((game) => !game.hidden && !game.cover)) {
        await read(true);
      }
    },
    [host.id],
  );
  useEffect(() => void read(false).catch((error) => setProblem(String(error))), [read]);

  const start = (game: Game) =>
    void work(`play:${game.id}`, () => play(host.id, gameRef(game), game.steam_app_id));
  const keep = (game: Game, kept: boolean) =>
    void work(`keep:${game.id}`, async () => {
      if (kept) {
        await dropFromLibrary(host.id, game);
        tell(game.name, "Removed from your Steam library.");
      } else {
        const missing = await keepInLibrary(host.id, game);
        tell(game.name, `Added to your Steam library.${missing ? ` ${missing}` : ""}`);
      }
      await read(false);
    });
  const running = games?.find((game) => game.running);
  const listed = games && (all ? games : games.slice(0, FIRST));

  return (
    <PanelSection title={host.name}>
      <Button onClick={onBack}>Back</Button>
      {running && (
        <>
          <Button
            label={running.name}
            disabled={busy !== null}
            onClick={() => start(running)}
          >
            {busy === `play:${running.id}` ? "Starting…" : "Resume"}
          </Button>
          {running.can_quit !== false && (
            <Button
              disabled={busy !== null}
              onClick={() =>
                void work("quit", async () => {
                  const answer = await quitGame(host.id, running.uuid || String(running.id));
                  // Another game may run by now: show it.
                  await read(false);
                  if (!answer.ok) {
                    throw new Error(answer.error.message);
                  }
                })
              }
            >
              {busy === "quit" ? "Quitting…" : "Quit game on the PC"}
            </Button>
          )}
        </>
      )}
      <Button disabled={busy !== null} onClick={() => void work("open", () => play(host.id, null))}>
        Open in Nightjar
      </Button>
      {problem && <Note label="The games could not be read">{problem}</Note>}
      {!games && !problem && <Note label="Reading the games…" />}
      {games?.length === 0 && <Note label="This PC lists no games" />}
      {listed && listed.length > 0 && (
        <PanelSectionRow>
          <div style={{ fontSize: "12px", opacity: 0.65, padding: "8px 0" }}>
            Press X on a game to add it to your Steam library.
          </div>
          <Focusable
            flow-children="grid"
            style={{ display: "grid", gridTemplateColumns: "repeat(3, 1fr)", gap: "8px" }}
          >
            {listed.map((game) => {
              const kept = hasLibraryEntry(game.steam_app_id);
              return (
                <Tile
                  key={`${game.id}:${game.uuid}`}
                  game={game}
                  kept={kept}
                  busy={busy !== null}
                  onPlay={() => start(game)}
                  onKeep={() => keep(game, kept)}
                />
              );
            })}
          </Focusable>
        </PanelSectionRow>
      )}
      {games && !all && games.length > FIRST && (
        <Button onClick={() => setAll(true)}>{`Show all ${games.length} games`}</Button>
      )}
    </PanelSection>
  );
}
