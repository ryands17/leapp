//! The add and edit integration dialog (spec 14.6, design 4.1): alias, portal URL, portal region
//! and the region for new sessions of an AWS SSO integration. The type chooser, the `⊕` of the
//! sidebar and the empty state open it to add; the `Edit` item of the integration menu opens it
//! to edit.

use leapp_core::{Error, Field, IntegrationId, IntegrationUpdate, NewIntegration};
use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit, TextInput};

use super::fields::{FIELD_WIDTH, RegionChoice, field, optional_region_field, region_field};
use crate::{Msg, Ui};

const DIALOG_WIDTH: f32 = 560.0;

/// The text of the none option of the session region select.
const NO_SESSION_REGION: &str = "None (use default region)";

/// The help text under the session region select (design 4.1).
const SESSION_REGION_HELP: &str = "New sessions from a sync get this region. To change existing \
     sessions, use Set region for all sessions.";

/// The fields of the dialog, and whether it is open. It holds no secrets.
#[derive(Debug, Default)]
pub(crate) struct IntegrationForm {
    pub(crate) open: bool,
    /// The integration of an edit. `None`: the form adds a new integration.
    editing: Option<IntegrationId>,
    alias: TextEdit,
    portal_url: TextEdit,
    portal_region: RegionChoice,
    /// The region of new SSO sessions, or the none option.
    session_region: RegionChoice,
    errors: FieldErrors,
    /// The token of the save that runs now. Only the result with this token goes to the form.
    saving: Option<u64>,
    /// The token of the next save.
    next_token: u64,
}

/// The text under each field, and one slot for the form.
#[derive(Debug, Default)]
struct FieldErrors {
    alias: Option<String>,
    portal_url: Option<String>,
    portal_region: Option<String>,
    session_region: Option<String>,
    /// An error that is not about one field of this form.
    form: Option<String>,
}

impl FieldErrors {
    fn from_error(e: &Error) -> FieldErrors {
        let mut errors = FieldErrors::default();
        let (slot, message) = match e {
            Error::InvalidInput { field, message } => {
                let slot = match field {
                    Field::Alias => &mut errors.alias,
                    Field::PortalUrl => &mut errors.portal_url,
                    Field::PortalRegion => &mut errors.portal_region,
                    Field::SessionRegion => &mut errors.session_region,
                    // No field of this form shows these. A new field is a compile error here.
                    Field::Name
                    | Field::AccessKeyId
                    | Field::SecretAccessKey
                    | Field::Profile
                    | Field::Region
                    | Field::MfaDevice
                    | Field::ParentSession
                    | Field::RoleArn
                    | Field::RoleSessionName
                    | Field::ExternalId
                    | Field::SegmentName
                    | Field::VisibleColumns => &mut errors.form,
                };
                (slot, message.clone())
            }
            other => (&mut errors.form, other.to_string()),
        };
        *slot = Some(message);
        errors
    }
}

impl IntegrationForm {
    /// True when the alias and the portal URL are filled and no save runs.
    fn can_submit(&self) -> bool {
        self.saving.is_none()
            && !self.alias.text.trim().is_empty()
            && !self.portal_url.text.trim().is_empty()
    }

    /// Closes the dialog and sets every field back to its first value. The token count stays,
    /// so a late result of an old save never matches a new one.
    fn reset(&mut self) {
        let next_token = self.next_token;
        *self = IntegrationForm {
            next_token,
            ..IntegrationForm::default()
        };
    }
}

/// Opens the empty form, on the default region of the settings and no session region. The alias
/// field gets the keys. Ignored while a save runs.
pub(crate) fn open(s: &mut Ui) {
    let f = &mut s.integration;
    if f.saving.is_some() {
        return;
    }
    f.reset();
    f.portal_region = RegionChoice::new(s.ws.settings.default_region.as_str());
    f.session_region = RegionChoice::optional(None);
    f.alias.focused = true;
    f.open = true;
}

/// Opens the form in edit mode with the values of the integration `id`. Ignored while a save
/// runs, or if the integration is gone.
pub(crate) fn open_edit(s: &mut Ui, id: IntegrationId) {
    if s.integration.saving.is_some() {
        return;
    }
    let Some(integration) = s.ws.integration(id) else {
        return;
    };
    let f = &mut s.integration;
    f.reset();
    f.editing = Some(id);
    f.alias = TextEdit::new(integration.alias.as_str());
    f.portal_url = TextEdit::new(integration.portal_url.as_str());
    f.portal_region = RegionChoice::new(integration.portal_region.as_str());
    f.session_region = RegionChoice::optional(integration.session_region.as_deref());
    f.alias.focused = true;
    f.open = true;
}

/// Closes the form and wipes it. Ignored while a save runs: its result goes to this form.
fn cancel(s: &mut Ui) {
    if s.integration.saving.is_some() {
        return;
    }
    s.integration.reset();
}

/// Sends the form to core, off the render thread: `create_integration` and
/// `update_integration` write the workspace file, and an edit of the portal deletes the token
/// in the keychain. [`done`] gets the result. Ignored unless the form can submit.
fn submit(s: &mut Ui, _tx: &mut Tx) {
    let f = &mut s.integration;
    if !f.open || !f.can_submit() {
        return;
    }
    let (alias, portal_url, portal_region) = (
        f.alias.text.clone(),
        f.portal_url.text.clone(),
        f.portal_region.region.clone(),
    );
    // The value that the form shows. The none option clears it.
    let session_region = f.session_region.chosen_optional();
    let leapp = s.leapp.clone();
    let task = match f.editing {
        None => s.rt.spawn_blocking(move || {
            let req = NewIntegration {
                alias,
                portal_url,
                portal_region,
                session_region,
            };
            leapp.create_integration(req).map(drop)
        }),
        Some(id) => s.rt.spawn_blocking(move || {
            let req = IntegrationUpdate {
                alias,
                portal_url,
                portal_region,
                session_region,
            };
            leapp.update_integration(id, req)
        }),
    };
    let token = f.next_token;
    f.next_token = token.wrapping_add(1);
    f.saving = Some(token);
    let bridge = s.bridge.clone();
    // Always send a result, also if the task panics: else the form stays locked.
    s.rt.spawn(async move {
        let result = crate::task_result(task, "save").await;
        bridge.send(Msg::IntegrationDone { token, result });
    });
}

/// The result of the save with `token`. Success closes the form. An error shows under its
/// field, or under the form; the form stays open. A result of another save only shows its
/// error in the toast.
pub(crate) fn done(s: &mut Ui, token: u64, result: leapp_core::Result<()>) {
    let f = &mut s.integration;
    if f.saving != Some(token) {
        if let Err(e) = result {
            s.show_error(e.to_string());
        }
        return;
    }
    f.saving = None;
    match result {
        Ok(()) => f.reset(),
        Err(e) => f.errors = FieldErrors::from_error(&e),
    }
}

/// A text field of the form, keyed `key`, with its error under it.
fn text_field(
    k: &Kit,
    (label, placeholder): (&str, &str),
    (key, err_key): (&str, &str),
    err: Option<&str>,
    value: &TextEdit,
    on: fn(&mut Ui) -> &mut TextEdit,
    clear: fn(&mut FieldErrors),
) -> El {
    field(
        k,
        label,
        err_key,
        err,
        TextInput::new(value)
            .placeholder(placeholder)
            .label(label)
            .width(Some(FIELD_WIDTH))
            .invalid(err.is_some())
            .on_edit(on)
            .on_change(move |s: &mut Ui, _tx: &mut Tx| clear(&mut s.integration.errors))
            .build(k)
            .key(key),
    )
}

/// Adds the dialog to `layer` when it is open.
pub(crate) fn build(s: &Ui, k: &Kit, layer: &mut Vec<El>) {
    let f = &s.integration;
    if !f.open {
        return;
    }
    let e = &f.errors;
    let region = region_field(
        "sel-portal-region",
        &f.portal_region,
        |s: &mut Ui| &mut s.integration.portal_region,
        |s: &mut Ui| s.integration.errors.portal_region = None,
        k,
        layer,
    );
    let session_region = optional_region_field(
        "sel-session-region",
        NO_SESSION_REGION,
        &f.session_region,
        |s: &mut Ui| &mut s.integration.session_region,
        |s: &mut Ui| s.integration.errors.session_region = None,
        k,
        layer,
    );
    let body = col()
        .key("dlg-integration")
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(12.0)
        .child(text_field(
            k,
            ("Alias", "A name to know the portal by"),
            ("fld-alias", "err-alias"),
            e.alias.as_deref(),
            &f.alias,
            |s| &mut s.integration.alias,
            |e| e.alias = None,
        ))
        .child(text_field(
            k,
            ("Portal URL", "https://d-xxxxxxxxxx.awsapps.com/start"),
            ("fld-portal-url", "err-portal-url"),
            e.portal_url.as_deref(),
            &f.portal_url,
            |s| &mut s.integration.portal_url,
            |e| e.portal_url = None,
        ))
        .child(field(
            k,
            "Portal region (IAM Identity Center region)",
            "err-portal-region",
            e.portal_region.as_deref(),
            region,
        ))
        .child(field(
            k,
            "Region for new sessions (optional)",
            "err-session-region",
            e.session_region.as_deref(),
            col().gap(4.0).child(session_region).child(
                text(SESSION_REGION_HELP)
                    .key("txt-session-region-help")
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .w(FIELD_WIDTH)
                    .wrap(),
            ),
        ))
        .children(e.form.as_deref().map(|m| {
            text(m.to_string())
                .key("err-integration-form")
                .role("alert")
                .font(k.ty.small)
                .color(k.c.danger.fg)
        }))
        .child(buttons(
            k,
            f.editing.is_some(),
            f.can_submit(),
            f.saving.is_some(),
        ));
    let title = if f.editing.is_some() {
        "Edit AWS SSO integration"
    } else {
        "Add AWS SSO integration"
    };
    // The rune-kit `Dialog` keys its panel `<key>-dialog`.
    Dialog::new("dlg-intg", title)
        .width(DIALOG_WIDTH)
        .fit()
        .open(true)
        .on_close(cancel)
        .child(body)
        .build(k, layer);
}

/// Cancel, and Add (or Save in edit mode). Cancel is disabled while a save runs; Add and Save
/// are disabled until the required fields are filled, and while a save runs.
fn buttons(k: &Kit, editing: bool, can_submit: bool, saving: bool) -> El {
    row()
        .w_full()
        .pt(8.0)
        .gap(8.0)
        .justify_end()
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .disabled(saving)
                .on_press(cancel)
                .build(k)
                .key("btn-integration-cancel"),
        )
        .child(
            Button::new(if editing { "Save" } else { "Add" })
                .disabled(!can_submit)
                .on_press_tx(submit)
                .build(k)
                .key("btn-integration-submit"),
        )
}
