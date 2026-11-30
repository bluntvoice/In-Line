//! Tauri-only contacts and association settings.
use crate::database::{
    contact_state::{PauseIntent, Suggestion},
    Database,
};
use crate::models::{CreateSubtaskInput, LegalTask, TaskInput};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, sync::Mutex};
use tauri::{AppHandle, Emitter, State, WebviewWindow};

pub(super) const SETTING_EVENT: &str = "contact-association-enabled-changed";
const RECEIPTS_PER_WINDOW: usize = 512;

#[derive(Default)]
pub(super) struct AssociationReceipts(Mutex<VecDeque<IssuedSuggestion>>);

struct IssuedSuggestion {
    window: String,
    receipt: String,
    contact: String,
    suggestions: Vec<Suggestion>,
}

#[derive(Serialize)]
pub(super) struct ContactSuggestions {
    receipt: Option<String>,
    departments: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct PauseRequest {
    receipt: String,
    department: String,
}

impl AssociationReceipts {
    fn issue(
        &self,
        window: &str,
        contact: &str,
        suggestions: Vec<Suggestion>,
    ) -> Result<ContactSuggestions, String> {
        let departments = suggestions
            .iter()
            .map(|suggestion| suggestion.department.clone())
            .collect();
        if suggestions.is_empty() {
            return Ok(ContactSuggestions {
                receipt: None,
                departments,
            });
        }
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| "无法登记智能关联建议".to_string())?;
        let receipt: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut issued = self
            .0
            .lock()
            .map_err(|_| "智能关联建议暂不可用".to_string())?;
        if issued.iter().filter(|item| item.window == window).count() >= RECEIPTS_PER_WINDOW {
            if let Some(oldest) = issued.iter().position(|item| item.window == window) {
                issued.remove(oldest);
            }
        }
        issued.push_back(IssuedSuggestion {
            window: window.to_owned(),
            receipt: receipt.clone(),
            contact: contact.to_owned(),
            suggestions,
        });
        Ok(ContactSuggestions {
            receipt: Some(receipt),
            departments,
        })
    }

    fn resolve(&self, window: &str, requests: &[PauseRequest]) -> Vec<PauseIntent> {
        let Ok(issued) = self.0.lock() else {
            return Vec::new();
        };
        requests
            .iter()
            .filter_map(|request| {
                let reply = issued
                    .iter()
                    .find(|reply| reply.window == window && reply.receipt == request.receipt)?;
                let suggestion = reply
                    .suggestions
                    .iter()
                    .find(|suggestion| suggestion.department == request.department)?;
                Some(PauseIntent {
                    contact: reply.contact.clone(),
                    suggestion: suggestion.clone(),
                })
            })
            .collect()
    }
}

fn form_window(window: &WebviewWindow) -> Result<(), String> {
    if matches!(window.label(), "main" | "floating" | "quick-add") {
        Ok(())
    } else {
        Err("请从事项表单使用对接人智能关联".into())
    }
}

#[tauri::command]
pub(super) fn contact_association_enabled(
    window: WebviewWindow,
    db: State<Database>,
) -> Result<bool, String> {
    form_window(&window)?;
    db.association_enabled()
}

#[tauri::command]
pub(super) fn set_contact_association_enabled(
    window: WebviewWindow,
    app: AppHandle,
    db: State<Database>,
    enabled: bool,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在主界面软件设置管理对接人智能关联".into());
    }
    db.set_association_enabled(enabled)?;
    let _ = app.emit(SETTING_EVENT, enabled);
    Ok(())
}

#[tauri::command]
pub(super) async fn suggest_contact_departments(
    window: WebviewWindow,
    db: State<'_, Database>,
    receipts: State<'_, AssociationReceipts>,
    contact: String,
) -> Result<ContactSuggestions, String> {
    form_window(&window)?;
    let database = db.inner().clone();
    let contact = contact.trim().to_owned();
    let name = contact.clone();
    let suggestions =
        tauri::async_runtime::spawn_blocking(move || database.department_suggestions(&name))
            .await
            .map_err(|_| "智能关联建议暂不可用".to_string())??;
    receipts.issue(window.label(), &contact, suggestions)
}

#[tauri::command]
pub(super) fn save_associated_task(
    window: WebviewWindow,
    app: AppHandle,
    db: State<Database>,
    receipts: State<AssociationReceipts>,
    task: TaskInput,
    pauses: Vec<PauseRequest>,
    automatic_departments: Vec<String>,
) -> Result<LegalTask, String> {
    form_window(&window)?;
    let pauses = receipts.resolve(window.label(), &pauses);
    let saved = db.save_gui_association_task(task, &pauses, &automatic_departments)?;
    let _ = crate::emit_change(&app);
    Ok(saved)
}

#[tauri::command]
pub(super) fn create_associated_subtask(
    window: WebviewWindow,
    app: AppHandle,
    db: State<Database>,
    receipts: State<AssociationReceipts>,
    input: CreateSubtaskInput,
    pauses: Vec<PauseRequest>,
    automatic_departments: Vec<String>,
) -> Result<LegalTask, String> {
    form_window(&window)?;
    let pauses = receipts.resolve(window.label(), &pauses);
    let saved = db.create_gui_association_subtask(input, &pauses, &automatic_departments)?;
    let _ = crate::emit_change(&app);
    Ok(saved)
}
