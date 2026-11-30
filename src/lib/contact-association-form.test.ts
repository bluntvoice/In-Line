import { describe, expect, it } from "vitest";
import { ContactAssociationForm, type ContactLookup } from "./contact-association-form";

const zhang = "张三";
const li = "李四";
const wang = "王五";
const sea = "海运业务部";
const air = "空运业务部";
const risk = "风控部";

function addContact(form: ContactAssociationForm, name: string): ContactLookup {
  const lookup = form.changeContact({ kind: "add", name });
  if (!lookup) throw new Error("Expected a lookup for a new contact");
  return lookup;
}

function fill(form: ContactAssociationForm, contact: string, departments: string[], receipt = contact) {
  return form.receive(addContact(form, contact), { receipt, departments });
}

describe("F4 contact association form", () => {
  it.each(["original", "inherited"] as const)("protects %s departments and does not look up initialized contacts", source => {
    const form = new ContactAssociationForm([zhang], [sea], source, true);
    expect(form.changeContact({ kind: "add", name: zhang })).toBeUndefined();
    expect(form.snapshot().automaticDepartments).toEqual([]);
    fill(form, li, [sea, air]);
    form.changeContact({ kind: "remove", name: li });
    form.changeContact({ kind: "remove", name: zhang });
    expect(form.snapshot()).toEqual({
      contacts: [], departments: [sea], automaticDepartments: [], pauses: [],
    });
  });

  it("retains manual departments and merges shared suggestions across contacts", () => {
    const form = new ContactAssociationForm([], [], "manual", true);
    form.changeDepartment({ kind: "add", name: risk });
    expect(fill(form, zhang, [risk, sea])).toBe(true);
    expect(fill(form, li, [sea, air])).toBe(true);
    expect(fill(form, wang, [])).toBe(false);
    form.changeDepartment({ kind: "add", name: "海外事业部" });
    form.changeContact({ kind: "remove", name: zhang });
    expect(form.snapshot().departments).toEqual([risk, sea, air, "海外事业部"]);
    form.changeContact({ kind: "remove", name: li });
    expect(form.snapshot().departments).toEqual([risk, "海外事业部"]);
    expect(form.snapshot().pauses).toEqual([]);
  });

  it("pauses all actual sources of an explicitly removed automatic department", () => {
    const form = new ContactAssociationForm([], [], "manual", true);
    fill(form, zhang, [sea, air], "first");
    fill(form, li, [sea], "second");
    fill(form, wang, [risk], "unrelated");
    form.changeDepartment({ kind: "remove", name: sea });
    expect(form.snapshot().pauses).toEqual([
      { receipt: "first", department: sea }, { receipt: "second", department: sea },
    ]);
    form.changeContact({ kind: "remove", name: li });
    expect(fill(form, li, [sea], "later")).toBe(false);
    form.changeDepartment({ kind: "add", name: sea });
    expect(form.snapshot().departments).toEqual([air, risk, sea]);
    expect(form.snapshot().automaticDepartments).toEqual([air, risk]);
    expect(form.beginSave()?.pauses).toHaveLength(2);
    form.finishSave();
    expect(form.beginSave()?.pauses).toHaveLength(2);
  });

  it("does not pause a manual-only department or a suggestion from a removed contact", () => {
    const form = new ContactAssociationForm([], [risk], "manual", true);
    fill(form, zhang, [risk, sea]);
    fill(form, li, [sea]);
    form.changeContact({ kind: "remove", name: li });
    form.changeDepartment({ kind: "remove", name: risk });
    form.changeDepartment({ kind: "remove", name: sea });
    expect(form.snapshot().pauses).toEqual([{ receipt: zhang, department: sea }]);
  });

  it("ignores an obsolete response after re-selection, save, close and option deletion", () => {
    const form = new ContactAssociationForm([], [risk], "manual", true);
    const first = addContact(form, zhang);
    form.changeContact({ kind: "remove", name: zhang });
    const second = addContact(form, zhang);
    expect(form.receive(first, { receipt: "old", departments: [sea] })).toBe(false);
    expect(form.receive(second, { receipt: "now", departments: [air] })).toBe(true);
    const duringSave = addContact(form, li);
    expect(form.beginSave()?.departments).toEqual([risk, air]);
    expect(form.receive(duringSave, { receipt: "too late", departments: [sea] })).toBe(false);
    form.finishSave();
    const invalidated = addContact(form, wang);
    form.removeOption("contact", wang);
    expect(form.receive(invalidated, { receipt: "disabled", departments: [sea] })).toBe(false);
    const pending = addContact(form, "赵六");
    form.close();
    expect(form.receive(pending, { receipt: "closed", departments: [sea] })).toBe(false);
    expect(form.beginSave()).toBeUndefined();
  });

  it("preserves the draft when disabled and does not refill old choices when re-enabled", () => {
    const form = new ContactAssociationForm([], [], "manual", true);
    fill(form, zhang, [sea]);
    const pending = addContact(form, li);
    form.configure(false);
    expect(form.receive(pending, { receipt: "stale", departments: [air] })).toBe(false);
    form.changeContact({ kind: "remove", name: zhang });
    expect(form.changeContact({ kind: "add", name: wang })).toBeUndefined();
    expect(form.snapshot().departments).toEqual([sea]);
    expect(form.snapshot().automaticDepartments).toEqual([]);
    form.configure(true);
    expect(form.snapshot().departments).toEqual([sea]);
    expect(fill(form, "赵六", [risk])).toBe(true);
    form.changeContact({ kind: "remove", name: "赵六" });
    expect(form.snapshot().departments).toEqual([sea]);
  });

  it("leaves manual entry available after a lookup failure and enforces the existing limit", () => {
    const depts = Array.from({ length: 9 }, (_, index) => `业务部门 ${index}`);
    const form = new ContactAssociationForm([], depts, "inherited", true);
    expect(form.receive(addContact(form, zhang))).toBe(false);
    expect(fill(form, li, [air, sea])).toBe(true);
    form.changeDepartment({ kind: "add", name: risk });
    expect(form.snapshot().departments).toEqual([...depts, air]);
  });

  it("removes a disabled automatic-only department without creating a pause", () => {
    const form = new ContactAssociationForm([], [risk], "manual", true);
    fill(form, zhang, [air]);
    form.removeOption("department", air);
    expect(form.snapshot().departments).toEqual([risk]);
    expect(form.snapshot().pauses).toEqual([]);
  });
});
