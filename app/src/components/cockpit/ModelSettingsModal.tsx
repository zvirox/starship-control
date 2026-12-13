import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Check, Key, Shield, Cloud, AlertCircle } from "lucide-react";
import { LinearButton, LinearDialog } from "../linear";
import { DiagnosticsView } from "./DiagnosticsView";
import { EngineConsoleView } from "./EngineConsoleView";
import type {
  ProviderConfigPayload,
  ProviderInfo,
  ProviderTestResponse,
  ModelIdTestResponse,
} from "../../types/ipc";

export interface ModelSettingsModalProps {
  isOpen: boolean;
  onClose: () => void;
  /** Section to open when the dialog appears (e.g. first-run checklist). */
  initialView?: "providers" | "diagnostics" | "engine";
}

export const ModelSettingsModal: React.FC<ModelSettingsModalProps> = ({ isOpen, onClose, initialView }) => {
  const [provider, setProvider] = useState<"anthropic" | "openai" | "gemini" | "openrouter">("anthropic");
  const [apiKey, setApiKey] = useState("");
  const [httpReferer, setHttpReferer] = useState("");
  const [xTitle, setXTitle] = useState("");
  const [baseUrl, setBaseUrl] = useState("https://api.anthropic.com/v1");
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [testResult, setTestResult] = useState<ProviderTestResponse | null>(null);
  const [verifiedAt, setVerifiedAt] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [manualModelId, setManualModelId] = useState("");
  const [manualResult, setManualResult] = useState<ModelIdTestResponse | null>(null);
  const [view, setView] = useState<"providers" | "diagnostics" | "engine">("providers");

  const syncFromProvider = (
    p: typeof provider,
    list: ProviderInfo[],
  ) => {
    const saved = list.find((item) => item.providerId === p);
    const defaultUrl =
      p === "anthropic"
        ? "https://api.anthropic.com/v1"
        : p === "openai"
          ? "https://api.openai.com/v1"
          : p === "gemini"
            ? "https://generativelanguage.googleapis.com/v1beta"
            : "https://openrouter.ai/api/v1";
    setBaseUrl(saved?.baseUrl || defaultUrl);
    setHttpReferer(saved?.httpReferer ?? "");
    setXTitle(saved?.xTitle ?? "");
  };

  useEffect(() => {
    if (!isOpen) return;
    if (initialView) setView(initialView);
    invoke<ProviderInfo[]>("cmd_provider_list")
      .then((list) => {
        setProviders(list);
        const currentHasKey = list.some(
          (item) => item.providerId === provider && item.hasKey,
        );
        const preferred = !currentHasKey
          ? list.find(
              (item) =>
                item.hasKey &&
                ["openrouter", "anthropic", "openai", "gemini"].includes(
                  item.providerId,
                ),
            )
          : undefined;
        const target = (preferred?.providerId ?? provider) as typeof provider;
        if (preferred) setProvider(target);
        syncFromProvider(target, list);
      })
      .catch((e: unknown) => console.warn("Provider list failed:", e));
  }, [isOpen]);

  if (!isOpen) return null;

  const handleProviderChange = (p: typeof provider) => {
    setProvider(p);
    setStatusMsg(null);
    setTestResult(null);
    setVerifiedAt(null);
    setApiKey("");
    syncFromProvider(p, providers);
  };

  const handleSave = async () => {
    setSaving(true);
    setStatusMsg(null);
    try {
      const payload: ProviderConfigPayload = {
        providerId: provider,
        displayName:
          provider === "anthropic"
            ? "Anthropic Claude"
            : provider === "openai"
            ? "OpenAI"
            : provider === "gemini"
            ? "Google Gemini"
            : "OpenRouter",
        baseUrl,
        apiKey: apiKey ? apiKey : undefined,
        isEnabled: true,
        httpReferer: httpReferer || undefined,
        xTitle: xTitle || undefined,
      };

      await invoke("cmd_provider_config_set", { payload });
      setApiKey("");
      setProviders(await invoke<ProviderInfo[]>("cmd_provider_list"));
      setStatusMsg("Key saved ✓ — checking connection…");
      const result = await invoke<ProviderTestResponse>(
        "cmd_provider_test_connection",
        { payload: { providerId: provider } },
      );
      setTestResult(result);
      setVerifiedAt(new Date().toLocaleTimeString());
      setStatusMsg(
        result.ok
          ? `Key saved ✓ — ${result.modelCount} models loaded`
          : `Key saved ✓ — test failed: ${result.message}`,
      );
    } catch (e) {
      setStatusMsg(`Failed to save configuration: ${String(e)}`);
    } finally {
      setSaving(false);
    }
  };

  const runTest = async () => {
    setTesting(true);
    try {
      const result = await invoke<ProviderTestResponse>(
        "cmd_provider_test_connection",
        { payload: { providerId: provider } },
      );
      setTestResult(result);
      setVerifiedAt(new Date().toLocaleTimeString());
      setStatusMsg(
        result.ok
          ? `${provider}: ${result.modelCount} models loaded (${result.latencyMs} ms)`
          : `${provider}: ${result.message}`,
      );
    } catch (e) {
      setStatusMsg(`Failed to test connection: ${String(e)}`);
    } finally {
      setTesting(false);
    }
  };

  const validateModelId = async () => {
    if (!manualModelId.trim()) return;
    setTesting(true);
    try {
      const result = await invoke<ModelIdTestResponse>("cmd_model_test_id", {
        payload: { providerId: provider, modelId: manualModelId.trim() },
      });
      setManualResult(result);
      if (result.ok) {
        setStatusMsg(`${manualModelId.trim()} validated and added to the picker.`);
        setManualModelId("");
      } else {
        setStatusMsg(result.message);
      }
    } catch (e) {
      setStatusMsg(`Failed to validate model id: ${String(e)}`);
    } finally {
      setTesting(false);
    }
  };

  const fetchModels = async () => {
    setTesting(true);
    try {
      const response = await invoke<{ modelCount?: number; models?: unknown[] }>(
        "cmd_provider_refresh_models",
        { payload: { providerId: provider } },
      );
      const count = response.models?.length ?? 0;
      setStatusMsg(`${provider}: ${count} models loaded`);
      setVerifiedAt(new Date().toLocaleTimeString());
    } catch (e) {
      setStatusMsg(`Failed to fetch models: ${String(e)}`);
    } finally {
      setTesting(false);
    }
  };

  const selectedProvider = providers.find(
    (candidate) => candidate.providerId === provider,
  );
  const hasKey = selectedProvider?.hasKey ?? false;
  const savedProviders = providers.filter((item) => item.hasKey);
  const verifiedDisplay =
    verifiedAt ??
    (selectedProvider?.lastTestAt
      ? new Date(selectedProvider.lastTestAt).toLocaleString()
      : "never");

  const isStatusError = statusMsg?.startsWith("Failed") ?? false;

  return (
    <LinearDialog
      open={isOpen}
      onClose={onClose}
      title="Model settings"
      icon={<Cloud className="size-4 text-[var(--text-muted)]" strokeWidth={1.75} />}
      footer={
        <>
          <span className="font-mono text-[12px] text-[var(--text-muted)]">
            Keys are stored on this computer
          </span>
          <div className="flex items-center gap-2">
            <LinearButton variant="secondary" size="sm" onClick={onClose}>
              Cancel
            </LinearButton>
            <LinearButton
              variant="primary"
              size="sm"
              disabled={saving}
              onClick={handleSave}
            >
              <Check className="size-3.5" strokeWidth={1.75} />
              <span>{saving ? "Saving" : "Save configuration"}</span>
            </LinearButton>
          </div>
        </>
      }
    >
      <div className="space-y-4">
        <div className="grid grid-cols-3 gap-1 rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] p-1">
          {(["providers", "diagnostics", "engine"] as const).map((v) => (
            <button
              key={v}
              type="button"
              onClick={() => setView(v)}
              className={`rounded-[4px] py-1.5 text-[12px] transition-colors duration-150 focus-ring cursor-pointer ${
                view === v
                  ? "border border-[var(--border-strong)] bg-[var(--bg-surface)] text-[var(--text)] font-medium"
                  : "border border-transparent text-[var(--text-muted)] hover:text-[var(--text)]"
              }`}
            >
              {v === "providers" ? "Online models" : v === "diagnostics" ? "Diagnostics" : "On this computer"}
            </button>
          ))}
        </div>

        {view === "providers" ? (
          <>
        {savedProviders.length > 0 && (
          <div className="space-y-1.5 rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] p-2.5 text-[12px]">
            <div className="font-medium text-[var(--text-muted)]">
              Saved API configurations ({savedProviders.length})
            </div>
            <div className="flex flex-wrap gap-1.5">
              {savedProviders.map((item) => (
                <button
                  key={item.providerId}
                  type="button"
                  onClick={() => handleProviderChange(item.providerId as typeof provider)}
                  className={`inline-flex items-center gap-1.5 rounded-[5px] border px-2 py-1 font-mono text-[11px] transition-colors cursor-pointer focus-ring ${
                    provider === item.providerId
                      ? "border-[var(--border-strong)] bg-[var(--bg-surface)] text-[var(--text)] font-medium"
                      : "border-[var(--border)] bg-[var(--bg-app)] text-[var(--text-muted)] hover:text-[var(--text)]"
                  }`}
                >
                  <span>{item.displayName}</span>
                  {item.keyPreview && (
                    <span className="text-[var(--text-faint)]">· {item.keyPreview}</span>
                  )}
                </button>
              ))}
            </div>
          </div>
        )}

        <div className="grid grid-cols-4 gap-1 rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] p-1">
          {[
            { id: "anthropic", label: "Anthropic" },
            { id: "openai", label: "OpenAI" },
            { id: "gemini", label: "Gemini" },
            { id: "openrouter", label: "OpenRouter" },
          ].map((tab) => (
            <button
              key={tab.id}
              type="button"
              onClick={() => handleProviderChange(tab.id as typeof provider)}
              className={`rounded-[4px] py-1.5 text-[12px] transition-colors duration-150 focus-ring cursor-pointer ${
                provider === tab.id
                  ? "border border-[var(--border-strong)] bg-[var(--bg-surface)] text-[var(--text)] font-medium"
                  : "border border-transparent text-[var(--text-muted)] hover:text-[var(--text)]"
              }`}
            >
              {tab.label}
            </button>
          ))}
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2 rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] px-3 py-2 text-[12px]">
          <span className="text-[var(--text-muted)]">
            {hasKey
              ? `Key saved (${selectedProvider?.keyPreview ?? "stored"}) ✓`
              : "No key stored"}{" "}
            · last verified {verifiedDisplay}
          </span>
          <div className="flex items-center gap-2">
            <LinearButton variant="secondary" size="sm" disabled={testing} onClick={runTest}>
              Test connection
            </LinearButton>
            <LinearButton variant="secondary" size="sm" disabled={testing || !hasKey} onClick={fetchModels}>
              Fetch models
            </LinearButton>
          </div>
        </div>
        {testResult && (
          <div className="text-[12px] text-[var(--text-muted)]">
            {testResult.ok
              ? `${testResult.modelCount} models · ${testResult.latencyMs} ms`
              : `Failed: ${testResult.errorCode ?? testResult.message}`}
          </div>
        )}

        <div className="space-y-2 rounded-[6px] border border-[var(--border)] p-3 text-[12px]">
          <div className="font-medium text-[var(--text)]">Use a model id manually</div>
          <div className="flex items-center gap-2">
            <input
              type="text"
              value={manualModelId}
              onChange={(event) => setManualModelId(event.target.value)}
              placeholder="provider/model-id"
              className="min-w-0 flex-1 rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] px-3 py-2 font-mono text-[12px] text-[var(--text)] placeholder:text-[var(--text-faint)] focus-ring"
            />
            <LinearButton
              variant="secondary"
              size="sm"
              disabled={testing || !hasKey || !manualModelId.trim()}
              onClick={validateModelId}
            >
              Validate id
            </LinearButton>
          </div>
          {manualResult && (
            <div className={manualResult.ok ? "text-[var(--accent-green)]" : "text-[var(--accent-red)]"}>
              {manualResult.ok
                ? `${manualResult.message} · ${manualResult.latencyMs} ms`
                : manualResult.message}
            </div>
          )}
          <p className="text-[var(--text-muted)]">
            We’ll test the model before adding it to your list.
          </p>
        </div>

        <div className="space-y-3 text-[12px]">
          <div>
            <label className="mb-1 block text-[var(--text-muted)] font-medium">
              Base endpoint URL
            </label>
            <input
              type="text"
              value={baseUrl}
              onChange={(e) => setBaseUrl(e.target.value)}
              className="w-full rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] px-3 py-2 font-mono text-[12px] text-[var(--text)] placeholder:text-[var(--text-faint)] focus-ring focus:border-[var(--border-strong)]"
            />
          </div>

          <div className="grid grid-cols-2 gap-2">
            <div>
              <label className="mb-1 block text-[var(--text-muted)] font-medium">
                HTTP-Referer (optional)
              </label>
              <input
                type="text"
                value={httpReferer}
                onChange={(event) => setHttpReferer(event.target.value)}
                placeholder="https://your-app.example"
                className="w-full rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] px-3 py-2 font-mono text-[12px] text-[var(--text)] placeholder:text-[var(--text-faint)] focus-ring"
              />
            </div>
            <div>
              <label className="mb-1 block text-[var(--text-muted)] font-medium">
                X-Title (optional)
              </label>
              <input
                type="text"
                value={xTitle}
                onChange={(event) => setXTitle(event.target.value)}
                placeholder="Starship Control"
                className="w-full rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] px-3 py-2 font-mono text-[12px] text-[var(--text)] placeholder:text-[var(--text-faint)] focus-ring"
              />
            </div>
          </div>

          <div>
            <label className="mb-1 flex items-center justify-between text-[var(--text-muted)] font-medium">
              <span>API key</span>
              <span className="flex items-center gap-1 text-[12px] text-[var(--text-muted)]">
                <Shield className="size-3.5 text-[var(--accent-green)]" strokeWidth={1.75} />
                <span>Protected (0600 SQLite)</span>
              </span>
            </label>
            <div className="relative">
              <Key className="absolute left-3 top-2.5 size-3.5 text-[var(--text-muted)]" strokeWidth={1.75} />
              <input
                type="password"
                value={apiKey}
                onChange={(e) => setApiKey(e.target.value)}
                placeholder={
                  hasKey
                    ? `Saved (${selectedProvider?.keyPreview ?? "stored"}) — leave blank to keep or paste replacement`
                    : "Paste API key"
                }
                className="w-full rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] py-2 pl-9 pr-3 font-mono text-[12px] text-[var(--text)] placeholder:text-[var(--text-faint)] focus-ring focus:border-[var(--border-strong)]"
              />
            </div>
            {hasKey && selectedProvider?.keyPreview && (
              <p className="mt-1 font-mono text-[11px] text-[var(--text-muted)]">
                Active stored key: {selectedProvider.keyPreview} (endpoint: {selectedProvider.baseUrl})
              </p>
            )}
          </div>
        </div>

        {statusMsg && (
          <div
            className={`flex items-center gap-2 rounded-[6px] border p-3 text-[12px] ${
              isStatusError
                ? "border-[var(--accent-red)] bg-[var(--tint-red)] text-[var(--accent-red)]"
                : "border-[var(--border)] bg-[var(--bg-surface-2)] text-[var(--text-muted)]"
            }`}
          >
            <AlertCircle className="size-4 shrink-0" strokeWidth={1.75} />
            <span>{statusMsg}</span>
          </div>
        )}
          </>
        ) : view === "diagnostics" ? (
          <DiagnosticsView />
        ) : (
          <EngineConsoleView />
        )}
      </div>
    </LinearDialog>
  );
};
