export interface ContactSuggestion {
  receipt: string | null;
  departments: string[];
}

export interface ContactPauseRequest {
  receipt: string;
  department: string;
}

export type SelectionAction = { kind: "add" | "remove"; name: string };
type RetainedSource = "manual" | "original" | "inherited";

interface DepartmentSelection {
  retained?: RetainedSource;
  automatic: Map<string, string>;
}

export interface ContactLookup {
  contact: string;
  request: symbol;
}

interface AssociationSnapshot {
  contacts: string[];
  departments: string[];
  automaticDepartments: string[];
  pauses: ContactPauseRequest[];
}

export const MAX_FORM_SELECTIONS = 10;

export class ContactAssociationForm {
  private readonly contacts: Set<string>;
  private readonly departments = new Map<string, DepartmentSelection>();
  private readonly pending = new Map<string, symbol>();
  private readonly suppressed = new Set<string>();
  private readonly pauses = new Map<string, ContactPauseRequest>();
  private enabled: boolean;
  private closed = false;
  private saving = false;

  constructor(contacts: string[], departments: string[], initial: RetainedSource, enabled: boolean) {
    this.contacts = new Set(contacts);
    this.enabled = enabled;
    for (const department of departments) {
      this.departments.set(department, { retained: initial, automatic: new Map() });
    }
  }

  snapshot(): AssociationSnapshot {
    return {
      contacts: [...this.contacts],
      departments: [...this.departments.keys()],
      automaticDepartments: [...this.departments]
        .filter(([, selection]) => !selection.retained && selection.automatic.size > 0)
        .map(([department]) => department),
      pauses: [...this.pauses.values()],
    };
  }

  configure(enabled: boolean) {
    if (this.enabled === enabled) return;
    this.enabled = enabled;
    this.pending.clear();
    if (!enabled) {
      for (const selection of this.departments.values()) {
        selection.retained ??= "manual";
        selection.automatic.clear();
      }
    }
  }

  changeContact({ kind, name }: SelectionAction): ContactLookup | undefined {
    if (this.closed || this.saving) return;
    if (kind === "remove") {
      this.contacts.delete(name);
      this.pending.delete(name);
      if (this.enabled) {
        for (const [department, selection] of this.departments) {
          if (selection.automatic.delete(name) && !selection.retained && !selection.automatic.size) {
            this.departments.delete(department);
          }
        }
      }
      return;
    }
    if (this.contacts.has(name) || this.contacts.size >= MAX_FORM_SELECTIONS) return;
    this.contacts.add(name);
    if (!this.enabled) return;
    const request = Symbol();
    this.pending.set(name, request);
    return { contact: name, request };
  }

  changeDepartment({ kind, name }: SelectionAction) {
    if (this.closed || this.saving) return;
    if (kind === "add") {
      const existing = this.departments.get(name);
      if (existing) {
        existing.retained ??= "manual";
      } else if (this.departments.size < MAX_FORM_SELECTIONS) {
        this.departments.set(name, { retained: "manual", automatic: new Map() });
      }
      return;
    }
    const selection = this.departments.get(name);
    if (!selection) return;
    this.departments.delete(name);
    this.suppressed.add(name);
    if (!this.enabled) return;
    for (const [contact, receipt] of selection.automatic) {
      this.pauses.set(JSON.stringify([contact, name]), { receipt, department: name });
    }
  }

  removeOption(kind: "department" | "contact", name: string) {
    if (kind === "contact") {
      this.pending.delete(name);
      // A selected chip keeps its current value. Option removal itself is not a
      // chip removal, and the domain layer already resets the affected epochs.
      return;
    }
    this.suppressed.add(name);
    const selection = this.departments.get(name);
    if (selection && !selection.retained) this.departments.delete(name);
  }

  receive({ contact, request }: ContactLookup, suggestion?: ContactSuggestion) {
    if (this.pending.get(contact) !== request) return false;
    this.pending.delete(contact);
    if (this.closed || this.saving || !this.enabled || !suggestion?.receipt) return false;
    let appended = false;
    for (const department of suggestion.departments) {
      if (this.suppressed.has(department)) continue;
      const existing = this.departments.get(department);
      if (existing) {
        if (!existing.retained) existing.automatic.set(contact, suggestion.receipt);
      } else if (this.departments.size < MAX_FORM_SELECTIONS) {
        this.departments.set(department, { automatic: new Map([[contact, suggestion.receipt]]) });
        appended = true;
      }
    }
    return appended;
  }

  beginSave() {
    if (this.closed || this.saving) return;
    this.saving = true;
    this.pending.clear();
    return this.snapshot();
  }

  finishSave() {
    this.saving = false;
  }

  close() {
    this.closed = true;
    this.pending.clear();
  }

  mount() {
    this.closed = false;
  }
}
