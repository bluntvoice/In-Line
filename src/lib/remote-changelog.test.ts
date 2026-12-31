import { describe, expect, it } from "vitest";
import { parseRemoteChangelog } from "./remote-changelog";

describe("remote release notes", () => {
  it("maps headings and keeps lists and emphasis", () => {
    const blocks = parseRemoteChangelog("## 新增\r\n- 支持**压缩**\n* 自动备份\n### 修复\n3. 导入\n4. 统计");
    expect(blocks).toEqual([
      { kind: "heading", level: 3, content: [{ kind: "text", text: "新增" }] },
      { kind: "list", start: null, items: [
        [{ kind: "paragraph", content: [{ kind: "text", text: "支持" }, { kind: "strong", text: "压缩" }] }],
        [{ kind: "paragraph", content: [{ kind: "text", text: "自动备份" }] }]
      ] },
      { kind: "heading", level: 4, content: [{ kind: "text", text: "修复" }] },
      { kind: "list", start: 3, items: [
        [{ kind: "paragraph", content: [{ kind: "text", text: "导入" }] }],
        [{ kind: "paragraph", content: [{ kind: "text", text: "统计" }] }]
      ] }
    ]);
  });

  it.each(["[链接](javascript:alert(1))", "<img src=x onerror=alert(1)>", "`**代码**`", "| a | b |", "**未闭合"])(
    "leaves unsupported markup as plain text: %s", text => {
      expect(parseRemoteChangelog(text)).toEqual([{ kind: "paragraph", content: [{ kind: "text", text }] }]);
    }
  );

  it("keeps fenced content literal and separates paragraphs", () => {
    const blocks = parseRemoteChangelog("~~~\n# 示例\n- **代码**\n~~~\n\n正文");
    expect(blocks).toHaveLength(2);
    expect(blocks[0]).toMatchObject({ kind: "paragraph", content: expect.arrayContaining([{ kind: "text", text: "- **代码**" }]) });
  });

  it("accepts missing or blank notes", () => {
    for (const input of [null, undefined, "", " \n\t"]) expect(parseRemoteChangelog(input)).toEqual([]);
  });
});
