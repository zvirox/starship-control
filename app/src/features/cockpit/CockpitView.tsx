import React, { useEffect, useState, useCallback, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  LayoutDashboard,
  MessageSquare,
  Cpu,
  FileText,
  Plus,
  ArrowUp,
  Ellipsis,
  ExternalLink,
  Search,
  Settings,
  Wrench,
  Workflow,
  AppWindow,
  Clock,
  History,
  Trash2,
  Activity,
  Copy,
  Download,
  Brain,
} from "lucide-react";
import {
  TitleBar,
  Sidebar,
  Breadcrumb,
  LinearButton,
  type SidebarNavItem,
} from "../../components/linear";
import { CockpitDashboard } from "./CockpitDashboard";
import {
  ChatCanvas,
  useChatStream,
  chatError,
} from "../../components/cockpit/ChatCanvas";
import { ModelSettingsModal } from "../../components/cockpit/ModelSettingsModal";
import { ModelPicker } from "../../components/cockpit/ModelPicker";
import { ModelControlView } from "../../components/cockpit/ModelControlView";
import { AppTopologyView } from "../../components/cockpit/AppTopologyView";
import { McpToolInspector } from "../../components/cockpit/McpToolInspector";
import { ActionApprovalCard } from "../../components/cockpit/ActionApprovalCard";
import { AuditLogView } from "../../components/cockpit/AuditLogView";
import { PipelineWorkflowView } from "../../components/cockpit/PipelineWorkflowView";
import { MissionTimelineView } from "../../components/cockpit/MissionTimelineView";
import {
  HeaderStatus,
  headerStatusFor,
} from "../../components/cockpit/HeaderStatus";
import {
  FirstRunChecklist,
  firstRunComplete,
  type FirstRunFacts,
} from "../../components/cockpit/FirstRunChecklist";
import { MissionHistoryView } from "../../components/cockpit/MissionHistoryView";
import { SystemsDashboardView } from "../../components/cockpit/SystemsDashboardView";
import type {
  HelloResponse,
  ModelRecord,
  MissionRecord,
  CreateMissionResponse,
  SendPromptResponse,
  PlanActiveResponse,
  ApprovalNeededEvent,
  ApproveStepResponse,
  RejectStepResponse,
  ProviderInfo,
  HealthState,
  HealthSnapshotResponse,
  HealthStateChangedEvent,
  ListAppsResponse,
  MissionMessageRecord,
  ReasoningEffort,
  ExportChatMarkdownResponse,
  MissionTaskCreatedEvent,
} from "../../types/ipc";

type CockpitTab =
  | "overview"
  | "chat"
  | "timeline"
  | "history"
  | "workflows"
  | "apps"
  | "tools"
  | "models"
  | "systems"
  | "activity";

/**
 * A model the composer may actually send to (task 17.15 / T1): local GGUF
 * rows must be downloaded (`ready`); the seeded `remote_only` row and
 * not-downloaded locals are never auto-selected.
 */
export function isUsableModel(m: ModelRecord): boolean {
  return m.provider_type !== "local_gguf" || m.download_status === "ready";
}

const TAB_LABELS: Record<CockpitTab, string> = {
  overview: "Home",
  chat: "Chat",
  timeline: "Timeline",
  history: "Chat history",
  workflows: "Workflows",
  apps: "Connected Apps",
  tools: "App tools",
  models: "Models",
  systems: "System Health",
  activity: "Activity",
};

export const CockpitView: React.FC = () => {
  const [navTab, setNavTab] = useState<CockpitTab>("overview");
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [workspaceId, setWorkspaceId] = useState("local");

  const [prompt, setPrompt] = useState("");
  const [hudActive, setHudActive] = useState(false);
  const [systemInfo, setSystemInfo] = useState<HelloResponse | null>(null);
  const [models, setModels] = useState<ModelRecord[]>([]);
  const [activeModel, setActiveModel] = useState<ModelRecord | null>(null);
  const [missions, setMissions] = useState<MissionRecord[]>([]);
  const [activeMissionId, setActiveMissionId] = useState<number>(0);
  const [searchQuery, setSearchQuery] = useState("");
  const stream = useChatStream();
  const [creating, setCreating] = useState(false);
  const [more, setMore] = useState(false);
  const [showApps, setShowApps] = useState(false);
  const [chatMessages, setChatMessages] = useState<MissionMessageRecord[]>([]);
  const [reasoningEffort, setReasoningEffort] = useState<ReasoningEffort>("auto");
  const [chatExportNotice, setChatExportNotice] = useState("");
  const [taskNotice, setTaskNotice] = useState<MissionTaskCreatedEvent | null>(null);
  const [running, setRunning] = useState<number | null>(null);
  const [deleting, setDeleting] = useState<number | null>(null);
  const isStreaming = creating || stream.pending !== null;
  const currentMission = useRef(0);
  const planRequest = useRef(0);
  const [isSettingsOpen, setIsSettingsOpen] = useState<boolean>(false);
  const [activePlan, setActivePlan] = useState<PlanActiveResponse | null>(null);
  const [approvalGate, setApprovalGate] = useState<ApprovalNeededEvent | null>(
    null,
  );
  // Live header status (17.52): provider test verdicts, mcp_ready count and
  // health governor state. `null` means "not measured yet" — never faked.
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [apps, setApps] = useState<ListAppsResponse["apps"] | null>(null);
  const appsReady =
    apps?.filter((a) => a.classification === "mcp_ready").length ?? null;
  const appsFound =
    apps?.filter((a) => a.classification !== "not_installed").length ?? null;
  const [healthState, setHealthState] = useState<HealthState | null>(null);
  // First-run checklist (17.53) facts + dismissal (persisted like theme).

  const [diagnosticsRan, setDiagnosticsRan] = useState(false);
  const [checklistDismissed, setChecklistDismissed] = useState<boolean>(() => {
    try {
      return localStorage.getItem("starship.firstRun.dismissed") === "1";
    } catch {
      return false;
    }
  });
  const [settingsInitialView, setSettingsInitialView] = useState<
    "providers" | "diagnostics" | "engine"
  >("providers");

  const handleSelectModel = useCallback(
    async (model: ModelRecord) => {
      if (isStreaming) return;
      if (!activeMissionId) setActiveModel(model);
      if (activeMissionId) {
        try {
          await invoke("cmd_mission_set_model", {
            payload: { missionId: activeMissionId, modelId: model.id },
          });
          setMissions((rows) =>
            rows.map((m) =>
              m.id === activeMissionId
                ? { ...m, active_model_id: model.id }
                : m,
            ),
          );
        } catch (e) {
          stream.finish(activeMissionId, chatError(e));
        }
      }
    },
    [activeMissionId, stream.finish, isStreaming],
  );

  const handleRefreshModels = useCallback(async () => {
    try {
      const providers =
        await invoke<
          { providerId: string; isEnabled: boolean; hasKey: boolean }[]
        >("cmd_provider_list");
      for (const provider of providers) {
        if (!provider.isEnabled || !provider.hasKey) continue;
        await invoke("cmd_provider_refresh_models", {
          payload: { providerId: provider.providerId },
        }).catch((e: unknown) => console.warn("Catalog refresh failed:", e));
      }
      setModels(await invoke<ModelRecord[]>("cmd_list_models"));
    } catch (e) {
      console.warn("Model refresh failed:", e);
    }
  }, []);

  const handleToggleFavorite = useCallback(async (model: ModelRecord) => {
    const favorite = !model.is_favorite;
    setModels((prev) =>
      prev.map((candidate) =>
        candidate.id === model.id
          ? { ...candidate, is_favorite: favorite }
          : candidate,
      ),
    );
    try {
      await invoke("cmd_model_set_favorite", {
        payload: { modelId: model.id, favorite },
      });
    } catch (e) {
      console.warn("Failed to pin model:", e);
    }
  }, []);

  const inputRef = useRef<HTMLTextAreaElement>(null);
  React.useLayoutEffect(() => {
    const el = inputRef.current;
    if (el) {
      el.style.height = "auto";
      el.style.height = el.scrollHeight + "px";
    }
  }, [prompt, navTab, showApps, sidebarCollapsed]);

  useEffect(() => {
    async function initHandshake() {
      try {
        const hello = await invoke<HelloResponse>("ipc_hello");
        setSystemInfo(hello);
        setModels(hello.available_models);
        // Only auto-select a usable model (17.15): selecting the seeded
        // remote_only row left the composer enabled with nothing to send to.
        const usable = hello.available_models.filter(isUsableModel);
        const defaultModel =
          usable.find((m) => m.is_default) || usable[0] || null;
        if (defaultModel) {
          setActiveModel(defaultModel);
        }
      } catch (err) {
        console.warn("ipc_hello call in browser mode:", err);
      }
    }
    initHandshake();
  }, []);

  // Header status (17.52): measured values only. Failures leave the
  // `null` ("…"/unavailable) state in place instead of inventing a value.
  useEffect(() => {
    let cancelled = false;
    const unlistens: (() => void)[] = [];

    const loadProviders = async () => {
      try {
        const list = await invoke<ProviderInfo[]>("cmd_provider_list");
        if (!cancelled) setProviders(list);
      } catch (err) {
        console.warn("cmd_provider_list failed:", err);
      }
    };
    const loadAppsReady = async () => {
      try {
        const res = await invoke<ListAppsResponse>("cmd_topology_list_apps");
        if (!cancelled) {
          setApps(res.apps);
        }
      } catch (err) {
        console.warn("cmd_topology_list_apps failed:", err);
      }
    };
    const loadHealth = async () => {
      try {
        const snap = await invoke<HealthSnapshotResponse>(
          "cmd_health_get_snapshot",
        );
        if (!cancelled) setHealthState(snap.state);
      } catch (err) {
        console.warn("cmd_health_get_snapshot failed:", err);
      }
    };

    void loadProviders();
    void loadAppsReady();
    void loadHealth();

    listen<HealthStateChangedEvent>("evt://health/state_changed", (event) => {
      if (!cancelled) setHealthState(event.payload.currentState);
    })
      .then((fn) => {
        if (cancelled) fn();
        else unlistens.push(fn);
      })
      .catch((e: unknown) => console.warn("Health listener failed:", e));
    listen("evt://topology/changed", () => {
      void loadAppsReady();
      void loadProviders();
    })
      .then((fn) => {
        if (cancelled) fn();
        else unlistens.push(fn);
      })
      .catch((e: unknown) => console.warn("Topology listener failed:", e));

    return () => {
      cancelled = true;
      unlistens.forEach((fn) => fn());
    };
  }, []);

  // Diagnostics completion signal from DiagnosticsView (17.53).
  useEffect(() => {
    const onRan = () => setDiagnosticsRan(true);
    window.addEventListener("starship:diagnostics-ran", onRan);
    return () => window.removeEventListener("starship:diagnostics-ran", onRan);
  }, []);

  const firstRunFacts: FirstRunFacts = {
    hasUsableModel:
      activeModel !== null &&
      (activeModel.provider_type !== "local_gguf" ||
        activeModel.download_status === "ready"),
    hasProviderKey: providers.some((p) => p.hasKey && p.isEnabled),
    appsFound,
    appsReady,
    diagnosticsRan,
  };

  const loadMissions = useCallback(async (initial = false) => {
    try {
      const list = await invoke<MissionRecord[]>("cmd_mission_list");
      setMissions(list);
      if (initial && list.length > 0 && !currentMission.current) {
        setActiveMissionId(list[0].id);
      }
    } catch (err) {
      console.warn("cmd_mission_list call failed:", err);
    }
  }, []);

  const conversation = missions.find((m) => m.id === activeMissionId);
  useEffect(() => {
    if (conversation)
      setActiveModel(
        models.find(
          (m) => m.id === conversation.active_model_id && isUsableModel(m),
        ) ?? null,
      );
  }, [conversation, models]);
  useEffect(() => {
    loadMissions(true);
  }, [loadMissions]);

  const fetchActivePlan = useCallback(async (missionId: number) => {
    if (!missionId) return;
    const request = ++planRequest.current;
    try {
      const plan = await invoke<PlanActiveResponse | null>(
        "cmd_plan_get_active",
        { payload: { missionId } },
      );
      if (
        currentMission.current === missionId &&
        request === planRequest.current
      )
        setActivePlan(plan);
    } catch (err) {
      console.warn("Failed to fetch active plan:", err);
    }
  }, []);

  React.useLayoutEffect(() => {
    currentMission.current = activeMissionId;
    setApprovalGate(null);
    setActivePlan(null);
    setDeleting(null);
  }, [activeMissionId]);
  useEffect(() => {
    void fetchActivePlan(activeMissionId);
  }, [activeMissionId, fetchActivePlan, stream.revision]);

  useEffect(() => {
    const subscription = listen<ApprovalNeededEvent>(
      "evt://plan/approval_needed",
      (event) => {
        if (event.payload.missionId === currentMission.current) {
          setApprovalGate(event.payload);
          fetchActivePlan(event.payload.missionId);
        }
      },
    );
    const taskSub = listen<MissionTaskCreatedEvent>(
      "evt://mission/task_created",
      (event) => {
        setTaskNotice(event.payload);
        void loadMissions();
      },
    );
    return () => {
      void subscription.then((stop) => stop()).catch(() => {});
      void taskSub.then((stop) => stop()).catch(() => {});
    };
  }, [fetchActivePlan, loadMissions]);

  const decide = async (
    stepId: number,
    decision: { signatureToken: string } | { reason: string },
  ) => {
    if (running !== null) return;
    setRunning(activeMissionId);
    try {
      const payload = { missionId: activeMissionId, stepId, ...decision };
      if ("signatureToken" in decision)
        await invoke<ApproveStepResponse>("cmd_plan_approve_step", { payload });
      else
        await invoke<RejectStepResponse>("cmd_plan_reject_step", { payload });
    } finally {
      setRunning(null);
      if (currentMission.current === activeMissionId) setApprovalGate(null);
      stream.reload();
    }
  };

  const handleToggleHud = async () => {
    try {
      const active = await invoke<boolean>("cmd_toggle_hud");
      setHudActive(active);
    } catch (err) {
      console.warn("cmd_toggle_hud call failed:", err);
    }
  };

  const selectChat = (id: number) => {
    setActiveMissionId(id);
    setPrompt("");
    setSearchQuery("");
    setNavTab("chat");
    inputRef.current?.focus({ preventScroll: true });
  };

  const handleDeleteMission = async (id: number, e: React.MouseEvent) => {
    e.stopPropagation();
    try {
      await invoke("cmd_mission_delete", { payload: { missionId: id } });
      const remaining = missions.filter((m) => m.id !== id);
      setMissions(remaining);
      setDeleting(null);
      if (activeMissionId === id) {
        setActiveMissionId(remaining.length > 0 ? remaining[0].id : 0);
      }
    } catch (err) {
      console.error("Failed to delete mission:", err);
    }
  };

  const handleSendPrompt = async (textToSend?: string) => {
    const rawPrompt = (textToSend ?? prompt).trim();
    if (!rawPrompt || isStreaming || !activeModel || blocked) return;

    setPrompt("");
    setCreating(true);
    let mId = activeMissionId;
    try {
      if (!mId || mId === 0) {
        const createRes = await invoke<CreateMissionResponse>(
          "cmd_mission_create",
          {
            payload: {
              title:
                rawPrompt.length > 30
                  ? `${rawPrompt.slice(0, 30)}...`
                  : rawPrompt,
              userGoal: rawPrompt,
              modelId: activeModel.id,
            },
          },
        );
        mId = createRes.missionId;
        setActiveMissionId(mId);
        await loadMissions();
      }

      await stream.begin(mId, rawPrompt);
      await invoke<SendPromptResponse>("cmd_mission_send_prompt", {
        payload: {
          missionId: mId,
          prompt: rawPrompt,
          reasoningEffort,
        },
      });
    } catch (err) {
      stream.finish(mId, chatError(err));
      setPrompt(rawPrompt);
    } finally {
      setCreating(false);
    }
  };

  const filteredMissions = missions.filter(
    (m) =>
      m.title.toLowerCase().includes(searchQuery.toLowerCase()) ||
      m.user_goal.toLowerCase().includes(searchQuery.toLowerCase()),
  );

  const pendingGateCount =
    activePlan?.steps.filter(
      (s) => s.riskTier >= 2 && s.approvalStatus === "pending",
    ).length ?? (approvalGate ? 1 : 0);

  const sidebarItems: SidebarNavItem[] = [
    {
      id: "overview",
      label: "Home",
      icon: LayoutDashboard,
      badge: pendingGateCount > 0 ? pendingGateCount : undefined,
    },
    { id: "chat", label: "Chat", icon: MessageSquare },
    { id: "timeline", label: "Timeline", icon: Clock },
    { id: "history", label: "History", icon: History },
    { id: "workflows", label: "Workflows", icon: Workflow },
    { id: "apps", label: "Connected Apps", icon: AppWindow },
    { id: "tools", label: "Tools", icon: Wrench },
    { id: "models", label: "Models", icon: Cpu },
    { id: "systems", label: "System health", icon: Activity },
    { id: "activity", label: "Activity", icon: FileText },
  ];

  const compactNav = navTab === "chat" && !sidebarCollapsed;
  const visibleItems = compactNav
    ? [
        ...sidebarItems.filter(
          (item) =>
            more || ["overview", "chat", "apps", "models"].includes(item.id),
        ),
        { id: "more", label: more ? "Show less" : "More", icon: Ellipsis },
      ]
    : sidebarItems;
  const pendingStep = activePlan?.steps.find(
    (step) =>
      step.riskTier >= 2 &&
      step.approvalStatus === "pending" &&
      step.executionStatus === "pending",
  );
  const pendingApp = apps?.find((a) => a.appId === pendingStep?.appId);
  const blocked = Boolean(pendingStep) || running === activeMissionId;
  const modelPicker = (
    <ModelPicker
      disabled={isStreaming}
      models={models}
      activeModel={activeModel}
      onSelect={handleSelectModel}
      onRefresh={handleRefreshModels}
      onOpenSettings={() => {
        setSettingsInitialView("providers");
        setIsSettingsOpen(true);
      }}
      onToggleFavorite={handleToggleFavorite}
    />
  );
  const handleExportChat = async (copyOnly: boolean) => {
    if (!activeMissionId) return;
    try {
      const res = await invoke<ExportChatMarkdownResponse>(
        "cmd_mission_export_markdown",
        {
          payload: { missionId: activeMissionId, reasoningEffort },
        },
      );
      if (copyOnly) {
        await navigator.clipboard.writeText(res.markdown);
        setChatExportNotice("Copied .md");
      } else {
        setChatExportNotice(`Saved ${res.fileName}`);
      }
      setTimeout(() => setChatExportNotice(""), 3200);
    } catch (err) {
      setChatExportNotice(chatError(err));
      setTimeout(() => setChatExportNotice(""), 3500);
    }
  };

  const estimatedContextTokens =
    chatMessages.reduce((acc, m) => acc + Math.floor(m.content.length / 4), 0) +
    Math.floor(prompt.length / 4);
  const contextLimit =
    activeModel?.context_window && activeModel.context_window > 0
      ? activeModel.context_window
      : 8192;
  const contextPct = Math.min(
    100,
    Math.round((estimatedContextTokens / contextLimit) * 100),
  );
  const formatCompactTokens = (count: number) =>
    count >= 1000 ? `${(count / 1000).toFixed(1)}k` : String(count);

  const suggest = (text: string) => {
    setPrompt(text);
    inputRef.current?.focus({ preventScroll: true });
  };

  return (
    <div className="flex h-screen w-screen flex-col overflow-hidden bg-[var(--bg-app)] font-sans text-[var(--text)] antialiased select-none">
      {/* 0. Window TitleBar (40px, Section 1 spec) */}
      <TitleBar
        title="Starship Control"
        version={systemInfo?.version ?? ""}
        statusNode={
          navTab !== "chat" && (
            <HeaderStatus
              data={headerStatusFor(
                activeModel,
                providers,
                appsReady,
                healthState,
              )}
            />
          )
        }
        icon={
          <img
            src="/logo.png"
            alt=""
            className="size-5 object-contain"
            aria-hidden="true"
          />
        }
      />

      {/* 1. Shell Body: Collapsible 240px Sidebar + Breadcrumb + Workspace */}
      <div className="flex flex-1 min-h-0 overflow-hidden">
        <Sidebar
          items={visibleItems}
          activeId={navTab}
          onSelect={(id) =>
            id === "more"
              ? setMore((value) => !value)
              : setNavTab(id as CockpitTab)
          }
          activeWorkspaceId={workspaceId}
          onSelectWorkspace={setWorkspaceId}
          collapsed={sidebarCollapsed}
          onToggleCollapse={() => setSidebarCollapsed((c) => !c)}
        >
          {navTab === "chat" && !sidebarCollapsed && (
            <section
              aria-label="Recent chats"
              className="mx-2 flex min-h-0 flex-1 flex-col gap-2 border-t border-border py-3"
            >
              <LinearButton
                size="sm"
                variant="secondary"
                disabled={creating}
                onClick={() => selectChat(0)}
              >
                <Plus size={15} />
                New chat
              </LinearButton>
              <label className="flex shrink-0 items-center gap-2 px-2 text-muted">
                <Search size={14} />
                <input
                  aria-label="Search chats"
                  placeholder="Search chats"
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  className="focus-ring min-w-0 flex-1 rounded px-1 py-1.5 text-[13px] text-fg"
                />
              </label>
              <div className="min-h-0 flex-1 overflow-y-auto text-[13px]">
                {filteredMissions.map((m) => (
                  <div
                    key={m.id}
                    className={
                      "group mb-1 flex items-center gap-1 rounded-md px-1 " +
                      (activeMissionId === m.id
                        ? "bg-surface-2 text-fg"
                        : "text-muted hover:bg-hover")
                    }
                  >
                    <button
                      className="focus-ring min-w-0 flex-1 truncate rounded px-1.5 py-2 text-left"
                      title={m.title}
                      disabled={creating}
                      aria-current={m.id === activeMissionId}
                      onClick={() => selectChat(m.id)}
                    >
                      {m.title}
                    </button>
                    {deleting === m.id ? (
                      <>
                        <button
                          className="focus-ring text-xs text-red-text"
                          onClick={(e) => handleDeleteMission(m.id, e)}
                        >
                          Delete
                        </button>
                        <button
                          className="focus-ring text-xs"
                          onClick={() => setDeleting(null)}
                        >
                          Cancel
                        </button>
                      </>
                    ) : (
                      <button
                        className="focus-ring rounded p-1.5 text-muted hover:text-red-text "
                        aria-label={"Delete chat " + m.title}
                        disabled={
                          running === m.id || stream.pending?.id === m.id
                        }
                        onClick={() => setDeleting(m.id)}
                      >
                        <Trash2 size={13} />
                      </button>
                    )}
                  </div>
                ))}
                {searchQuery && !filteredMissions.length && (
                  <p className="px-2 py-1 text-muted">No chats found</p>
                )}
              </div>
            </section>
          )}
        </Sidebar>

        {/* Right Main Column: Breadcrumb Bar + View Content */}
        <div className="flex flex-1 flex-col min-w-0 overflow-hidden">
          <Breadcrumb
            segments={
              navTab === "chat"
                ? [{ label: conversation?.title || "New chat" }]
                : [
                    {
                      label:
                        workspaceId === "local" ? "This computer" : "Cloud",
                      onClick: () => setNavTab("overview"),
                    },
                    { label: TAB_LABELS[navTab] },
                  ]
            }
            actions={
              <div className="flex items-center gap-2">
                {navTab === "chat" ? (
                  <>
                    {sidebarCollapsed && (
                      <LinearButton
                        variant="secondary"
                        size="sm"
                        onClick={() => selectChat(0)}
                      >
                        <Plus size={14} />
                        New chat
                      </LinearButton>
                    )}
                    <LinearButton
                      variant="secondary"
                      size="sm"
                      disabled={!activeMissionId}
                      title="Copy full chat diagnostics as Markdown"
                      onClick={() => void handleExportChat(true)}
                    >
                      <Copy size={14} />
                      {chatExportNotice === "Copied .md" ? "Copied .md" : "Copy .md"}
                    </LinearButton>
                    <LinearButton
                      variant="secondary"
                      size="sm"
                      disabled={!activeMissionId}
                      title="Export chat & timeline diagnostics to ~/Downloads/*.md"
                      onClick={() => void handleExportChat(false)}
                    >
                      <Download size={14} />
                      Export .md
                    </LinearButton>
                    <LinearButton
                      variant="secondary"
                      size="sm"
                      aria-expanded={showApps}
                      onClick={() => setShowApps((v) => !v)}
                    >
                      <AppWindow size={14} />
                      Apps
                    </LinearButton>
                  </>
                ) : null}
                {chatExportNotice && chatExportNotice !== "Copied .md" && (
                  <span className="font-mono text-[11px] text-muted">
                    {chatExportNotice}
                  </span>
                )}
                <LinearButton
                  variant="secondary"
                  size="sm"
                  onClick={() => {
                    setSettingsInitialView("providers");
                    setIsSettingsOpen(true);
                  }}
                  aria-label="Settings"
                  title="Settings"
                >
                  <Settings className="size-3.5" strokeWidth={1.75} />
                </LinearButton>

                <LinearButton
                  variant={hudActive ? "primary" : "secondary"}
                  size="sm"
                  onClick={handleToggleHud}
                >
                  <ExternalLink className="size-3.5" strokeWidth={1.75} />
                  <span>{hudActive ? "Hide mini view" : "Mini view"}</span>
                </LinearButton>
              </div>
            }
          />

          {navTab === "overview" && (
            <div className="min-h-0 flex-1 overflow-y-auto">
              {/* First-run checklist (17.53): shown on the default overview
              until every step is measured complete or dismissed. */}
              {navTab === "overview" &&
                !checklistDismissed &&
                !firstRunComplete(firstRunFacts) && (
                  <FirstRunChecklist
                    facts={firstRunFacts}
                    onOpenModels={() => setNavTab("models")}
                    onOpenSettings={() => {
                      setSettingsInitialView("providers");
                      setIsSettingsOpen(true);
                    }}
                    onOpenApps={() => setNavTab("apps")}
                    onOpenDiagnostics={() => {
                      setSettingsInitialView("diagnostics");
                      setIsSettingsOpen(true);
                    }}
                    onDismiss={() => {
                      setChecklistDismissed(true);
                      try {
                        localStorage.setItem(
                          "starship.firstRun.dismissed",
                          "1",
                        );
                      } catch {
                        // Persistence is best-effort; dismissal still applies now.
                      }
                    }}
                  />
                )}

              <CockpitDashboard
                models={models}
                missions={missions}
                activePlan={activePlan}
                approvalGate={approvalGate}
                onNavigateTab={setNavTab}
              />
            </div>
          )}
          {navTab === "overview" ? null : navTab === "timeline" ? (
            <div className="flex-1 overflow-y-auto bg-[var(--bg-app)] p-6">
              <div className="mx-auto w-full max-w-5xl">
                <MissionTimelineView
                  missionId={activeMissionId}
                  missionTitle={
                    activePlan?.title ||
                    missions.find((m) => m.id === activeMissionId)?.title
                  }
                  missionGoal={
                    activePlan?.summary ||
                    missions.find((m) => m.id === activeMissionId)?.user_goal
                  }
                  activePlan={activePlan}
                />
              </div>
            </div>
          ) : navTab === "history" ? (
            <div className="flex-1 overflow-y-auto bg-[var(--bg-app)] p-6">
              <div className="mx-auto w-full max-w-5xl">
                <MissionHistoryView
                  onReplayMission={(mId) => {
                    setActiveMissionId(mId);
                    setNavTab("timeline");
                  }}
                />
              </div>
            </div>
          ) : navTab === "workflows" ? (
            <div className="flex-1 overflow-y-auto bg-[var(--bg-app)] p-6">
              <div className="mx-auto w-full max-w-5xl">
                <PipelineWorkflowView
                  missionId={activeMissionId}
                  activePlan={activePlan}
                  approvalGate={approvalGate}
                  onPlanUpdated={setActivePlan}
                  onApprovalGateUpdated={setApprovalGate}
                />
              </div>
            </div>
          ) : navTab === "apps" ? (
            <AppTopologyView />
          ) : navTab === "tools" ? (
            <McpToolInspector />
          ) : navTab === "models" ? (
            <ModelControlView
              activeModelId={activeModel?.id}
              onModelsChanged={(updated) => {
                setModels(updated);
                if (activeModel && !updated.some((m) => m.id === activeModel.id && isUsableModel(m))) {
                  setActiveModel(updated.find(isUsableModel) ?? null);
                }
              }}
              onSelectModel={(selected) => {
                void handleSelectModel(selected);
                setNavTab("chat");
              }}
            />
          ) : navTab === "systems" ? (
            <SystemsDashboardView />
          ) : navTab === "activity" ? (
            <AuditLogView />
          ) : (
            <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
              <main className="flex min-h-0 min-w-0 flex-1 flex-col bg-surface">
                {taskNotice && (
                  <div
                    role="status"
                    className="mx-auto mt-3 flex w-full max-w-[760px] flex-wrap items-center justify-between gap-2 rounded-lg border border-border-strong bg-surface-2 px-3 py-2 text-[12px]"
                  >
                    <span>
                      Task saved to <strong>Mission #{taskNotice.missionId}</strong> ({taskNotice.title} · {taskNotice.stepCount} step{taskNotice.stepCount === 1 ? "" : "s"}).
                    </span>
                    <div className="flex items-center gap-2">
                      <LinearButton
                        size="sm"
                        variant="secondary"
                        onClick={() => {
                          setActiveMissionId(taskNotice.missionId);
                          setNavTab("timeline");
                          setTaskNotice(null);
                        }}
                      >
                        Open Timeline
                      </LinearButton>
                      <button
                        type="button"
                        onClick={() => setTaskNotice(null)}
                        className="focus-ring rounded px-1.5 py-0.5 text-muted hover:text-fg"
                      >
                        Dismiss
                      </button>
                    </div>
                  </div>
                )}
                <ChatCanvas
                  key={activeMissionId}
                  missionId={activeMissionId}
                  stream={stream}
                  onSelectSuggestion={suggest}
                  onMessagesLoaded={setChatMessages}
                >
                  {pendingStep && (
                    <ActionApprovalCard
                      key={pendingStep.stepId}
                      missionId={activeMissionId}
                      step={pendingStep}
                      isExecuting={running !== null}
                      onApprove={(stepId, signatureToken) =>
                        decide(stepId, { signatureToken })
                      }
                      needsTrust={
                        pendingApp?.classification === "binary_only" &&
                        !pendingApp.trusted
                      }
                      onShowApps={() => setShowApps(true)}
                      onReject={(stepId, reason) => decide(stepId, { reason })}
                    />
                  )}
                </ChatCanvas>
                <div className="mx-auto w-full max-w-[808px] shrink-0 px-6 pt-2 pb-5">
                  <div className="rounded-xl border border-border-strong bg-surface-2 p-2 focus-within:border-primary-text">
                    <textarea
                      ref={inputRef}
                      aria-label="Message"
                      rows={1}
                      value={prompt}
                      onChange={(e) => setPrompt(e.target.value)}
                      onKeyDown={(e) => {
                        if (
                          e.key === "Enter" &&
                          !e.shiftKey &&
                          !e.nativeEvent.isComposing
                        ) {
                          e.preventDefault();
                          void handleSendPrompt();
                        }
                      }}
                      placeholder={
                        !activeModel
                          ? "Choose a model below"
                          : blocked
                            ? "Review the action above"
                            : "Ask a question or tell me what to do…"
                      }
                      className="focus-ring block max-h-[20vh] min-h-11 w-full resize-none rounded-md px-2 py-2 text-[14px] leading-5 text-fg placeholder:text-muted"
                    />
                    <div className="mt-1 flex min-w-0 flex-wrap items-center gap-1.5">
                      <button
                        className="focus-ring rounded-md p-2 text-muted hover:bg-hover hover:text-fg"
                        aria-label="Show connected apps"
                        aria-expanded={showApps}
                        title="Connected apps"
                        onClick={() => setShowApps((v) => !v)}
                      >
                        <Plus size={16} />
                      </button>
                      {modelPicker}
                      <label className="inline-flex h-7 items-center gap-1 rounded-[6px] border border-border bg-surface px-2 text-[11px] text-muted">
                        <Brain size={12} />
                        <span>Reasoning</span>
                        <select
                          aria-label="Reasoning level"
                          value={reasoningEffort}
                          disabled={isStreaming}
                          onChange={(e) =>
                            setReasoningEffort(e.target.value as ReasoningEffort)
                          }
                          className="focus-ring bg-transparent font-medium text-fg"
                        >
                          <option value="auto">Auto</option>
                          <option value="off">Off</option>
                          <option value="low">Low</option>
                          <option value="medium">Medium</option>
                          <option value="high">High</option>
                        </select>
                      </label>
                      <div
                        className="inline-flex h-7 items-center gap-2 rounded-[6px] border border-border bg-surface px-2 font-mono text-[11px] text-muted"
                        title={`Estimated prompt tokens: ~${estimatedContextTokens.toLocaleString()} of ${contextLimit.toLocaleString()} window (per-turn history cap 6.0k tokens)`}
                      >
                        <span>
                          Context ~{formatCompactTokens(estimatedContextTokens)} / {formatCompactTokens(contextLimit)} ({contextPct}%)
                        </span>
                        <span className="h-1.5 w-12 overflow-hidden rounded-full bg-track">
                          <span
                            className={`block h-full ${
                              contextPct >= 90
                                ? "bg-red"
                                : contextPct >= 75
                                  ? "bg-amber"
                                  : "bg-primary"
                            }`}
                            style={{ width: `${Math.max(4, contextPct)}%` }}
                          />
                        </span>
                      </div>
                      <button
                        aria-label="Send message"
                        title="Send message"
                        disabled={
                          isStreaming ||
                          blocked ||
                          !activeModel ||
                          !prompt.trim()
                        }
                        onClick={() => handleSendPrompt()}
                        className="focus-ring ml-auto shrink-0 rounded-lg bg-primary p-2 text-primary-fg hover:bg-primary-hover disabled:bg-track disabled:text-muted"
                      >
                        <ArrowUp size={16} />
                      </button>
                    </div>
                  </div>
                </div>
              </main>
              {showApps && (
                <AppTopologyView
                  compact
                  onChange={setApps}
                  onClose={() => setShowApps(false)}
                  onSuggest={suggest}
                />
              )}
            </div>
          )}
        </div>
      </div>

      <ModelSettingsModal
        isOpen={isSettingsOpen}
        onClose={() => {
          setIsSettingsOpen(false);
          void invoke<ModelRecord[]>("cmd_list_models")
            .then((rows) => {
              setModels(rows);
              if (!activeMissionId && !activeModel)
                setActiveModel(rows.find(isUsableModel) ?? null);
            })
            .catch(() => {});
        }}
        initialView={settingsInitialView}
      />
    </div>
  );
};
