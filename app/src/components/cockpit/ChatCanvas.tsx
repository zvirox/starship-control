import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  ArrowDown,
  AppWindow,
  Video,
  Check,
  Copy,
  MessageSquare,
} from "lucide-react";
import { SanitizedMarkdown } from "../common/SanitizedMarkdown";
import type {
  MissionMessageRecord,
  TokenStreamEvent,
  ThoughtStreamEvent,
  StreamFinishedEvent,
  StreamErrorEvent,
} from "../../types/ipc";

export function chatError(error: unknown) {
  const message = (error as { userMessage?: string })?.userMessage;
  return message || "Something went wrong. Try again or check your settings.";
}

// Keep listeners mounted in the cockpit while the user switches pages.
// The first reply can arrive before the send command returns a message ID.
export function useChatStream() {
  const [pending, setPending] = useState<{ id: number; text: string } | null>(
    null,
  );
  const [completed, setCompleted] = useState<StreamFinishedEvent | null>(null);
  const [reply, setReply] = useState("");
  const [thought, setThought] = useState("");
  const [error, setError] = useState<{ id: number; text: string } | null>(null);
  const [revision, refresh] = useState(0);
  const current = useRef<number | null>(null);
  const ready = useRef<Promise<unknown>>(Promise.resolve());
  const reload = useCallback(() => refresh((n) => n + 1), []);
  const finish = useCallback(
    (id: number, message?: string) => {
      current.current = null;
      setPending(null);
      setReply("");
      setThought("");
      setError(message ? { id, text: message } : null);
      reload();
    },
    [reload],
  );
  useEffect(() => {
    let disposed = false;
    const matches = (id: number) => !disposed && id === current.current;
    const subs = [
      listen<TokenStreamEvent>("evt://token/stream", ({ payload }) => {
        if (matches(payload.missionId))
          setReply((prev) => prev + payload.chunk);
      }),
      listen<ThoughtStreamEvent>("evt://thought/stream", ({ payload }) => {
        if (matches(payload.missionId))
          setThought((prev) => prev + payload.thoughtChunk);
      }),
      listen<StreamFinishedEvent>("evt://stream/finished", ({ payload }) => {
        if (matches(payload.missionId)) {
          setCompleted(payload);
          finish(payload.missionId);
        }
      }),
      listen<StreamErrorEvent>("evt://stream/error", ({ payload }) => {
        if (matches(payload.missionId))
          finish(payload.missionId, payload.message);
      }),
    ];
    ready.current = Promise.all(subs);
    void ready.current.catch(() => {});
    return () => {
      disposed = true;
      subs.forEach((p) => void p.then((stop) => stop()).catch(() => {}));
    };
  }, [finish]);
  const begin = async (id: number, text: string) => {
    await ready.current;
    current.current = id;
    setCompleted(null);
    setPending({ id, text });
    setReply("");
    setThought("");
    setError(null);
  };
  return { pending, completed, reply, thought, error, revision, reload, begin, finish };
}

function CopyReply({ text }: { text: string }) {
  const [label, setLabel] = useState("Copy reply");
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(text);
          setLabel("Copied");
        } catch {
          setLabel("Select the text to copy it");
        }
        setTimeout(() => setLabel("Copy reply"), 2200);
      }}
      className="focus-ring mt-1 flex items-center gap-1.5 rounded p-1 text-xs text-muted hover:bg-hover hover:text-fg"
    >
      {label === "Copied" ? <Check size={14} /> : <Copy size={14} />}
      {label !== "Copy reply" && label}
    </button>
  );
}

interface ChatCanvasProps {
  missionId: number;
  stream: ReturnType<typeof useChatStream>;
  onSelectSuggestion: (text: string) => void;
  onMessagesLoaded?: (messages: MissionMessageRecord[]) => void;
  children?: ReactNode;
}

export function ChatCanvas({
  missionId,
  stream,
  onSelectSuggestion,
  onMessagesLoaded,
  children,
}: ChatCanvasProps) {
  const [messages, setMessages] = useState<MissionMessageRecord[]>([]);
  const [loadError, setLoadError] = useState("");
  const [away, setAway] = useState(false);
  const viewport = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  const layout = useRef({ width: 0, height: 0 });
  const completed =
    stream.completed?.missionId === missionId &&
    !messages.some((m) => m.id === stream.completed?.messageId)
      ? stream.completed
      : null;
  const pending = stream.pending?.id === missionId ? stream.pending : null;
  const error = stream.error?.id === missionId ? stream.error.text : loadError;
  useEffect(() => {
    let stale = false;
    if (missionId)
      void invoke<MissionMessageRecord[]>("cmd_mission_list_messages", {
        missionId,
      })
        .then((rows) => {
          if (!stale) {
            const visible = rows.filter((m) => m.role !== "tool" && m.content.trim());
            setMessages(visible);
            onMessagesLoaded?.(rows);
            setLoadError("");
          }
        })
        .catch(() => {
          if (!stale) setLoadError("Couldn’t load this conversation.");
        });
    return () => {
      stale = true;
    };
  }, [missionId, stream.revision]);

  const jump = useCallback(() => {
    const el = viewport.current;
    if (el) {
      layout.current = { width: el.clientWidth, height: el.clientHeight };
      el.scrollTop = el.scrollHeight;
    }
    follow.current = true;
    setAway(false);
  }, []);
  useLayoutEffect(() => {
    if (pending) jump();
  }, [pending, jump]);
  useLayoutEffect(() => {
    if (follow.current) jump();
  }, [messages, completed, stream.reply, error, children, jump]);
  useLayoutEffect(() => {
    const el = viewport.current;
    if (!el) return;
    const observer = new ResizeObserver(() => {
      if (follow.current) jump();
    });
    observer.observe(el);
    if (el.firstElementChild) observer.observe(el.firstElementChild);
    return () => observer.disconnect();
  }, [jump]);

  const last = messages.at(-1);
  const showPrompt =
    pending && !(last?.role === "user" && last.content === pending.text);
  return (
    <div className="relative min-h-0 min-w-0 flex-1">
      <div
        ref={viewport}
        role="region"
        aria-label="Conversation"
        tabIndex={0}
        className="absolute inset-0 [overflow-anchor:none] overflow-y-auto overscroll-contain px-6 focus-ring"
        onScroll={(e) => {
          const el = e.currentTarget;
          if (
            follow.current &&
            (layout.current.width !== el.clientWidth ||
              layout.current.height !== el.clientHeight)
          ) {
            jump();
            return;
          }
          follow.current =
            el.scrollHeight - el.scrollTop - el.clientHeight < 48;
          setAway(!follow.current);
        }}
      >
        <div className="mx-auto flex min-h-full w-full max-w-[760px] flex-col gap-6 py-7 text-[14px] leading-6 select-text [overflow-wrap:anywhere]">
          {!messages.length &&
            !pending &&
            !completed &&
            !error &&
            !children && (
              <div className="m-auto flex flex-col items-center gap-5 text-center">
                <MessageSquare className="text-primary-text" size={26} />
                <h2 className="text-xl font-semibold tracking-tight">
                  What can I help with?
                </h2>
                <div className="flex flex-wrap justify-center gap-2">
                  {[
                    "List connected apps",
                    "Record my screen for 30 seconds",
                  ].map((item, i) => (
                    <button
                      key={item}
                      className="focus-ring flex items-center gap-2 rounded-lg border border-border px-3 py-1.5 text-[13px] text-muted hover:bg-hover hover:text-fg"
                      onClick={() => onSelectSuggestion(item)}
                    >
                      {i === 0 ? <AppWindow size={15} /> : <Video size={15} />}
                      {item}
                    </button>
                  ))}
                </div>
              </div>
            )}
          {messages.map((m) =>
            m.role === "user" ? (
              <p
                key={m.id}
                className="ml-auto max-w-[85%] rounded-xl bg-surface-2 px-4 py-2.5 whitespace-pre-wrap"
              >
                {m.content}
              </p>
            ) : (
              <article key={m.id} className="min-w-0">
                {m.thought_process && m.thought_process.trim() && (
                  <details className="mb-2 rounded-lg border border-border bg-surface-2 px-3 py-2 text-[12px] text-muted">
                    <summary className="cursor-pointer select-none font-medium text-fg">
                      Reasoning trace
                    </summary>
                    <div className="mt-2 whitespace-pre-wrap font-mono text-[12px] leading-5">
                      {m.thought_process}
                    </div>
                  </details>
                )}
                <SanitizedMarkdown content={m.content} />
                <CopyReply text={m.content} />
              </article>
            ),
          )}
          {showPrompt && (
            <p className="ml-auto max-w-[85%] rounded-xl bg-surface-2 px-4 py-2.5 whitespace-pre-wrap">
              {pending.text}
            </p>
          )}
          {pending && (
            <div className="space-y-2">
              {stream.thought && (
                <details open className="rounded-lg border border-border bg-surface-2 px-3 py-2 text-[12px] text-muted">
                  <summary className="cursor-pointer select-none font-medium text-fg">
                    Reasoning…
                  </summary>
                  <div className="mt-2 whitespace-pre-wrap font-mono text-[12px] leading-5">
                    {stream.thought}
                  </div>
                </details>
              )}
              {stream.reply ? (
                <SanitizedMarkdown content={stream.reply} />
              ) : !stream.thought ? (
                <p role="status" className="text-muted">
                  Thinking…
                </p>
              ) : null}
            </div>
          )}
          {completed && (
            <div className="space-y-2">
              {completed.thought && completed.thought.trim() && (
                <details className="rounded-lg border border-border bg-surface-2 px-3 py-2 text-[12px] text-muted">
                  <summary className="cursor-pointer select-none font-medium text-fg">
                    Reasoning trace
                  </summary>
                  <div className="mt-2 whitespace-pre-wrap font-mono text-[12px] leading-5">
                    {completed.thought}
                  </div>
                </details>
              )}
              <SanitizedMarkdown content={completed.content} />
            </div>
          )}
          {error && (
            <p role="alert" className="text-red-text">
              {error}
            </p>
          )}
          {children}
        </div>
      </div>
      {away && (
        <button
          type="button"
          onClick={jump}
          aria-label="Jump to latest reply"
          className="focus-ring absolute bottom-2 left-1/2 flex -translate-x-1/2 items-center gap-2 rounded-full border border-border-strong bg-surface px-3 py-1.5 text-xs shadow-card hover:bg-hover"
        >
          <ArrowDown size={14} />
          Latest reply
        </button>
      )}
    </div>
  );
}
