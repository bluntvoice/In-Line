import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { selectVersionChangelog } from "./version-changelog";

const source = [
  "## [Unreleased]",
  "Plans",
  "## [0.5.0]",
  "### 安装与升级",
  "",
  "**退出软件**后继续安装。  ",
  "使用同一向导。",
  "",
  "3. 首项",
  "   - 子项",
  "4. 末项",
  "",
  "#### 事项",
  "",
  "保留历史记录。",
  "## [0.4.0] - 2026-09-30",
  "旧版本日志",
].join("\r\n");

describe("bundled version changelog", () => {
  it("parses every user-facing 0.5.0 entry from the repository changelog", () => {
    const markdown = readFileSync("CHANGELOG.md", "utf8");
    const { blocks } = selectVersionChangelog(markdown, "0.5.0", "0.5.0");
    const section = markdown.split("## [0.5.0]")[1].split(/^## /m)[0].trim();
    const groups = ["新增", "优化", "修复"] as const;
    const expected = groups.flatMap(group => {
      const body = section.split(`### ${group}`)[1].split(/^### /m)[0].trim().split(/\r?\n/);
      for (const line of body) expect(line).toMatch(new RegExp(`^- ${group} .+`));
      return [
        { kind: "heading", level: 3, content: [{ kind: "text", text: group }] },
        {
          kind: "list", start: null,
          items: body.map(line => [{ kind: "paragraph", content: [{ kind: "text", text: line.slice(2) }] }]),
        },
      ];
    });
    expect(blocks).toEqual(expected);
  });

  it("selects only the current version with semantic hierarchy, bold, breaks and nested lists", () => {
    expect(selectVersionChangelog(source, "0.5.0", "0.5.0")).toEqual({
      version: "0.5.0",
      blocks: [
        { kind: "heading", level: 3, content: [{ kind: "text", text: "安装与升级" }] },
        { kind: "paragraph", content: [
          { kind: "strong", text: "退出软件" },
          { kind: "text", text: "后继续安装。" },
          { kind: "break" },
          { kind: "text", text: "使用同一向导。" },
        ] },
        { kind: "list", start: 3, items: [
          [
            { kind: "paragraph", content: [{ kind: "text", text: "首项" }] },
            { kind: "list", start: null, items: [[
              { kind: "paragraph", content: [{ kind: "text", text: "子项" }] },
            ]] },
          ],
          [{ kind: "paragraph", content: [{ kind: "text", text: "末项" }] }],
        ] },
        { kind: "heading", level: 4, content: [{ kind: "text", text: "事项" }] },
        { kind: "paragraph", content: [{ kind: "text", text: "保留历史记录。" }] },
      ],
    });
  });

  it("takes another explicitly selected version and keeps paragraph flow", () => {
    const next = "## [0.6.0]\n第一行\n接续\n\n另一段\n";
    expect(selectVersionChangelog(next + source, "0.6.0", "0.6.0").blocks).toEqual([
      { kind: "paragraph", content: [
        { kind: "text", text: "第一行" }, { kind: "text", text: " " }, { kind: "text", text: "接续" },
      ] },
      { kind: "paragraph", content: [{ kind: "text", text: "另一段" }] },
    ]);
  });

  it("requires consistent versions and a single nonempty matching section", () => {
    expect(() => selectVersionChangelog(source, "0.5.0", "0.4.0")).toThrow(/must declare the same version/);
    expect(() => selectVersionChangelog(source, undefined, undefined)).toThrow(/must declare the same version/);
    expect(() => selectVersionChangelog(source, "0.6.0", "0.6.0")).toThrow(/found 0/);
    expect(() => selectVersionChangelog(source + "\n## [v0.5.0]\n重复", "0.5.0", "0.5.0")).toThrow(/found 2/);
    expect(() => selectVersionChangelog("## [0.5.0]\n\n## [0.4.0]", "0.5.0", "0.5.0")).toThrow(/is empty/);
  });

  it.each(["<img src=https://example.test/a>", "[链接](https://example.test)", "https://example.test",
    "正文 **无法闭合", "正文 &amp; 实体", "    缩进代码"])("rejects unsupported markup %s", (body) => {
    expect(() => selectVersionChangelog("## [0.5.0]\n" + body, "0.5.0", "0.5.0")).toThrow(/Unsupported/);
  });
});
