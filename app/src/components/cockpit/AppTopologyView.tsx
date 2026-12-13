import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AppWindow, RefreshCw, X } from "lucide-react";
import type {
  AppTopologyEntry,
  ListAppsResponse,
  LaunchAppResponse,
} from "../../types/ipc";
import { LinearButton } from "../linear";
import { chatError } from "./ChatCanvas";

interface Props {
  compact?: boolean;
  onClose?: () => void;
  onChange?: (apps: AppTopologyEntry[]) => void;
  onSuggest?: (text: string) => void;
}

const status = {
  mcp_ready: "Connected",
  binary_only: "Installed · Open to connect",
  bridge_incompatible: "Can’t connect · Check for an update",
  not_installed: "Not installed",
};

export function AppTopologyView({
  compact = false,
  onClose,
  onSuggest,
  onChange,
}: Props) {
  const [apps, setApps] = useState<AppTopologyEntry[] | null>(null);
  const [busy, setBusy] = useState("");
  const [review, setReview] = useState<AppTopologyEntry | null>(null);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const request = useRef(0);
  const load = useCallback(
    async (refresh = false) => {
      const id = ++request.current;
      try {
        const result = await invoke<ListAppsResponse>(
          refresh ? "cmd_topology_rescan" : "cmd_topology_list_apps",
        );
        if (id === request.current) {
          setApps(result.apps);
          onChange?.(result.apps);
          setError("");
        }
      } catch (e) {
        if (id === request.current) setError(chatError(e));
      }
    },
    [onChange],
  );
  useEffect(() => {
    void load();
    const sub = listen("evt://topology/changed", () => void load());
    return () => {
      request.current++;
      void sub.then((stop) => stop()).catch(() => {});
    };
  }, [load]);
  const run = async (
    action: "trust" | "open" | "test" | "refresh",
    app?: AppTopologyEntry,
  ) => {
    if (busy) return;
    setBusy(app?.appId ?? "refresh");
    setError("");
    setNotice("");
    setReview(null);
    try {
      if (!app) {
        await load(true);
        return;
      }
      const payload = { appId: app.appId };
      if (action === "trust") {
        const res = await invoke<ListAppsResponse>("cmd_topology_trust_app", {
          payload,
        });
        ++request.current;
        setApps(res.apps);
        onChange?.(res.apps);
        setNotice("You can now ask to open " + app.displayName + ".");
      } else if (action === "open") {
        const res = await invoke<LaunchAppResponse>("cmd_topology_launch_app", {
          payload,
        });
        if (res.bridgeStatus === "launched_no_bridge")
          setNotice("The app started. Refresh once it finishes opening.");
        await load();
      } else {
        await invoke("cmd_topology_ping_app", { payload });
        setNotice(app.displayName + " responded.");
      }
    } catch (e) {
      setError(chatError(e));
    } finally {
      setBusy("");
    }
  };

  return (
    <aside
      aria-label="Connected apps"
      className={
        compact
          ? "flex min-h-0 w-[284px] shrink-0 flex-col border-l border-border bg-app"
          : "flex min-h-0 flex-1 flex-col bg-app"
      }
    >
      <div
        className={
          "mx-auto flex min-h-0 w-full max-w-3xl flex-1 flex-col " +
          (compact ? "p-4" : "p-6")
        }
      >
        <header className="flex shrink-0 items-center justify-between gap-2">
          <h2
            className={
              compact ? "text-sm font-semibold" : "text-xl font-semibold"
            }
          >
            {compact ? "Connected apps" : "Your apps"}
          </h2>
          <div className="flex gap-1">
            <LinearButton
              size="sm"
              variant="secondary"
              aria-label="Refresh apps"
              title="Refresh apps"
              disabled={!!busy}
              onClick={() => run("refresh")}
            >
              <RefreshCw size={14} />
              {!compact && "Refresh"}
            </LinearButton>
            {onClose && (
              <button
                aria-label="Close apps"
                className="focus-ring rounded p-1.5 text-muted hover:bg-hover"
                onClick={onClose}
              >
                <X size={16} />
              </button>
            )}
          </div>
        </header>
        <p className="mt-2 mb-3 text-[13px] leading-5 text-muted">
          Only supported Starship apps appear here. Chat asks before making
          changes.
        </p>
        <div className="min-h-0 flex-1 overflow-y-auto pr-2 text-[13px] [overflow-wrap:anywhere]">
          {error && (
            <p role="alert" className="py-2 text-red-text">
              {error}
            </p>
          )}
          {notice && (
            <p role="status" className="py-2 text-primary-text">
              {notice}
            </p>
          )}
          {!apps && !error && <p role="status">Checking apps…</p>}
          {apps?.length === 0 && (
            <p>Install a supported app, then refresh this list.</p>
          )}
          {apps?.map((app) => {
            const ready = app.classification === "mcp_ready";
            const canOpen =
              app.classification === "binary_only" && !!app.binaryPath;
            const reviewing =
              review?.appId === app.appId &&
              review.binaryPath === app.binaryPath;
            return (
              <section key={app.appId} className="border-t border-border py-4">
                <div
                  className={
                    "flex gap-3 " +
                    (compact
                      ? "flex-col"
                      : "flex-wrap items-center justify-between")
                  }
                >
                  <div className="flex min-w-0 items-start gap-2.5">
                    <AppWindow
                      className={
                        "mt-0.5 shrink-0 " +
                        (ready ? "text-primary-text" : "text-muted")
                      }
                      size={17}
                    />
                    <div className="min-w-0">
                      <h3 className="font-medium">{app.displayName}</h3>
                      <p className="mt-1 text-xs leading-5 text-muted">
                        {busy === app.appId
                          ? "Working…"
                          : status[app.classification]}
                      </p>
                    </div>
                  </div>
                  <div className="flex flex-wrap gap-2">
                    {ready && (
                      <LinearButton
                        size="sm"
                        variant="secondary"
                        disabled={!!busy}
                        onClick={() => run("test", app)}
                      >
                        Check
                      </LinearButton>
                    )}
                    {canOpen &&
                      (app.trusted ? (
                        <LinearButton
                          size="sm"
                          variant="secondary"
                          disabled={!!busy}
                          onClick={() => run("open", app)}
                        >
                          Open
                        </LinearButton>
                      ) : (
                        !reviewing && (
                          <LinearButton
                            size="sm"
                            variant="secondary"
                            disabled={!!busy}
                            onClick={() => setReview(app)}
                          >
                            Allow opening…
                          </LinearButton>
                        )
                      ))}
                    {onSuggest &&
                      app.appId === "ssp" &&
                      (ready || (canOpen && app.trusted)) && (
                        <LinearButton
                          variant="secondary"
                          size="sm"
                          onClick={() =>
                            onSuggest("Record my screen for 30 seconds")
                          }
                        >
                          Record screen
                        </LinearButton>
                      )}
                  </div>
                </div>
                {reviewing && (
                  <div className="mt-3 space-y-2 rounded-lg border border-border bg-surface p-3">
                    <p>
                      Allow Starship to open this copy of {app.displayName} when
                      you ask?
                    </p>
                    <p className="select-text text-xs text-muted">
                      {app.binaryPath}
                    </p>
                    <div className="flex flex-wrap gap-2">
                      <LinearButton
                        size="sm"
                        variant="secondary"
                        onClick={() => setReview(null)}
                      >
                        Cancel
                      </LinearButton>
                      <LinearButton
                        size="sm"
                        variant="primary"
                        onClick={(e) => {
                          if (e.isTrusted) void run("trust", app);
                        }}
                      >
                        Allow
                      </LinearButton>
                    </div>
                  </div>
                )}
                {!compact && app.binaryPath && (
                  <details className="mt-2 pl-7 text-xs text-muted">
                    <summary className="focus-ring cursor-pointer">
                      App details
                    </summary>
                    <p className="mt-2 select-text">{app.binaryPath}</p>
                    {app.version !== "unknown" && <p>Version {app.version}</p>}
                  </details>
                )}
              </section>
            );
          })}
        </div>
      </div>
    </aside>
  );
}
