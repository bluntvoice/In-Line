import {afterEach,describe,expect,it,vi} from "vitest";
import {readFileSync} from "node:fs";
import {confirmAction} from "./confirm-action";

function harness(){
  const nodes=Array.from({length:5},()=>({
    setAttribute:vi.fn(),append:vi.fn(),focus:vi.fn(),showModal:vi.fn(),close:vi.fn(),remove:vi.fn(),
    open:true,isConnected:true,onclick:vi.fn(),oncancel:vi.fn(),onclose:vi.fn(),textContent:""
  }));
  const [dialog,message,,cancel,accept]=nodes;
  let index=0;
  vi.stubGlobal("document",{body:{append:vi.fn()},createElement:()=>nodes[index++]});
  return {dialog,message,cancel,accept};
}
afterEach(()=>vi.unstubAllGlobals());

describe("in-app confirmation",()=>{
  it.each([
    ["App.tsx",3],
    ["components/SettingsPanel.tsx",4],
    ["components/McpSecuritySetting.tsx",2],
    ["components/TaskDetail.tsx",4],
    ["components/TaskForm.tsx",1]
  ] as const)("guards each sensitive action in %s with an awaited decision",(file,count)=>{
    const source=readFileSync("src/"+file,"utf8");
    expect(source).not.toMatch(/window\s*\.\s*confirm\s*\(/);
    expect(source.match(/\bconfirmAction\s*\(/g)).toHaveLength(count);
    expect(source.match(/!\s*await\s+confirmAction\s*\([^;]*?\)\s*\)\s*return\s*;/g)).toHaveLength(count);
  });
  it("waits for a trusted affirmative click, focuses cancel and refuses overlap",async()=>{
    const {dialog,message,cancel,accept}=harness();
    const answer=confirmAction("删除 <b>记录</b>？","确认删除");
    expect(message.textContent).toBe("删除 <b>记录</b>？");
    expect(cancel.focus).toHaveBeenCalledOnce();
    expect(await confirmAction("第二次","继续")).toBe(false);
    accept.onclick({isTrusted:true});
    expect(await answer).toBe(true);
    expect(dialog.remove).toHaveBeenCalledOnce();
  });
  it.each(["cancel","escape","close","untrusted","detached","error"])("stops on %s",async mode=>{
    const {dialog,cancel,accept}=harness();
    if(mode==="error")dialog.showModal.mockImplementation(()=>{throw new Error("not available");});
    const answer=confirmAction("是否继续？","继续");
    if(mode==="cancel")cancel.onclick();
    if(mode==="escape")dialog.oncancel();
    if(mode==="close")dialog.onclose();
    if(mode==="untrusted")accept.onclick({isTrusted:false});
    if(mode==="detached"){dialog.isConnected=false;accept.onclick({isTrusted:true});}
    expect(await answer).toBe(false);
    expect(dialog.remove).toHaveBeenCalledOnce();
  });
});
