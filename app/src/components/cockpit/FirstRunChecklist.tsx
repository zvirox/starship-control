import React from "react";
import { CheckCircle2, MinusCircle, X } from "lucide-react";
import { LinearButton } from "../linear";

/**
 * First-run checklist (task 17.53). Every step is derived from measured
 * state — a downloaded/selected model, a configured provider key, the live
 * topology scan, and a diagnostics run completed this session — so the
 * checklist never claims setup that has not actually happened.
 */
export interface FirstRunFacts {
  hasUsableModel: boolean;
  hasProviderKey: boolean;
  /** Apps found by the topology scan (classification != not_installed). */
  appsFound: number | null;
  appsReady: number | null;
  diagnosticsRan: boolean;
}

export interface FirstRunStep {
  id: "model" | "apps" | "diagnostics";
  title: string;
  detail: string;
  done: boolean;
}

export function firstRunSteps(facts: FirstRunFacts): FirstRunStep[] {
  const modelDone = facts.hasUsableModel || facts.hasProviderKey;
  return [
    {
      id: "model",
      title: "Choose a model or add an API key",
      detail: modelDone
        ? facts.hasUsableModel
          ? "A model is selected and ready to chat."
          : "An enabled provider key is configured."
        : "Chat needs a model: download a GGUF in Models, or add a provider API key in Settings.",
      done: modelDone,
    },
    {
      id: "apps",
      title: "Discover your apps",
      detail:
        facts.appsFound === null
          ? "Scanning for installed Zvirox apps…"
          : facts.appsFound === 0
            ? "No Zvirox apps found on this machine yet. Install one, then press Rescan in Connected Apps."
            : `${facts.appsFound} app(s) found${
                facts.appsReady !== null
                  ? `, ${facts.appsReady} ready for MCP`
                  : ""
              }.`,
      done: facts.appsFound !== null && facts.appsFound > 0,
    },
    {
      id: "diagnostics",
      title: "Run Diagnostics",
      detail: facts.diagnosticsRan
        ? "Diagnostics ran this session — check Settings → Diagnostics for the detailed rows."
        : "Settings → Diagnostics runs real checks (database, apps, providers, local model, health) and names the cause of any failure.",
      done: facts.diagnosticsRan,
    },
  ];
}

export function firstRunComplete(facts: FirstRunFacts): boolean {
  return firstRunSteps(facts).every((s) => s.done);
}

export interface FirstRunChecklistProps {
  facts: FirstRunFacts;
  onOpenModels: () => void;
  onOpenSettings: () => void;
  onOpenApps: () => void;
  onOpenDiagnostics: () => void;
  onDismiss: () => void;
}

export const FirstRunChecklist: React.FC<FirstRunChecklistProps> = ({
  facts,
  onOpenModels,
  onOpenSettings,
  onOpenApps,
  onOpenDiagnostics,
  onDismiss,
}) => {
  const steps = firstRunSteps(facts);
  const actionFor = (id: FirstRunStep["id"]) => {
    switch (id) {
      case "model":
        return (
          <>
            <LinearButton variant="secondary" size="sm" onClick={onOpenModels}>
              Open Models
            </LinearButton>
            <LinearButton
              variant="secondary"
              size="sm"
              onClick={onOpenSettings}
            >
              Add API key
            </LinearButton>
          </>
        );
      case "apps":
        return (
          <LinearButton variant="secondary" size="sm" onClick={onOpenApps}>
            Open Connected Apps
          </LinearButton>
        );
      case "diagnostics":
        return (
          <LinearButton
            variant="secondary"
            size="sm"
            onClick={onOpenDiagnostics}
          >
            Open Diagnostics
          </LinearButton>
        );
    }
  };

  return (
    <section
      aria-label="First-run setup checklist"
      className="mx-4 mt-3 rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface)] p-4"
    >
      <div className="flex items-start justify-between gap-3">
        <div>
          <h2 className="text-[14px] font-semibold text-[var(--text)]">
            Get set up
          </h2>
          <p className="mt-0.5 text-[12px] text-[var(--text-muted)]">
            Three steps, each checked against your real system state.
          </p>
        </div>
        <button
          type="button"
          onClick={onDismiss}
          aria-label="Dismiss setup checklist"
          title="Dismiss"
          className="inline-flex size-7 shrink-0 items-center justify-center rounded-[6px] text-[var(--text-muted)] hover:text-[var(--text)] hover:bg-[var(--bg-surface-2)] transition-colors duration-150 ease-out focus-ring cursor-pointer"
        >
          <X className="size-3.5" strokeWidth={1.75} aria-hidden="true" />
        </button>
      </div>

      <ol className="mt-3 flex flex-col gap-2">
        {steps.map((step) => (
          <li
            key={step.id}
            className="flex flex-wrap items-start gap-3 rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] p-3"
          >
            {step.done ? (
              <CheckCircle2 className="size-4 shrink-0 text-[var(--sky)]" />
            ) : (
              <MinusCircle className="size-4 shrink-0 text-[var(--text-faint)]" />
            )}
            <div className="min-w-0 flex-1">
              <div className="text-[13px] font-medium text-[var(--text)]">
                {step.title}
              </div>
              <div className="text-[12px] break-words text-[var(--text-muted)]">
                {step.detail}
              </div>
            </div>
            {!step.done && (
              <div className="flex shrink-0 gap-2">{actionFor(step.id)}</div>
            )}
          </li>
        ))}
      </ol>
    </section>
  );
};
