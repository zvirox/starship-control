import React, { useMemo, useRef, useState } from "react";
import {
  Check,
  ChevronDown,
  Cpu,
  Search,
  Star,
  X,
  RefreshCw,
  Plus,
} from "lucide-react";
import type { ModelRecord } from "../../types/ipc";
import { formatModelPrice, isModelFree } from "./ModelControlView";

export interface ModelPickerProps {
  disabled?: boolean;
  models: ModelRecord[];
  activeModel: ModelRecord | null;
  onSelect: (model: ModelRecord) => void;
  onRefresh: () => void;
  onOpenSettings: () => void;
  onToggleFavorite: (model: ModelRecord) => void;
}

const GROUP_LABELS: Record<string, string> = {
  local_gguf: "Local",
  cloud_openrouter: "OpenRouter",
  cloud_openai: "OpenAI",
  cloud_anthropic: "Anthropic",
  cloud_gemini: "Gemini",
};

const PAGE_SIZE = 50;

/// Searchable, grouped model selector. Large catalogs are windowed: only the
/// first N matching rows render until the list is scrolled near the bottom.
export const ModelPicker: React.FC<ModelPickerProps> = ({
  models,
  disabled,
  activeModel,
  onSelect,
  onRefresh,
  onOpenSettings,
  onToggleFavorite,
}) => {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [priceFilter, setPriceFilter] = useState<"all" | "free" | "paid" | "local">("all");
  const [sortBy, setSortBy] = useState<"default" | "free_first" | "price_asc" | "context_desc">("default");
  const [visible, setVisible] = useState(PAGE_SIZE);
  const dialog = useRef<HTMLDialogElement>(null);
  React.useEffect(() => {
    if (open) dialog.current?.showModal();
    else dialog.current?.close();
  }, [open]);
  const listRef = useRef<HTMLDivElement>(null);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const byFilter = models.filter((m) => {
      if (priceFilter === "local" && m.provider_type !== "local_gguf") return false;
      if (priceFilter === "free" && !isModelFree(m)) return false;
      if (priceFilter === "paid" && (m.provider_type === "local_gguf" || isModelFree(m))) {
        return false;
      }
      return true;
    });
    const matched = q
      ? byFilter.filter(
          (m) =>
            m.id.toLowerCase().includes(q) || m.name.toLowerCase().includes(q),
        )
      : byFilter;
    const ordered = [...matched];
    ordered.sort((a, b) => {
      const favDiff = Number(b.is_favorite) - Number(a.is_favorite);
      if (sortBy === "free_first") {
        const fa = isModelFree(a) ? 0 : a.provider_type === "local_gguf" ? 1 : 2;
        const fb = isModelFree(b) ? 0 : b.provider_type === "local_gguf" ? 1 : 2;
        return favDiff || fa - fb || a.input_price - b.input_price || a.name.localeCompare(b.name);
      }
      if (sortBy === "price_asc") {
        return favDiff || a.input_price - b.input_price || a.output_price - b.output_price || a.name.localeCompare(b.name);
      }
      if (sortBy === "context_desc") {
        return favDiff || b.context_window - a.context_window || a.name.localeCompare(b.name);
      }
      return favDiff;
    });
    return ordered;
  }, [models, query, priceFilter, sortBy]);

  const shown = filtered.slice(0, visible);
  const favorites = shown.filter((m) => m.is_favorite);
  const rest = shown.filter((m) => !m.is_favorite);

  const groups = useMemo(() => {
    const byProvider = new Map<string, ModelRecord[]>();
    for (const model of rest) {
      const key = model.provider_type;
      byProvider.set(key, [...(byProvider.get(key) ?? []), model]);
    }
    return [...byProvider.entries()];
  }, [rest]);

  const handleScroll = () => {
    const element = listRef.current;
    if (!element) return;
    if (element.scrollHeight - element.scrollTop - element.clientHeight < 80) {
      setVisible((count) => count + PAGE_SIZE);
    }
  };

  const choose = (model: ModelRecord) => {
    onSelect(model);
    setOpen(false);
    setQuery("");
  };

  const row = (model: ModelRecord) => {
    const notDownloaded =
      model.provider_type === "local_gguf" && model.download_status !== "ready";
    return (
      <div
        key={model.id}
        className={`flex items-center gap-2 rounded-[6px] px-2 py-1.5 text-[12px] transition-colors duration-150 ${
          activeModel?.id === model.id
            ? "bg-[var(--tint-blue)] text-[var(--accent-blue)]"
            : "text-[var(--text-muted)] hover:bg-[var(--bg-surface-2)] hover:text-[var(--text)]"
        }`}
      >
        <button
          type="button"
          disabled={notDownloaded}
          title={
            notDownloaded
              ? "Not downloaded — use the Models tab to download it"
              : undefined
          }
          className="flex min-w-0 flex-1 items-center justify-between gap-2 text-left focus-ring cursor-pointer disabled:opacity-50"
          onClick={() => choose(model)}
        >
          <span className="flex min-w-0 items-center gap-1.5">
            {activeModel?.id === model.id && (
              <Check className="size-3 shrink-0" strokeWidth={2} />
            )}
            <span className="truncate font-medium">{model.name}</span>
            {notDownloaded && (
              <span className="text-[10px] text-[var(--text-faint)]">
                Not downloaded
              </span>
            )}
          </span>
          <span className="flex shrink-0 items-center gap-1.5 font-mono text-[11px] text-muted">
            <span>{formatModelPrice(model)}</span>
            {model.supports_tools && <span>· App tools</span>}
          </span>
        </button>
        <button
          type="button"
          className="shrink-0 rounded p-0.5 focus-ring cursor-pointer"
          title={model.is_favorite ? "Unpin model" : "Pin model"}
          onClick={() => onToggleFavorite(model)}
        >
          <Star
            className={`size-3 ${model.is_favorite ? "fill-[var(--accent-amber)] text-[var(--accent-amber)]" : ""}`}
            strokeWidth={1.75}
          />
        </button>
      </div>
    );
  };

  return (
    <div className="relative min-w-0">
      <button
        type="button"
        onClick={() => setOpen((value) => !value)}
        className="max-w-full h-7 flex items-center gap-2 rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] px-2.5 text-[12px] text-[var(--text)] hover:border-[var(--border-strong)] transition-colors duration-150 focus-ring cursor-pointer"
        aria-label="Choose a model"
        disabled={disabled}
      >
        <Cpu
          className="size-3.5 text-[var(--accent-blue)]"
          strokeWidth={1.75}
        />
        <span className="font-medium truncate max-w-44">
          {activeModel?.name || "Select model"}
        </span>
        <ChevronDown
          className="size-3.5 text-[var(--text-muted)]"
          strokeWidth={1.75}
        />
      </button>

      {open && (
        <dialog
          ref={dialog}
          aria-label="Choose a model"
          onCancel={() => setOpen(false)}
          className="m-auto w-[600px] max-w-[90vw] rounded-xl border border-border-strong bg-surface p-3 text-fg shadow-card backdrop:bg-scrim"
        >
          <div className="mb-2 flex items-center gap-2">
            <div className="relative flex-1">
              <Search
                className="absolute left-2 top-2 size-3.5 text-[var(--text-muted)]"
                strokeWidth={1.75}
              />
              <input
                autoFocus
                value={query}
                onChange={(event) => {
                  setQuery(event.target.value);
                  setVisible(PAGE_SIZE);
                }}
                aria-label="Search models"
                placeholder="Search models…"
                className="h-7 w-full rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] pl-7 pr-2 text-[12px] text-[var(--text)] focus-ring"
              />
            </div>
            <button
              type="button"
              onClick={onRefresh}
              className="rounded-[6px] border border-[var(--border)] p-1.5 text-[var(--text-muted)] hover:text-[var(--text)] focus-ring cursor-pointer"
              title="Refresh models"
            >
              <RefreshCw className="size-3.5" strokeWidth={1.75} />
            </button>
            <button
              className="focus-ring rounded p-1.5 hover:bg-hover"
              aria-label="Close model picker"
              onClick={() => setOpen(false)}
            >
              <X size={16} />
            </button>
          </div>

          <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
            <div className="inline-flex rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] p-0.5 text-[11px]">
              {(
                [
                  { id: "all", label: "All" },
                  { id: "free", label: "Free" },
                  { id: "paid", label: "Paid" },
                  { id: "local", label: "Local" },
                ] as const
              ).map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => {
                    setPriceFilter(tab.id);
                    setVisible(PAGE_SIZE);
                  }}
                  className={`rounded-[4px] px-2 py-0.5 transition-colors cursor-pointer focus-ring ${
                    priceFilter === tab.id
                      ? "bg-[var(--bg-surface)] text-[var(--text)] font-medium"
                      : "text-[var(--text-muted)] hover:text-[var(--text)]"
                  }`}
                >
                  {tab.label}
                </button>
              ))}
            </div>
            <select
              aria-label="Sort model picker"
              value={sortBy}
              onChange={(e) => {
                setSortBy(e.target.value as typeof sortBy);
                setVisible(PAGE_SIZE);
              }}
              className="rounded-[6px] border border-[var(--border)] bg-[var(--bg-surface-2)] px-2 py-0.5 text-[11px] text-[var(--text)] focus-ring"
            >
              <option value="default">Sort: Favorites first</option>
              <option value="free_first">Sort: Free first</option>
              <option value="price_asc">Sort: Price low → high</option>
              <option value="context_desc">Sort: Largest context</option>
            </select>
          </div>

          <div
            ref={listRef}
            onScroll={handleScroll}
            className="max-h-[55vh] overflow-y-auto"
          >
            {favorites.length > 0 && (
              <div className="mb-1">
                <div className="px-2 py-1 text-[11px] font-medium uppercase tracking-wider text-[var(--text-faint)]">
                  Favorites
                </div>
                {favorites.map(row)}
              </div>
            )}
            {groups.map(([provider, entries]) => (
              <div key={provider} className="mb-1">
                <div className="px-2 py-1 text-[11px] font-medium uppercase tracking-wider text-[var(--text-faint)]">
                  {GROUP_LABELS[provider] ?? provider}
                </div>
                {entries.map(row)}
              </div>
            ))}
            {shown.length < filtered.length && (
              <div className="px-2 py-1 text-center text-[11px] text-[var(--text-faint)]">
                Showing {shown.length} of {filtered.length} — scroll for more
              </div>
            )}
            {filtered.length === 0 && (
              <div className="px-2 py-3 text-center text-[12px] text-[var(--text-muted)]">
                No models match.
              </div>
            )}
          </div>

          <button
            type="button"
            onClick={() => {
              setOpen(false);
              onOpenSettings();
            }}
            className="mt-2 flex w-full items-center gap-2 rounded-[6px] border border-[var(--border)] px-2 py-1.5 text-left text-[12px] text-[var(--text-muted)] hover:text-[var(--text)] focus-ring cursor-pointer"
          >
            <Plus className="size-3.5" strokeWidth={1.75} />
            Set up a model
          </button>
        </dialog>
      )}
    </div>
  );
};
