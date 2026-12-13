import React, { useState, useRef } from "react";
import { LinearButton } from "../linear";
import { chatError } from "./ChatCanvas";
import type { PlanStepDetail } from "../../types/ipc";

export interface ActionApprovalCardProps {
  missionId: number;
  step: PlanStepDetail;
  planTitle?: string;
  onApprove: (stepId: number, signatureToken: string) => Promise<void>;
  onReject: (stepId: number, reason: string) => Promise<void>;
  isExecuting?: boolean;
  onShowApps?: () => void;
  needsTrust?: boolean;
}

const APP_NAMES: Record<string, string> = {
  eep: "Easy Edits Pro",
  ssp: "ScreenStudio Pro",
  alp: "Audio Labs Pro",
  nwp: "Net Watch Pro",
  atp: "Agentic Tuneup Pro",
};

export function ActionApprovalCard({
  step,
  onApprove,
  onReject,
  isExecuting,
  onShowApps,
  needsTrust,
}: ActionApprovalCardProps) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [confirmation, setConfirmation] = useState("");
  const dialog = useRef<HTMLDialogElement>(null);
  const destructive = step.riskTier === 3;
  const allowFirst =
    needsTrust &&
    (step.toolName.endsWith(".open_app") ||
      step.toolName === "starship.record_for");
  const locked = busy || isExecuting;
  const decide = async (e: React.MouseEvent, approve: boolean) => {
    if (!e.isTrusted || locked) return;
    if (approve && destructive && confirmation !== "CONFIRM") return;
    dialog.current?.close();
    setBusy(true);
    setError("");
    try {
      if (approve && step.signatureToken)
        await onApprove(step.stepId, step.signatureToken);
      else if (!approve)
        await onReject(step.stepId, "Declined in Starship Control");
    } catch (e) {
      setError(chatError(e));
    } finally {
      setBusy(false);
    }
  };
  const summary =
    step.diffSummary || step.toolName.split(".").at(-1)?.replaceAll("_", " ");
  const args = Object.entries(step.arguments);
  return (
    <section
      aria-label="Review action"
      className="space-y-3 rounded-xl border border-border-strong bg-app p-4 text-[13px] leading-5"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="font-semibold">
          {APP_NAMES[step.appId] ?? step.appId} ·{" "}
          {destructive ? "Permanent change" : "Permission needed"}
        </h3>
        <div className="flex items-center gap-1.5 font-mono text-[11px]">
          <span
            className={`rounded px-2 py-0.5 border ${
              destructive
                ? "border-border bg-chip-red text-red-text"
                : step.riskTier === 2
                  ? "border-border bg-tint-amber text-amber"
                  : "border-border bg-chip-sky text-sky-text"
            }`}
          >
            Tier {step.riskTier} ·{" "}
            {destructive ? "Destructive" : step.riskTier === 2 ? "Mutating" : "Safe"}
          </span>
          <span className="rounded border border-border bg-surface px-2 py-0.5 text-muted">
            {step.toolName}
          </span>
        </div>
      </div>
      <p>{summary}</p>
      {onShowApps && allowFirst && (
        <p className="text-muted">
          Allow Starship to open this app in{" "}
          <button
            type="button"
            onClick={onShowApps}
            className="focus-ring text-primary-text underline"
          >
            Connected Apps
          </button>{" "}
          first.
        </p>
      )}
      {args.length > 0 && step.toolName !== "starship.record_for" && (
        <dl>
          {args.map(([key, value]) => (
            <div className="flex flex-wrap gap-x-3" key={key}>
              <dt className="text-muted">{key.replaceAll("_", " ")}</dt>
              <dd className="whitespace-pre-wrap">
                {typeof value === "string" ? value : JSON.stringify(value)}
              </dd>
            </div>
          ))}
        </dl>
      )}
      {error && (
        <p role="alert" className="text-red-text">
          {error}
        </p>
      )}
      {locked ? (
        <p role="status">Waiting for the app…</p>
      ) : (
        <div className="flex gap-2">
          <LinearButton
            variant="secondary"
            size="sm"
            onClick={(e) => decide(e, false)}
          >
            Decline
          </LinearButton>
          <LinearButton
            variant="primary"
            size="sm"
            disabled={allowFirst || !step.signatureToken}
            onClick={(e) => {
              if (!e.isTrusted) return;
              if (destructive) {
                setConfirmation("");
                dialog.current?.showModal();
              } else void decide(e, true);
            }}
          >
            {destructive ? "Review change…" : "Approve"}
          </LinearButton>
        </div>
      )}
      {destructive && (
        <dialog
          ref={dialog}
          aria-label="Confirm permanent change"
          className="m-auto w-full max-w-md space-y-4 rounded-xl border border-border bg-surface p-5 text-fg backdrop:bg-scrim"
        >
          <p>{summary}</p>
          <label className="block">
            This may be permanent. Type CONFIRM to continue.
            <input
              className="focus-ring mt-2 block w-full rounded border border-border bg-app p-2"
              value={confirmation}
              onChange={(e) => setConfirmation(e.target.value)}
            />
          </label>
          <div className="flex gap-2">
            <LinearButton
              variant="secondary"
              onClick={() => dialog.current?.close()}
            >
              Cancel
            </LinearButton>
            <LinearButton
              variant="primary"
              disabled={confirmation !== "CONFIRM" || locked}
              onClick={(e) => decide(e, true)}
            >
              Approve change
            </LinearButton>
          </div>
        </dialog>
      )}
    </section>
  );
}
