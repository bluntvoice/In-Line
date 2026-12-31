import { Fragment } from "react";
import { parseRemoteChangelog } from "../lib/remote-changelog";
import type { ChangelogBlock, ChangelogInline } from "../lib/version-changelog";

function InlineText({ content }: { content: ChangelogInline[] }) {
  return content.map((piece, index) => {
    if (piece.kind === "break") return <br key={index}/>;
    if (piece.kind === "strong") return <strong key={index}>{piece.text}</strong>;
    return <Fragment key={index}>{piece.text}</Fragment>;
  });
}

function ChangelogBlocks({ blocks }: { blocks: ChangelogBlock[] }) {
  return blocks.map((block, index) => {
    if (block.kind === "heading") {
      const Heading = `h${block.level}` as const;
      return <Heading key={index}><InlineText content={block.content}/></Heading>;
    }
    if (block.kind === "paragraph") return <p key={index}><InlineText content={block.content}/></p>;
    const items = block.items.map((item, itemIndex) => <li key={itemIndex}><ChangelogBlocks blocks={item}/></li>);
    return block.start === null ? <ul key={index}>{items}</ul> : <ol key={index} start={block.start}>{items}</ol>;
  });
}

export function RemoteChangelog({ remoteVersion, releaseNotes }: { remoteVersion: string; releaseNotes?: string | null }) {
  const blocks = parseRemoteChangelog(releaseNotes);
  return <section className="about-changelog remote-changelog" aria-labelledby="remote-changelog-heading">
    <h2 id="remote-changelog-heading">发现新版本 v{remoteVersion} · 更新日志</h2>
    {blocks.length ? <ChangelogBlocks blocks={blocks}/> : <p>该版本暂未提供更新说明。</p>}
  </section>;
}

export default function AboutChangelog({ version }: { version: string }) {
  if (version !== __VERSION_CHANGELOG__.version) return null;
  return <section className="about-changelog" aria-labelledby="about-changelog-heading">
    <h2 id="about-changelog-heading">更新日志</h2>
    <ChangelogBlocks blocks={__VERSION_CHANGELOG__.blocks}/>
  </section>;
}
