import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Terminal, Trash2 } from "lucide-react";
import { LinearButton } from "../linear";
import type { EngineLogEntry } from "../../types/ipc";

export const EngineConsoleView: React.FC = () => {
  const [entries, setEntries] = useState<EngineLogEntry[]>([]);
  const [demo] = useState<boolean>(false);

  useEffect(() => {
    invoke<EngineLogEntry[]>("cmd_engine_log_list")
      .then(setEntries)
      .catch((e: unknown) => console.warn("Engine log fetch failed:", e));
    let unlisten: (() => void) | undefined;
    listen<EngineLogEntry>("evt://engine/log", (event) => {
      setEntries((prev) => [...prev, event.payload].slice(-500));
    })
      .then((fn) => (unlisten = fn))
      .catch((e: unknown) => console.warn("Engine log listen failed:", e));
    return () => unlisten?.();
  }, []);

  const clear = async () => {
    try {
      await invoke("cmd_engine_log_clear");
      setEntries([]);
    } catch (e) {
      console.warn(e);
    }
  };

  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center justify-between">
        <div>
          <h3 className="text-[14px] font-semibold text-[var(--text)]">Engine Console</h3>
          <p className="text-[12px] text-[var(--text-muted)] mt-0.5">
            Real engine events with timestamps. Secrets are redacted.
          </p>
        </div>
        <LinearButton variant="secondary" size="sm" onClick={clear} className="gap-2">
          <Trash2 className="size-3.5" />
          Clear
        </LinearButton>
      </div>

      {demo ? (
        <div className="rounded-[6px] border border-[var(--accent-amber)] bg-[var(--tint-amber)] px-3 py-2 text-[12px] font-semibold text-[var(--accent-amber)]">
          DEMO MODE
        </div>
      ) : null}

      <div className="rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface)] max-h-80 overflow-y-auto font-mono text-[12px]">
        {entries.length === 0 ? (
          <div className="p-4 text-center text-[var(--text-muted)]">No engine events yet.</div>
        ) : (
          entries.map((entry) => (
            <div key={entry.seq} className="flex gap-2 border-b border-[var(--border)] p-2 last:border-b-0">
              <span className="text-[var(--text-faint)] shrink-0">#{entry.seq}</span>
              <span className="text-[var(--text-faint)] shrink-0">
                {new Date(entry.tsMs).toLocaleTimeString()}
              </span>
              <span className="text-[var(--primary-text)] shrink-0">[{entry.source}]</span>
              <span className="text-[var(--text)] break-all">
                {entry.kind}: {entry.message}
                {entry.detail ? <span className="text-[var(--text-muted)]"> — {entry.detail}</span> : null}
              </span>
            </div>
          ))
        )}
      </div>
      <p className="text-[11px] text-[var(--text-faint)] flex items-center gap-1">
        <Terminal className="size-3" /> Also available via <code>--engine-log</code>
      </p>
    </div>
  );
};