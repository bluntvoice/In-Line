export type ChangelogInline =
  | { kind: "text" | "strong"; text: string }
  | { kind: "break" };

export type ChangelogBlock =
  | { kind: "heading"; level: 3 | 4 | 5 | 6; content: ChangelogInline[] }
  | { kind: "paragraph"; content: ChangelogInline[] }
  | { kind: "list"; start: number | null; items: ChangelogBlock[][] };

export interface VersionChangelog {
  version: string;
  blocks: ChangelogBlock[];
}

const listMarker = /^([-+*]|\d{1,9}\.) +(\S.*)$/;
const headingMarker = /^(#{3,6}) +(\S.*)$/;
const sectionMarker = /^## +\[(v?[^\]]+)\](?: +-[^\n]+)? *$/;
const versionPattern = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

function unsupported(message: string): never {
  throw new Error(`Unsupported current-version changelog: ${message}`);
}

function readInline(source: string, content: ChangelogInline[]) {
  // Keep content safe to render as text and fail on syntax the app cannot present faithfully.
  if (/[<>\[\]`~]|&(?:#\w+|\w+);|(?:https?:\/\/|www\.)/i.test(source)) {
    unsupported("HTML, links, entities and inline code are outside the supported format");
  }
  const parts = source.split("**");
  if (parts.length % 2 === 0) unsupported("unclosed bold text");
  for (const [index, text] of parts.entries()) {
    if (index % 2 === 1) {
      if (text.trim() !== text || !text || /[*_]/.test(text)) unsupported("invalid bold text");
      content.push({ kind: "strong", text });
    } else if (text) {
      if (/\*|\\|(?:^|\s)_(?=\S)/.test(text)) unsupported("unsupported or unbalanced emphasis");
      content.push({ kind: "text", text });
    }
  }
}

function paragraphContent(lines: string[]) {
  const content: ChangelogInline[] = [];
  for (const [index, line] of lines.entries()) {
    const hardBreak = /(?: {2,}|\\)$/.test(line);
    readInline(line.replace(/\\$/, "").trimEnd(), content);
    if (index < lines.length - 1) {
      content.push(hardBreak ? { kind: "break" } : { kind: "text", text: " " });
    }
  }
  return content;
}

function markerGroup(marker: string) {
  return marker.endsWith(".") ? "." : marker;
}

function parseBlocks(lines: string[], start = 0): ChangelogBlock[] {
  if (start > 8) unsupported("list indentation is too deep");
  const blocks: ChangelogBlock[] = [];
  let index = 0;
  while (index < lines.length) {
    const line = lines[index];
    if (!line.trim()) {
      index++;
      continue;
    }
    const heading = headingMarker.exec(line);
    if (heading) {
      const content: ChangelogInline[] = [];
      readInline(heading[2].trimEnd(), content);
      blocks.push({ kind: "heading", level: heading[1].length as 3 | 4 | 5 | 6, content });
      index++;
      continue;
    }
    const marker = listMarker.exec(line);
    if (marker) {
      const group = markerGroup(marker[1]);
      const items: ChangelogBlock[][] = [];
      while (index < lines.length) {
        const item = listMarker.exec(lines[index]);
        if (!item || markerGroup(item[1]) !== group) break;
        const offset = item[0].length - item[2].length;
        const body = [item[2]];
        index++;
        while (index < lines.length) {
          const next = lines[index];
          if (next.trim() && !next.startsWith(" ".repeat(offset))) break;
          body.push(next.slice(offset));
          index++;
        }
        items.push(parseBlocks(body, start + 1));
      }
      blocks.push({ kind: "list", start: group === "." ? Number.parseInt(marker[1], 10) : null, items });
      continue;
    }
    const paragraph = [];
    while (index < lines.length && lines[index].trim() && !headingMarker.test(lines[index]) && !listMarker.test(lines[index])) {
      const current = lines[index++];
      if (/^\s|^#|^(?:-{3,}|={2,}|_{3,})\s*$/.test(current)) {
        unsupported("use ATX headings, plain paragraphs and explicitly indented list items");
      }
      paragraph.push(current);
    }
    blocks.push({ kind: "paragraph", content: paragraphContent(paragraph) });
  }
  return blocks;
}

export function selectVersionChangelog(source: string, packageVersion: unknown, tauriVersion: unknown): VersionChangelog {
  if (typeof packageVersion !== "string" || !versionPattern.test(packageVersion) || packageVersion !== tauriVersion) {
    throw new Error("Changelog version check failed: package.json and tauri.conf.json must declare the same version");
  }
  const lines = source.replace(/\r\n?/g, "\n").split("\n");
  const matches = lines.flatMap((line, index) => {
    const section = sectionMarker.exec(line)?.[1];
    const version = section?.replace(/^v/, "");
    return version === packageVersion ? [index] : [];
  });
  if (matches.length !== 1) {
    throw new Error(`CHANGELOG.md must contain exactly one ## [${packageVersion}] section; found ${matches.length}`);
  }
  const start = matches[0] + 1;
  const next = lines.findIndex((line, index) => index >= start && /^## +/.test(line));
  const blocks = parseBlocks(lines.slice(start, next === -1 ? lines.length : next));
  if (!blocks.length) throw new Error(`CHANGELOG.md section ${packageVersion} is empty`);
  return { version: packageVersion, blocks };
}
