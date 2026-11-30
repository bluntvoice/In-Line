import { useEffect, useState } from "react";
import { api } from "../api";
import { ContactAssociationForm, type SelectionAction } from "./contact-association-form";

export function useContactAssociationEnabled() {
  const [enabled, setEnabled] = useState(true);
  useEffect(() => {
    let active = true;
    const unsubscribe = api.observeContactAssociationEnabled(value => {
      if (active) setEnabled(value);
    });
    return () => {
      active = false;
      unsubscribe();
    };
  }, []);
  return [enabled, setEnabled] as const;
}

export function useContactAssociationForm(
  initialContacts: string[],
  initialDepartments: string[],
  source: "manual" | "original" | "inherited",
) {
  const [enabled] = useContactAssociationEnabled();
  const [form] = useState(() => new ContactAssociationForm(
    initialContacts, initialDepartments, source, enabled,
  ));
  const [current, setCurrent] = useState(() => form.snapshot());
  const publish = () => setCurrent(form.snapshot());

  useEffect(() => {
    form.mount();
    return () => form.close();
  }, [form]);

  useEffect(() => {
    form.configure(enabled);
    setCurrent(form.snapshot());
  }, [form, enabled]);

  return {
    ...current,
    changeContact(action: SelectionAction) {
      const lookup = form.changeContact(action);
      publish();
      if (lookup) {
        void api.suggestContactDepartments(lookup.contact).then(
          suggestion => { if (form.receive(lookup, suggestion)) publish(); },
          () => { form.receive(lookup); },
        );
      }
    },
    changeDepartment(action: SelectionAction) {
      form.changeDepartment(action);
      publish();
    },
    removeOption(kind: "department" | "contact", name: string) {
      form.removeOption(kind, name);
      publish();
    },
    beginSave: () => form.beginSave(),
    finishSave: () => form.finishSave(),
    cancel: () => form.close(),
  };
}
