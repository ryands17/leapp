//! The device-code dialog of an AWS SSO login (spec 14.7): it shows the user code in large text
//! while core waits for the user to confirm it in the browser. Core closes it when the login
//! ends (F45-D8).

use rune::{El, TextStyle, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit};

use crate::Ui;

const DIALOG_WIDTH: f32 = 420.0;

/// The size and the line height of the user code.
const CODE_SIZE: f32 = 32.0;
const CODE_LINE_HEIGHT: f32 = 40.0;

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
