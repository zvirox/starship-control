import { Fragment, useMemo, type ReactNode } from "react";
import { sanitizeMarkdownText } from "../../lib/sanitize.js";

// All text stays in React nodes. No HTML injection, remote images or executable URLs.
function inline(text: string) {
  return text.split(/(\x60[^\x60\n]+\x60|\*\*[^*\n]+\*\*)/g).map((part, i) => {
    if (i % 2 === 0) return part;
    return part.startsWith("**") ? (
      <strong key={i}>{part.slice(2, -2)}</strong>
    ) : (
      <code
        key={i}
        className="rounded bg-surface-2 px-1 py-0.5 font-mono text-[13px]"
      >
        {part.slice(1, -1)}
      </code>
    );
  });
}

function blocks(text: string) {
  const nodes: ReactNode[] = [];
  const rows = text.split(/\r?\n/);
  for (let i = 0; i < rows.length;) {
    const line = rows[i++];
    if (!line.trim()) continue;
    if (line.startsWith("\x60\x60\x60")) {
      const code = [];
      while (i < rows.length && !rows[i].startsWith("\x60\x60\x60"))
        code.push(rows[i++]);
      i++;
      nodes.push(
        <pre
          key={i}
          className="max-w-full overflow-x-auto rounded-lg border border-border bg-surface-2 p-3 text-[13px]"
        >
          <code>{code.join("\n")}</code>
        </pre>,
      );
      continue;
    }
    const head = line.match(/^#{1,6}\s+(.+)/);
    if (head) {
      nodes.push(
        <h3 key={i} className="font-semibold text-[15px]">
          {inline(head[1])}
        </h3>,
      );
      continue;
    }
    const list = line.match(/^\s*(\d+\.|[-*+])\s+/);
    if (list) {
      const numbered = list[1].endsWith(".");
      const Tag = numbered ? "ol" : "ul";
      const prefix = numbered ? /^\s*\d+\.\s+/ : /^\s*[-*+]\s+/;
      const items = [line];
      while (i < rows.length && prefix.test(rows[i])) items.push(rows[i++]);
      nodes.push(
        <Tag
          key={i}
          start={numbered ? parseInt(list[1], 10) : undefined}
          className={numbered ? "list-decimal pl-6" : "list-disc pl-6"}
        >
          {items.map((item, j) => (
            <li key={j}>{inline(item.replace(prefix, ""))}</li>
          ))}
        </Tag>,
      );
      continue;
    }
    nodes.push(
      <Fragment key={i}>
        <p className="whitespace-pre-wrap">{inline(line)}</p>
      </Fragment>,
    );
  }
  return nodes;
}

export function SanitizedMarkdown({
  content,
  className = "",
}: {
  content: string;
  className?: string;
}) {
  const children = useMemo(
    () =>
      blocks(
        sanitizeMarkdownText(content.replace(/<\/?untrusted_context>/g, "")),
      ),
    [content],
  );
  return (
    <div
      className={`min-w-0 space-y-2.5 leading-relaxed [overflow-wrap:anywhere] ${className}`}
    >
      {children}
    </div>
  );
}
