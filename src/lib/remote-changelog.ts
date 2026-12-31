import type { ChangelogBlock, ChangelogInline } from "./version-changelog";

function inline(line: string): ChangelogInline[] {
  // Unsupported markup stays literal, including any emphasis inside it.
  const plain: ChangelogInline[] = [{ kind: "text", text: line }];
  if (/[<>\[\]`|]/.test(line)) return plain;
  const parts = line.split("**");
  if (parts.length % 2 === 0) return plain;
  const content: ChangelogInline[] = [];
  for (const [i, text] of parts.entries()) {
    if (i % 2 && !text.trim()) return plain;
    if (text) content.push({ kind: i % 2 ? "strong" : "text", text });
  }
  return content;
}

export function parseRemoteChangelog(notes?: string | null): ChangelogBlock[] {
  if (typeof notes !== "string") return [];
  const blocks: ChangelogBlock[] = [];
  let separated = true;
  let fence = "";
  for (const raw of notes.split(/\r\n?|\n/)) {
    const line = raw.trim();
    if (!line) {
      separated = true;
      continue;
    }
    const marker = /^(```|~~~)/.exec(line)?.[1];
    const literal = Boolean(fence || marker);
    if (marker) fence = fence === marker ? "" : fence || marker;
    const heading = !literal && /^(#{1,6})\s+(.+)$/.exec(line);
    const item = !literal && /^(?:[-*+]|(\d{1,9})[.)])\s+(.+)$/.exec(line);
    const last = separated ? undefined : blocks.at(-1);
    if (heading) {
      const levels = [3, 3, 3, 4, 5, 6, 6] as const;
      blocks.push({ kind: "heading", level: levels[heading[1].length], content: inline(heading[2]) });
    } else if (item) {
      const start = item[1] ? Number(item[1]) : null;
      const entry: ChangelogBlock[] = [{ kind: "paragraph", content: inline(item[2]) }];
      if (last?.kind === "list" && (last.start === null) === (start === null)) {
        last.items.push(entry);
      } else {
        blocks.push({ kind: "list", start, items: [entry] });
      }
    } else {
      const content: ChangelogInline[] = literal ? [{ kind: "text", text: raw }] : inline(line);
      if (last?.kind === "paragraph") last.content.push({ kind: "break" }, ...content);
      else blocks.push({ kind: "paragraph", content });
    }
    separated = false;
  }
  return blocks;
}
