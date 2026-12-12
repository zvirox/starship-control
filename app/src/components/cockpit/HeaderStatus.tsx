import React from "react";
import type {
  HealthState,
  ModelRecord,
  ProviderInfo,
} from "../../types/ipc";

/**
 * Header status (task 17.52): every value shown here is measured live —
 * the selected model, its provider's last persisted connection-test verdict
 * (migration 0013), the `mcp_ready` app count from the topology scan, and
 * the health governor state. Unknowns render as `—`/“unavailable”, never as
 * an invented success.
 */
export interface HeaderStatusData {
  modelName: string | null;
  providerLabel: string | null;
  /** `✓` passed, `✗` failed, `—` never tested / not applicable. */
  testMark: "✓" | "✗" | "—";
  testTitle: string;
  appsReady: number | null;
  healthState: HealthState | null;
}

const PROVIDER_TYPE_TO_ID: Record<string, string> = {
  cloud_openai: "openai",
  cloud_openrouter: "openrouter",
  cloud_anthropic: "anthropic",
  cloud_gemini: "gemini",
};

export function headerStatusFor(
  model: ModelRecord | null,
  providers: ProviderInfo[],
  appsReady: number | null,
  healthState: HealthState | null,
): HeaderStatusData {
  if (!model) {
    return {
      modelName: null,
      providerLabel: "No model selected",
      testMark: "—",
      testTitle: "No model selected",
      appsReady,
      healthState,
    };
  }

  if (model.provider_type === "local_gguf") {
    return {
      modelName: model.name || model.id,
      providerLabel: "Local GGUF",
      testMark: "—",
      testTitle: "Local model — no provider connection test",
      appsReady,
      healthState,
    };
  }

  const providerId =
    model.provider_id ?? PROVIDER_TYPE_TO_ID[model.provider_type] ?? null;
  const provider = providerId
    ? (providers.find((p) => p.providerId === providerId) ?? null)
    : null;

  if (!provider) {
    return {
      modelName: model.name || model.id,
      providerLabel: providerId ?? model.provider_type,
      testMark: "—",
      testTitle: "Provider not configured — add an API key in Settings",
      appsReady,
      healthState,
    };
  }

  const testMark =
    provider.lastTestOk === true
      ? "✓"
      : provider.lastTestOk === false
        ? "✗"
        : "—";
  const testTitle =
    provider.lastTestOk === null
      ? `${provider.displayName}: not tested yet`
      : `${provider.displayName}: last test ${
          provider.lastTestOk ? "passed" : "failed"
        }${provider.lastTestAt ? ` at ${provider.lastTestAt}` : ""}`;

  return {
    modelName: model.name || model.id,
    providerLabel: provider.displayName,
    testMark,
    testTitle,
    appsReady,
    healthState,
  };
}

export interface HeaderStatusProps {
  data: HeaderStatusData;
}

export const HeaderStatus: React.FC<HeaderStatusProps> = ({ data }) => {
  const appsLabel =
    data.appsReady === null
      ? "Apps …"
      : `${data.appsReady} app${data.appsReady === 1 ? "" : "s"} ready`;
  const healthLabel = data.healthState ?? "unavailable";

  return (
    <div
      className="flex items-center gap-2 text-[11px] text-[var(--text-muted)]"
      aria-label={`Selected model ${data.modelName ?? "none"}, ${data.testTitle}, ${appsLabel}, health ${healthLabel}`}
    >
      <span className="max-w-44 truncate font-medium text-[var(--text)]">
        {data.modelName ?? "No model selected"}
      </span>
      {data.providerLabel && (
        <span className="hidden xl:inline" title={data.testTitle}>
          {data.providerLabel}{" "}
          <span
            aria-hidden="true"
            className={
              data.testMark === "✓"
                ? "text-[var(--accent-green)]"
                : data.testMark === "✗"
                  ? "text-[var(--accent-red)]"
                  : "text-[var(--text-faint)]"
            }
          >
            {data.testMark}
          </span>
        </span>
      )}
      <span className="h-3 w-px bg-[var(--border)]" aria-hidden="true" />
      <span title="Apps classified mcp_ready by the last topology scan">
        {appsLabel}
      </span>
      <span className="h-3 w-px bg-[var(--border)]" aria-hidden="true" />
      <span title="Health governor state">Health: {healthLabel}</span>
    </div>
  );
};
