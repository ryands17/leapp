//! The "Set region for all sessions…" dialog of the integration menu (spec F5, F45-D21): it sets
//! one region for each SSO session of one integration, and for its new sessions.

use leapp_core::IntegrationId;
use rune::{El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit};

use super::fields::{RegionChoice, field, region_field};
use crate::{Msg, Ui};

const DIALOG_WIDTH: f32 = 520.0;

/// The integration of the open dialog.
#[derive(Clone, Debug)]
struct Target {
    id: IntegrationId,
    /// The alias when the dialog opened. The text keeps it if the integration goes away.
    alias: String,
}

/// The state of the dialog.
#[derive(Debug, Default)]
pub(crate) struct SetRegionState {
    open: Option<Target>,
    region: RegionChoice,
    /// The token of the save that runs now. Only the result with this token goes to the dialog.
    saving: Option<u64>,
    /// The token of the next save.
    next_token: u64,
}

impl SetRegionState {
    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

/// Opens the dialog of the integration `id`, on its `session_region`, else on the default
/// region of the settings. Ignored while a save runs, or if the integration is gone.
pub(crate) fn open(s: &mut Ui, id: IntegrationId) {
    if s.set_region.saving.is_some() {
        return;
    }
    let Some(integration) = s.ws.integration(id) else {
        return;
    };
    let region = integration
        .session_region
        .as_deref()
        .unwrap_or(s.ws.settings.default_region.as_str());
    s.set_region.region = RegionChoice::new(region);
    s.set_region.open = Some(Target {
        id,
        alias: integration.alias.clone(),
    });
}

/// Closes the dialog. Ignored while a save runs: its result goes to this dialog.
fn cancel(s: &mut Ui) {
    if s.set_region.saving.is_some() {
        return;
    }
    s.set_region.open = None;
}

/// Sends the chosen region to core, off the render thread: the active sessions stop and start
/// again, and a start can log in. [`done`] gets the result. Ignored while a save runs.
fn save(s: &mut Ui, _tx: &mut Tx) {
    let Some(id) = s.set_region.open.as_ref().map(|t| t.id) else {
        return;
    };
    if s.set_region.saving.is_some() {
        return;
    }
    let token = s.set_region.next_token;
    s.set_region.next_token = token.wrapping_add(1);
    s.set_region.saving = Some(token);
    let leapp = s.leapp.clone();
    let bridge = s.bridge.clone();
    let region = s.set_region.region.region.clone();
    let task =
        s.rt.spawn(async move { leapp.set_region_for_all(id, &region).await });
    // Always send a result, also if the task panics: else the dialog stays locked.
    s.rt.spawn(async move {
        let result = crate::task_result(task, "region change").await;
        bridge.send(Msg::SetRegionDone { token, result });
    });
}

/// The result of the save with `token`. The result of this dialog's save closes it. An error
/// shows in the toast.
pub(crate) fn done(s: &mut Ui, token: u64, result: leapp_core::Result<()>) {
    if s.set_region.saving == Some(token) {
        s.set_region.saving = None;
        s.set_region.open = None;
    }
    if let Err(e) = result {
        s.show_error(e.to_string());
    }
}

/// The text of the dialog: what the save changes.
fn message(count: usize, alias: &str) -> String {
    let noun = if count == 1 { "session" } else { "sessions" };
    format!(
        "This changes the region of all {count} {noun} of {alias}, also sessions you changed by \
         hand."
    )
}

/// Adds the open dialog to `layer`.
pub(crate) fn build(s: &Ui, k: &Kit, layer: &mut Vec<El>) {
    let st = &s.set_region;
    let Some(target) = &st.open else {
        return;
    };
    let count = s.ws.sessions_of(target.id).len();
    let select = region_field(
        "sel-set-region-all",
        &st.region,
        |s: &mut Ui| &mut s.set_region.region,
        |_: &mut Ui| {},
        k,
        layer,
    );
    let saving = st.saving.is_some();
    let body = col()
        .key("dlg-set-region-all")
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(12.0)
        .child(
            text(message(count, &target.alias))
                .key("txt-set-region-all")
                .font(k.ty.ui)
                .color(k.c.text_base)
                .w_full()
                .wrap(),
        )
        .child(field(k, "Region", "err-set-region-all", None, select))
        .child(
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
                        .key("btn-set-region-all-cancel"),
                )
                .child(
                    Button::new("Set region")
                        .disabled(saving)
                        .on_press_tx(save)
                        .build(k)
                        .key("btn-set-region-all-save"),
                ),
        );
    // The rune-kit `Dialog` keys its panel `<key>-dialog`: a key that is not `dlg-<key>` keeps
    // `dlg-set-region-all` for the body.
    Dialog::new("dlg-set-region", "Set region for all sessions")
        .width(DIALOG_WIDTH)
        .fit()
        .open(true)
        .on_close(cancel)
        .child(body)
        .build(k, layer);
}
