//! The add-integration dialog (spec 14.6): alias, portal URL and portal region of an AWS SSO
//! integration. The type chooser opens it with "AWS Single Sign-On".

use leapp_core::{Error, Field, NewIntegration};
use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit, TextInput};

use super::fields::{FIELD_WIDTH, RegionChoice, field, region_field};
use crate::{Msg, Ui};

const DIALOG_WIDTH: f32 = 560.0;

/// The fields of the dialog, and whether it is open. It holds no secrets.
#[derive(Debug, Default)]
pub(crate) struct IntegrationForm {
    open: bool,
    alias: TextEdit,
    portal_url: TextEdit,
    portal_region: RegionChoice,
    errors: FieldErrors,
    /// The token of the create that runs now. Only the result with this token goes to the form.
    saving: Option<u64>,
    /// The token of the next create.
    next_token: u64,
}

/// The text under each field, and one slot for the form.
#[derive(Debug, Default)]
struct FieldErrors {
    alias: Option<String>,
    portal_url: Option<String>,
    portal_region: Option<String>,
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
                    _ => &mut errors.form,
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
    /// True when the alias and the portal URL are filled and no create runs.
    fn can_submit(&self) -> bool {
        self.saving.is_none()
            && !self.alias.text.trim().is_empty()
            && !self.portal_url.text.trim().is_empty()
    }

    /// Closes the dialog and sets every field back to its first value. The token count stays,
    /// so a late result of an old create never matches a new one.
    fn reset(&mut self) {
        let next_token = self.next_token;
        *self = IntegrationForm {
            next_token,
            ..IntegrationForm::default()
        };
    }
}

/// Opens the empty form, on the default region of the settings. The alias field gets the keys.
/// Ignored while a create runs.
pub(crate) fn open(s: &mut Ui) {
    let f = &mut s.integration;
    if f.saving.is_some() {
        return;
    }
    f.reset();
    f.portal_region = RegionChoice::new(s.ws.settings.default_region.as_str());
    f.alias.focused = true;
    f.open = true;
}

/// Closes the form and wipes it. Ignored while a create runs: its result goes to this form.
fn cancel(s: &mut Ui) {
    if s.integration.saving.is_some() {
        return;
    }
    s.integration.reset();
}

/// Sends the form to core, off the render thread: `create_integration` writes the workspace
/// file. [`done`] gets the result. Ignored unless the form can submit.
fn submit(s: &mut Ui, _tx: &mut Tx) {
    let f = &mut s.integration;
    if !f.open || !f.can_submit() {
        return;
    }
    let req = NewIntegration {
        alias: f.alias.text.clone(),
        portal_url: f.portal_url.text.clone(),
        portal_region: f.portal_region.region.clone(),
    };
    let leapp = s.leapp.clone();
    let task =
        s.rt.spawn_blocking(move || leapp.create_integration(req).map(drop));
    let token = f.next_token;
    f.next_token = token.wrapping_add(1);
    f.saving = Some(token);
    let bridge = s.bridge.clone();
    // Always send a result, also if the task panics: else the form stays locked.
    s.rt.spawn(async move {
        let result = task.await.unwrap_or_else(|_| {
            Err(Error::Io(std::io::Error::other(
                "the save stopped unexpectedly; try again",
            )))
        });
        bridge.send(Msg::IntegrationDone { token, result });
    });
}

/// The result of the create with `token`. Success closes the form. An error shows under its
/// field, or under the form; the form stays open. A result of another create only shows its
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
        .children(e.form.as_deref().map(|m| {
            text(m.to_string())
                .key("err-integration-form")
                .role("alert")
                .font(k.ty.small)
                .color(k.c.danger.fg)
        }))
        .child(buttons(k, f.can_submit(), f.saving.is_some()));
    // The rune-kit `Dialog` keys its panel `<key>-dialog`.
    Dialog::new("dlg-intg", "Add AWS SSO integration")
        .width(DIALOG_WIDTH)
        .fit()
        .open(true)
        .on_close(cancel)
        .child(body)
        .build(k, layer);
}

/// Cancel and Add. Cancel is disabled while a create runs; Add is disabled until the required
/// fields are filled, and while a create runs.
fn buttons(k: &Kit, can_submit: bool, saving: bool) -> El {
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
            Button::new("Add")
                .disabled(!can_submit)
                .on_press_tx(submit)
                .build(k)
                .key("btn-integration-submit"),
        )
}
