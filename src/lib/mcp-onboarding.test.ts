import {describe,expect,it} from "vitest";
import {canPrepare,groupMcpClients,initialMcpIdentity,reusableMcpClients,type McpClient} from "./mcp-onboarding";

describe("existing MCP identity selection",()=>{
  const client=(id:string,kind="codex",revoked=false):McpClient=>({id,name:id,kind,revoked,permissions:{regularRead:true,fullRead:false,write:false},scope:{departments:["A"],taskTypes:["T"]}});
  it("groups all client kinds by revocation and preserves their order",()=>{
    const cli=client("cli","cli"),old=client("old","codex",true),active=client("active"),oldCli=client("old-cli","cli",true);
    expect(groupMcpClients([cli,old,active,oldCli])).toEqual({active:[cli,active],revoked:[old,oldCli]});
    expect(groupMcpClients([])).toEqual({active:[],revoked:[]});
  });
  it("reuses a sole active Codex identity without choosing CLI or revoked identities",()=>{
    const clients=[client("active"),client("revoked","codex",true),client("cli","cli")];
    expect(reusableMcpClients(clients).map(c=>c.id)).toEqual(["active"]);
    expect(initialMcpIdentity(clients)).toBe("active");
  });
  it("recommends only active identities for the selected MCP host",()=>{
    const clients=[client("C"),client("A","antigravity"),client("old","antigravity",true),client("shell","cli")];
    expect(reusableMcpClients(clients,"antigravity").map(c=>c.id)).toEqual(["A"]);
    expect(initialMcpIdentity(clients,"codex")).toBe("C");
    expect(initialMcpIdentity(clients,"antigravity")).toBe("A");
    expect(initialMcpIdentity([client("C")],"antigravity")).toBe("new");
    clients.push(client("B","antigravity"));
    expect(initialMcpIdentity(clients,"antigravity")).toBe("");
    expect(initialMcpIdentity(clients)).toBe("C");
  });
  it("requires disambiguation when more than one active identity exists",()=>{
    expect(initialMcpIdentity([client("A"),client("B")])).toBe("");
    expect(initialMcpIdentity([client("revoked","codex",true)])).toBe("new");
  });
});

describe("first client authorization",()=>{
  it("allows a supported authorization adapter before current-session verification",()=>{
    expect(canPrepare({id:"codex",label:"Codex",available:false,authorizationAvailable:true,status:"当前会话待验证"},false)).toBe(true);
  });
  it("keeps unavailable adapters and busy operations disabled",()=>{
    const preset={id:"codex",label:"Codex",available:false,authorizationAvailable:true,status:"当前会话待验证"};
    expect(canPrepare(preset,true)).toBe(false);
    expect(canPrepare({...preset,authorizationAvailable:false},false)).toBe(false);
    expect(canPrepare(undefined,false)).toBe(false);
  });
  it("does not infer authorization support from verified availability when explicitly denied",()=>{
    expect(canPrepare({id:"codex",label:"Codex",available:true,authorizationAvailable:false,status:"不可授权"},false)).toBe(false);
  });
  it("keeps older unsupported presets disabled",()=>{
    expect(canPrepare({id:"codex",label:"Codex",available:false,status:"待验证"},false)).toBe(false);
  });
});
