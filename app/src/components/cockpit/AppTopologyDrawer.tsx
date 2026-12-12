import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Clock, RotateCw } from "lucide-react";
import type {
  AppTopologyEntry,
  HealthSample,
  HealthSnapshotResponse,
  ListAppsResponse,
  MissionRecord,
  TopologyAppStateEvent,
  TopologyChangedEvent,
  LaunchAppResponse,
} from "../../types/ipc";

export const AppTopologyDrawer: React.FC = () => {
  const [apps, setApps] = useState<AppTopologyEntry[]>([]);
  const [loading, setLoading] = useState<boolean>(true);
  const [launchingAppId, setLaunchingAppId] = useState<string | null>(null);
  const [rescanning, setRescanning] = useState<boolean>(false);
  const [scanMeta, setScanMeta] = useState<TopologyChangedEvent | null>(null);
  // Live system resources + session totals (measured, never hard-coded).
  const [sample, setSample] = useState<HealthSample | null>(null);
  const [sessionTokens, setSessionTokens] = useState(0);
  const [sessionCost, setSessionCost] = useState(0);

  const fetchApps = async () => {
    try {
      const res = await invoke<ListAppsResponse>("cmd_topology_list_apps");
      setApps(res.apps);
    } catch (err: unknown) {
      console.warn("Topology drawer fetch fallback:", err);
      // No invented entries (Phase 17D): show an honest empty state on error.
      setApps([]);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    fetchApps();

    // Real resource/session figures for the rail below.
    invoke<HealthSnapshotResponse>("cmd_health_get_snapshot")
      .then((snap) => setSample(snap.sample))
      .catch((e: unknown) => console.warn("Health snapshot failed:", e));
    invoke<MissionRecord[]>("cmd_mission_list")
      .then((missions) => {
        setSessionTokens(
          missions.reduce(
            (sum, m) => sum + m.total_input_tokens + m.total_output_tokens,
            0,
          ),
        );
        setSessionCost(missions.reduce((sum, m) => sum + m.cost_usd, 0));
      })
      .catch((e: unknown) => console.warn("Mission totals failed:", e));

    let unlistenHealth: (() => void) | undefined;
    listen<HealthSample>("evt://health/sample", (event) => {
      setSample(event.payload);
    })
      .then((fn) => (unlistenHealth = fn))
      .catch((e: unknown) => console.warn("Health listener failed:", e));

    let unlisten: (() => void) | undefined;
    async function setupListener() {
      try {
        unlisten = await listen<TopologyAppStateEvent>(
          "evt://topology/app_state",
          (event) => {
            const update = event.payload;
            setApps((prev) =>
              prev.map((app) =>
                app.appId === update.appId
                  ? { ...app, mode: update.mode, socketPath: update.socketPath ?? app.socketPath }
                  : app
              )
            );
          }
        );
      } catch (e) {
        console.warn("Listener error:", e);
      }
    }

    setupListener();
    return () => {
      if (unlisten) unlisten();
      if (unlistenHealth) unlistenHealth();
    };
  }, []);

  const handleRescan = async () => {
    setRescanning(true);
    try {
      const res = await invoke<ListAppsResponse>("cmd_topology_rescan");
      setApps(res.apps);
    } catch (err: unknown) {
      console.warn("Rescan failed:", err);
      setApps([]);
    } finally {
      setRescanning(false);
    }
  };

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    async function setupChanged() {
      try {
        unlisten = await listen<TopologyChangedEvent>(
          "evt://topology/changed",
          (event) => {
            setScanMeta(event.payload);
            fetchApps();
          }
        );
      } catch (e) {
        console.warn("Changed listener error:", e);
      }
    }
    setupChanged();
    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  const handleTrust = async (appId: string) => {
    setLaunchingAppId(appId);
    try {
      const res = await invoke<ListAppsResponse>("cmd_topology_trust_app", {
        payload: { appId },
      });
      setApps(res.apps);
    } catch (err: unknown) {
      console.warn("Trust failed:", err);
    } finally {
      setLaunchingAppId(null);
    }
  };

  const handleLaunch = async (appId: string) => {
    setLaunchingAppId(appId);
    try {
      const response = await invoke<LaunchAppResponse>("cmd_topology_launch_app", {
        payload: { appId },
      });
      const mode =
        response.bridgeStatus === "launched_no_bridge" ? "headless_cli" : "live_gui";
      setApps((prev) =>
        prev.map((a) => (a.appId === appId ? { ...a, mode } : a))
      );
    } catch (err: unknown) {
      console.warn("Launch failed:", err);
    } finally {
      setLaunchingAppId(null);
    }
  };

  return (
    <aside className="hidden xl:flex w-[250px] shrink-0 flex-col justify-between border-l border-[var(--border)] bg-[var(--bg-surface)] p-3 select-none">
      <div className="space-y-4">
        <div className="flex items-center justify-between">
          <div>
            <span className="text-[12px] font-semibold text-[var(--text)]">Connected apps</span>
            <p className="text-[12px] text-[var(--text-muted)]">Desktop integrations</p>
          </div>
          <button
            type="button"
            onClick={handleRescan}
            disabled={rescanning}
            title="Rescan installed apps"
            className="flex size-7 items-center justify-center rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] text-[var(--text-muted)] transition-colors duration-150 hover:border-[var(--border-strong)] hover:text-[var(--text)] disabled:opacity-40 focus-ring cursor-pointer"
          >
            <RotateCw className={`size-3.5 ${rescanning ? "animate-spin" : ""}`} strokeWidth={1.75} />
          </button>
        </div>

        {scanMeta ? (
          <p className="text-[11px] text-[var(--text-faint)]">
            Scanned {new Date(scanMeta.scannedAt).toLocaleTimeString()} · {scanMeta.sourcesChecked} sources · {scanMeta.appCount} apps
          </p>
        ) : null}

        <div className="space-y-2">
          {loading ? (
            <div className="p-4 text-center text-[12px] text-[var(--text-muted)]">Checking connections...</div>
          ) : (
            apps.map((app) => {
              const isLive = app.mode === "live_gui";
              const isHeadless = app.mode === "headless_cli";

              return (
                <div
                  key={app.appId}
                  className="rounded-[8px] border border-[var(--border)] bg-[var(--bg-surface-2)] p-3 transition-colors duration-150 hover:border-[var(--border-strong)]"
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="min-w-0">
                      <div className="truncate text-[12px] font-semibold text-[var(--text)]">{app.displayName}</div>
                      <div className="mt-1 flex items-center gap-2 text-[12px]">
                        {isLive ? (
                          <>
                            <span className="size-1.5 rounded-full bg-[var(--accent-green)]" />
                            <span className="text-[var(--accent-green)] font-medium">Active GUI</span>
                          </>
                        ) : isHeadless ? (
                          <>
                            <span className="size-1.5 rounded-full bg-[var(--accent-blue)]" />
                            <span className="text-[var(--accent-blue)] font-medium">Service</span>
                          </>
                        ) : (
                          <>
                            <span className="size-1.5 rounded-full bg-[var(--text-faint)]" />
                            <span className="text-[var(--text-muted)]">Standby</span>
                          </>
                        )}
                      </div>
                      <div className="mt-1 text-[11px] leading-snug text-[var(--text-muted)]">
                        <span className="font-medium text-[var(--text-secondary)]">{app.classification}</span>
                        {app.toolCount > 0 ? ` · ${app.toolCount} tools` : ""} — {app.reason}
                        {app.suggestedAction ? (
                          <span className="block text-[var(--text-faint)]">{app.suggestedAction}</span>
                        ) : null}
                      </div>
                    </div>

                    <div className="shrink-0 text-right">
                      {!app.trusted && app.binaryPath ? (
                        <button
                          type="button"
                          onClick={() => handleTrust(app.appId)}
                          disabled={launchingAppId === app.appId}
                          title="Approve this binary (trust on first use)"
                          className="mb-1 rounded-[6px] border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2 py-1 text-[12px] font-medium text-[var(--text)] transition-colors duration-150 hover:border-[var(--primary-text)] hover:text-[var(--primary-text)] disabled:opacity-40 focus-ring cursor-pointer"
                        >
                          Approve
                        </button>
                      ) : null}
                      {app.latencyMs !== null ? (
                        <span className="font-mono text-[12px] tabular-nums text-[var(--text-muted)]">
                          {app.latencyMs.toFixed(1)}ms
                        </span>
                      ) : (
                        <button
                          type="button"
                          onClick={() => handleLaunch(app.appId)}
                          disabled={launchingAppId === app.appId}
                          className="rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface)] px-2 py-1 text-[12px] font-medium text-[var(--text-muted)] transition-colors duration-150 hover:border-[var(--border-strong)] hover:text-[var(--text)] focus-ring cursor-pointer"
                        >
                          {launchingAppId === app.appId ? "Launching" : "Launch"}
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              );
            })
          )}
        </div>

        <div className="space-y-2 border-t border-[var(--border)] pt-3">
          <span className="text-[12px] font-semibold text-[var(--text)]">System resources</span>
          <div className="grid grid-cols-2 gap-2">
            <div className="rounded-[8px] border border-[var(--border)] bg-[var(--bg-surface-2)] p-2.5">
              <span className="block text-[12px] text-[var(--text-muted)]">VRAM usage</span>
              <span className="font-mono text-[12px] font-semibold tabular-nums text-[var(--text)]">
                {sample?.gpu && sample.gpu.vramTotalBytes > 0
                  ? `${(sample.gpu.vramUsedBytes / 1e9).toFixed(1)} / ${Math.round(sample.gpu.vramTotalBytes / 1e9)} GB`
                  : "—"}
              </span>
            </div>
            <div className="rounded-[8px] border border-[var(--border)] bg-[var(--bg-surface-2)] p-2.5">
              <span className="block text-[12px] text-[var(--text-muted)]">CPU load</span>
              <span className="font-mono text-[12px] font-semibold tabular-nums text-[var(--accent-sky)]">
                {sample?.cpu ? `${Math.round(sample.cpu.globalUtilPct)}%` : "—"}
              </span>
            </div>
            <div className="rounded-[8px] border border-[var(--border)] bg-[var(--bg-surface-2)] p-2.5">
              <span className="block text-[12px] text-[var(--text-muted)]">Session tokens</span>
              <span className="font-mono text-[12px] font-semibold tabular-nums text-[var(--text)]">
                {sessionTokens.toLocaleString()}
              </span>
            </div>
            <div className="rounded-[8px] border border-[var(--border)] bg-[var(--bg-surface-2)] p-2.5">
              <span className="block text-[12px] text-[var(--text-muted)]">Est. cost</span>
              <span className="font-mono text-[12px] font-semibold tabular-nums text-[var(--accent-green)]">
                ${sessionCost.toFixed(2)}
              </span>
            </div>
          </div>
        </div>
      </div>

      <div className="flex items-center justify-between border-t border-[var(--border)] pt-2.5 text-[12px] text-[var(--text-muted)]">
        <span className="flex items-center gap-2">
          <Clock className="size-3.5 text-[var(--text-muted)]" strokeWidth={1.75} />
          <span>
            Last scan{" "}
            {scanMeta ? new Date(scanMeta.scannedAt).toLocaleTimeString() : "—"}
          </span>
        </span>
        <span className="font-mono text-[var(--text)] font-medium">
          {apps.filter((a) => a.classification === "mcp_ready").length} ready
        </span>
      </div>
    </aside>
  );
};
