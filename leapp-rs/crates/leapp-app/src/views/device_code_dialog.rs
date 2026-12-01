//! The device-code dialog of an AWS SSO login (spec 14.7): it shows the user code in large text
//! while core waits for the user to confirm it in the browser. Core closes it when the login
//! ends (F45-D8).

use rune::{El, TextStyle, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit};

use crate::{Msg, Question, Ui};

const DIALOG_WIDTH: f32 = 420.0;

/// The size and the line height of the user code.
const CODE_SIZE: f32 = 32.0;
const CODE_LINE_HEIGHT: f32 = 40.0;

impl Ui {
    /// Cancels the login of the device-code question in front. Ignored until it is armed.
    pub(crate) fn cancel_device_code(&mut self) {
        if !self.question_armed || self.pending_device_code().is_none() {
            return;
        }
        if let Some(Question::DeviceCode { reply, .. }) = self.pop_question() {
            // The login can end before the cancel: then nobody waits for it.
            let _ = reply.send(());
        }
    }

    /// Opens the URL of the device-code question in front again, off the render thread. An
    /// error shows in the toast. Ignored until it is armed.
    pub(crate) fn open_device_code_url(&mut self) {
        if !self.question_armed {
            return;
        }
        let Some(url) = self
            .pending_device_code()
            .map(|c| c.verification_uri_complete.clone())
        else {
            return;
        };
        let leapp = self.leapp.clone();
        let bridge = self.bridge.clone();
        self.rt.spawn_blocking(move || {
            if let Err(e) = leapp.open_url(&url) {
                bridge.send(Msg::Failed(e.to_string()));
            }
        });
    }

    /// Removes the device-code question `token` from the line, wherever it is: its login ended.
    pub(crate) fn close_device_code(&mut self, token: u64) {
        let is_it =
            |q: &Question| matches!(q, Question::DeviceCode { token: t, .. } if *t == token);
        if self.questions.front().is_some_and(is_it) {
            // The next question starts its own arming delay.
            self.pop_question();
        } else {
            self.questions.retain(|q| !is_it(q));
        }
    }
}

/// Adds the dialog to `layer` when the question in front is a device-code question.
pub(crate) fn build(s: &Ui, k: &Kit, layer: &mut Vec<El>) {
    let Some(code) = s.pending_device_code() else {
        return;
    };
    let armed = s.question_armed();
    let body = col()
        .key("dlg-device-code")
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(12.0)
        .child(
            text(
                "Your browser shows the AWS sign-in page. Make sure that it shows this code, \
                 then confirm it there."
                    .to_string(),
            )
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .wrap(),
        )
        .child(
            row().w_full().center().py(8.0).child(
                text(code.user_code.clone())
                    .key("txt-user-code")
                    .font(TextStyle {
                        size: CODE_SIZE,
                        line_height: CODE_LINE_HEIGHT,
                        weight: 600.0,
                        ..k.ty.mono
                    })
                    .color(k.c.text_base),
            ),
        )
        .child(
            row()
                .w_full()
                .pt(8.0)
                .gap(8.0)
                .justify_end()
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .disabled(!armed)
                        .on_press(|s: &mut Ui| s.cancel_device_code())
                        .build(k)
                        .key("btn-device-cancel"),
                )
                .child(
                    Button::new("Open browser again")
                        .disabled(!armed)
                        .on_press(|s: &mut Ui| s.open_device_code_url())
                        .build(k)
                        .key("btn-device-open-browser"),
                ),
        );

    Dialog::new(
        "device-code",
        format!("Log in to {}", code.integration_alias),
    )
    .width(DIALOG_WIDTH)
    .fit()
    .open(true)
    .on_close(|s: &mut Ui| s.cancel_device_code())
    .child(body)
    .build(k, layer);
}
