//! The `⋯` menu of an integration in the sidebar (spec 14.2): `Log in and sync` (or `Sync`),
//! `Log out`, `Edit` and `Delete`, and the work behind each item.

use leapp_core::{Error, Integration, IntegrationId, SyncReport};
use rune::{El, Tx};
use rune_kit::{IconButton, IconButtonVariant, Kit, Menu, MenuItem, Placement};

use super::row_menu::ELLIPSIS;
use crate::{Msg, Ui};

/// The open question "delete this integration?".
pub(crate) struct DeleteIntegrationAsk {
    pub(crate) id: IntegrationId,
    pub(crate) alias: String,
    /// How many sessions the delete also deletes: the SSO sessions of the integration and the
    /// chained sessions below them, at any depth.
    pub(crate) sessions: usize,
    /// When the confirm was first polled; `None` before that.
    since: Option<f64>,
    /// True [`crate::CONFIRM_ARM_SECONDS`] after `since`: the buttons take answers.
    pub(crate) armed: bool,
}

impl Ui {
    pub(crate) fn integration_menu(&self) -> Option<IntegrationId> {
        self.integration_menu
    }

    pub(crate) fn open_integration_menu(&mut self, id: IntegrationId) {
        self.integration_menu = Some(id);
    }

    pub(crate) fn close_integration_menu(&mut self) {
        self.integration_menu = None;
    }

    /// The integration whose SSO sessions the table shows. `None`: all sessions.
    pub(crate) fn filter(&self) -> Option<IntegrationId> {
        self.filter
    }

    pub(crate) fn set_filter(&mut self, filter: Option<IntegrationId>) {
        self.filter = filter;
    }

    /// Syncs the integration `id` off the render thread; core logs in first if it has no valid
    /// token. [`Msg::SyncDone`] gives the result, also if the task panics.
    pub(crate) fn sync_integration(&mut self, id: IntegrationId) {
        let Some(alias) = self.ws.integration(id).map(|i| i.alias.clone()) else {
            return;
        };
        let leapp = self.leapp.clone();
        let task = self
            .rt
            .spawn(async move { leapp.sync_integration(id, &|_| {}).await });
        let bridge = self.bridge.clone();
        self.rt.spawn(async move {
            let result = task.await.unwrap_or_else(|_| {
                Err(Error::Io(std::io::Error::other(
                    "the sync stopped unexpectedly; try again",
                )))
            });
            bridge.send(Msg::SyncDone { alias, result });
        });
    }

    /// The end of the sync of the integration `alias`: an error shows in the toast.
    pub(crate) fn sync_done(&mut self, alias: &str, result: leapp_core::Result<SyncReport>) {
        match result {
            Ok(_) => {}
            // A cancel by the user needs no more words.
            Err(e @ Error::SsoLoginCancelled) => self.show_error(e.to_string()),
            Err(e) => self.show_error(format!("Sync of {alias} failed: {e}")),
        }
        self.refresh();
    }

    /// Logs out of the integration `id` off the render thread: core deletes the token and stops
    /// the active sessions of the integration. An error shows in the toast.
    fn logout_integration(&mut self, id: IntegrationId) {
        let leapp = self.leapp.clone();
        self.run(async move { leapp.logout(id).await });
    }

    pub(crate) fn delete_integration_ask(&self) -> Option<&DeleteIntegrationAsk> {
        self.delete_integration.as_ref()
    }

    /// Asks the user if the integration `id` can be deleted. Ignored if it is gone.
    fn ask_delete_integration(&mut self, id: IntegrationId) {
        let Some(integration) = self.ws.integration(id) else {
            return;
        };
        let sso = self.ws.sessions_of(id);
        let chained: usize = sso.iter().map(|s| self.ws.descendants(*s).len()).sum();
        self.delete_integration = Some(DeleteIntegrationAsk {
            id,
            alias: integration.alias.clone(),
            sessions: sso.len() + chained,
            since: None,
            armed: false,
        });
    }

    /// Arms the delete confirm [`crate::CONFIRM_ARM_SECONDS`] after its first `poll` at `t`.
    /// True if the confirm changed.
    pub(crate) fn arm_delete_integration(&mut self, t: f64, tx: &mut Tx) -> bool {
        match self.delete_integration.as_mut().filter(|d| !d.armed) {
            Some(ask) => crate::arm(&mut ask.since, &mut ask.armed, t, tx),
            None => false,
        }
    }

    /// Answers the delete confirm. Yes deletes the integration off the render thread; an error
    /// shows in the toast. Ignored until the confirm is armed: a fast double-click cannot
    /// delete.
    pub(crate) fn answer_delete_integration(&mut self, yes: bool) {
        if !self.delete_integration.as_ref().is_some_and(|d| d.armed) {
            return;
        }
        let Some(ask) = self.delete_integration.take() else {
            return;
        };
        if yes {
            let leapp = self.leapp.clone();
            self.run(async move { leapp.delete_integration(ask.id).await });
        }
    }
}

/// The `⋯` button of `integration`, keyed `integration-menu-<id>`. If its menu is open, also
/// adds the menu (keyed `imenu-<id>`) to `layer`.
pub(crate) fn build(s: &Ui, integration: &Integration, k: &Kit, layer: &mut Vec<El>) -> El {
    let id = integration.id;
    let button = IconButton::new(&ELLIPSIS)
        .variant(IconButtonVariant::Ghost)
        .label("Integration actions")
        .on_press(move |s: &mut Ui| s.open_integration_menu(id))
        .build(k)
        .key(format!("integration-menu-{id}"));
    let open = s.integration_menu() == Some(id);
    let mut menu = Menu::new(format!("imenu-{id}"))
        .trigger(button)
        .open(open)
        .placement(Placement::BottomStart)
        .on_close(|s: &mut Ui| s.close_integration_menu());
    if open {
        for item in items(integration.is_online(s.leapp.now()), id) {
            menu = menu.item(item);
        }
    }
    menu.build(k, layer)
}

/// The items, in this order (spec 14.2): `Log in and sync` while offline or `Sync` while online
/// (the rule of a sync: more than `SSO_TOKEN_MARGIN` left), `Log out`, `Edit`, `Delete`.
fn items(online: bool, id: IntegrationId) -> Vec<MenuItem> {
    let sync = if online { "Sync" } else { "Log in and sync" };
    vec![
        MenuItem::new(sync).on_select(move |s: &mut Ui| {
            s.close_integration_menu();
            s.sync_integration(id);
        }),
        MenuItem::new("Log out").on_select(move |s: &mut Ui| {
            s.close_integration_menu();
            s.logout_integration(id);
        }),
        MenuItem::new("Edit").on_select(move |s: &mut Ui| {
            s.close_integration_menu();
            super::integration_dialog::open_edit(s, id);
        }),
        MenuItem::new("Delete")
            .danger(true)
            .on_select(move |s: &mut Ui| {
                s.close_integration_menu();
                s.ask_delete_integration(id);
            }),
    ]
}
