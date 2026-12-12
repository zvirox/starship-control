import React, { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { CheckCircle2, XCircle, MinusCircle, RefreshCw } from "lucide-react";
import { LinearButton } from "../linear";
import type { DiagnosticCheck } from "../../types/ipc";

export const DiagnosticsView: React.FC = () => {
  const [checks, setChecks] = useState<DiagnosticCheck[]>([]);
  const [running, setRunning] = useState(false);
  const [ranAt, setRanAt] = useState<string | null>(null);

  const runAll = async () => {
    setRunning(true);
    try {
      const results = await invoke<DiagnosticCheck[]>("cmd_diagnostics_run_all");
      setChecks(results);
      setRanAt(new Date().toLocaleTimeString());
      // Let the first-run checklist (17.53) mark this step from a real run.
      window.dispatchEvent(new CustomEvent("starship:diagnostics-ran"));
    } catch (err) {
      console.warn("Diagnostics failed:", err);
    } finally {
      setRunning(false);
    }
  };

  const passCount = checks.filter((c) => c.status === "pass").length;
  const failCount = checks.filter((c) => c.status === "fail").length;

  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center justify-between">
        <div>
          <h3 className="text-[14px] font-semibold text-[var(--text)]">Diagnostics</h3>
          <p className="text-[12px] text-[var(--text-muted)] mt-0.5">
            Real checks against your system. Nothing is simulated.
          </p>
        </div>
        <LinearButton variant="secondary" onClick={runAll} disabled={running} className="gap-2">
          <RefreshCw className={`size-3.5 ${running ? "animate-spin" : ""}`} />
          {running ? "Running…" : "Run all checks"}
        </LinearButton>
      </div>

      {ranAt && (
        <p className="text-[12px] text-[var(--text-muted)]">
          {passCount} passed · {failCount} failed · {checks.length} total · {ranAt}
        </p>
      )}

      <div className="flex flex-col gap-2">
        {checks.map((check) => (
          <div
            key={check.id}
            className="flex items-start gap-3 rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface)] p-3"
          >
            {check.status === "pass" ? (
              <CheckCircle2 className="size-4 shrink-0 text-[var(--sky)]" />
            ) : check.status === "fail" ? (
              <XCircle className="size-4 shrink-0 text-[var(--red)]" />
            ) : (
              <MinusCircle className="size-4 shrink-0 text-[var(--text-faint)]" />
            )}
            <div className="min-w-0">
              <div className="text-[13px] font-medium text-[var(--text)]">{check.name}</div>
              <div className="text-[12px] text-[var(--text-muted)] break-words">{check.reason}</div>
              {check.fixHint ? (
                <div className="text-[12px] text-[var(--primary-text)] mt-0.5">Fix: {check.fixHint}</div>
              ) : null}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
};