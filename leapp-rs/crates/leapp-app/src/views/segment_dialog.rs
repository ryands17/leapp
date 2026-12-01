//! Segments (F6 design 4.2): the name dialog of "Save segment…", the question "replace this
//! segment?" and the `⋯` menu of a segment in the sidebar, with the work behind each.

use leapp_core::{Error, SaveSegment, SessionFilter};
use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, Kit, Menu, MenuItem, Placement,
    TextInput,
};

use super::fields::FIELD_WIDTH;
use super::row_menu::ELLIPSIS;
use crate::Ui;

const DIALOG_WIDTH: f32 = 420.0;

/// The open name dialog: the filter to save, and the name field.
#[derive(Debug)]
struct NameDialog {
    /// The filter when the dialog opened.
    filter: SessionFilter,
    name: TextEdit,
    /// The text under the field, if the name was refused.
    error: Option<String>,
}

/// The open question "replace the segment <name>?".
#[derive(Debug)]
struct ReplaceAsk {
    name: String,
    filter: SessionFilter,
    /// When the question was first polled; `None` before that.
    since: Option<f64>,
    /// True [`crate::CONFIRM_ARM_SECONDS`] after `since`: the buttons take answers.
    armed: bool,
}

/// The state of the segment dialogs and menu.
#[derive(Debug, Default)]
pub(crate) struct SegmentState {
    save: Option<NameDialog>,
    replace: Option<ReplaceAsk>,
    /// The index of the segment whose `⋯` menu is open.
    menu: Option<usize>,
}

impl SegmentState {
    /// True if the name dialog or the replace question is open.
    pub(crate) fn is_open(&self) -> bool {
        self.save.is_some() || self.replace.is_some()
    }
}

/// Opens the name dialog for the current filter, with the name field focused.
pub(crate) fn open(s: &mut Ui) {
    let mut name = TextEdit::default();
    name.focused = true;
    s.segment.save = Some(NameDialog {
        filter: s.filter().clone(),
        name,
        error: None,
    });
}

fn cancel(s: &mut Ui) {
    s.segment.save = None;
}

/// Saves the filter under the typed name. A name that exists asks to replace first. A refused
/// name keeps the dialog open and shows the core message under the field.
fn submit(s: &mut Ui) {
    let Some(dialog) = s.segment.save.as_mut() else {
        return;
    };
    let name = dialog.name.text.trim().to_string();
    if s.leapp.segment_exists(&name) {
        let filter = dialog.filter.clone();
        s.segment.save = None;
        s.segment.replace = Some(ReplaceAsk {
            name,
            filter,
            since: None,
            armed: false,
        });
        return;
    }
    match s.leapp.save_segment(&name, dialog.filter.clone()) {
        Ok(_) => {
            s.segment.save = None;
            s.refresh();
        }
        Err(Error::InvalidInput { message, .. }) => dialog.error = Some(message),
        Err(e) => dialog.error = Some(e.to_string()),
    }
}

impl Ui {
    /// Arms the replace question [`crate::CONFIRM_ARM_SECONDS`] after its first `poll` at `t`.
    /// True if the question changed.
    pub(crate) fn arm_replace_segment(&mut self, t: f64, tx: &mut Tx) -> bool {
        match self.segment.replace.as_mut().filter(|r| !r.armed) {
            Some(ask) => crate::arm(&mut ask.since, &mut ask.armed, t, tx),
            None => false,
        }
    }

    /// Answers the replace question. Ignored until it is armed: a fast double-click on the
    /// name dialog cannot replace.
    fn answer_replace_segment(&mut self, yes: bool) {
        if !self.segment.replace.as_ref().is_some_and(|r| r.armed) {
            return;
        }
        let Some(ask) = self.segment.replace.take() else {
            return;
        };
        if yes {
            match self.leapp.save_segment(&ask.name, ask.filter) {
                Ok(SaveSegment::Added | SaveSegment::Replaced) => self.refresh(),
                Err(e) => self.show_error(e.to_string()),
            }
        }
    }

    fn delete_segment(&mut self, index: usize) {
        self.segment.menu = None;
        match self.leapp.delete_segment(index) {
            Ok(()) => self.refresh(),
            Err(e) => self.show_error(e.to_string()),
        }
    }
}

/// Adds the name dialog to `layer` while it is open.
pub(crate) fn build(s: &Ui, k: &Kit, layer: &mut Vec<El>) {
    let Some(d) = s.segment.save.as_ref() else {
        return;
    };
    let input = TextInput::new(&d.name)
        .placeholder("Segment name")
        .label("Segment name")
        .width(Some(FIELD_WIDTH))
        .invalid(d.error.is_some())
        .on_edit(|s: &mut Ui| {
            &mut s
                .segment
                .save
                .as_mut()
                .expect("the field is only built while the dialog is open")
                .name
        })
        .on_change(|s: &mut Ui, _tx: &mut Tx| {
            if let Some(d) = s.segment.save.as_mut() {
                d.error = None;
            }
        })
        .on_submit(|s: &mut Ui, _tx: &mut Tx| submit(s))
        .build(k)
        .key("fld-segment-name");
    let mut body = col()
        .key("dlg-save-segment")
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(12.0)
        .child(input);
    if let Some(message) = &d.error {
        body = body.child(
            text(message.clone())
                .key("err-segment-name")
                .role("alert")
                .font(k.ty.small)
                .color(k.c.danger.fg),
        );
    }
    let body = body.child(
        row()
            .w_full()
            .pt(8.0)
            .gap(8.0)
            .justify_end()
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(cancel)
                    .build(k)
                    .key("btn-save-segment-cancel"),
            )
            .child(
                Button::new("Save")
                    .on_press(submit)
                    .build(k)
                    .key("btn-save-segment-ok"),
            ),
    );
    // The rune-kit `Dialog` keys its panel `<key>-dialog`.
    Dialog::new("dlg-save-seg", "Save segment")
        .width(DIALOG_WIDTH)
        .fit()
        .open(true)
        .on_close(cancel)
        .child(body)
        .build(k, layer);
}

/// Adds the replace question to `layer` while it is open.
pub(crate) fn build_replace(s: &Ui, k: &Kit, layer: &mut Vec<El>) {
    let Some(ask) = s.segment.replace.as_ref() else {
        return;
    };
    let disabled = !ask.armed;
    // The first child holds the question: the tests read it as the text of the dialog.
    let body = col()
        .key("dlg-replace-segment")
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(12.0)
        .child(
            text(format!("Replace the segment \"{}\"?", ask.name))
                .font(k.ty.ui)
                .color(k.c.text_base),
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
                        .disabled(disabled)
                        .on_press(|s: &mut Ui| s.answer_replace_segment(false))
                        .build(k)
                        .key("btn-replace-segment-cancel"),
                )
                .child(
                    Button::new("Replace")
                        .disabled(disabled)
                        .on_press(|s: &mut Ui| s.answer_replace_segment(true))
                        .build(k)
                        .key("btn-replace-segment"),
                ),
        );
    Dialog::new("dlg-repl-seg", "Replace segment")
        .width(DIALOG_WIDTH)
        .fit()
        .open(true)
        .on_close(|s: &mut Ui| s.answer_replace_segment(false))
        .child(body)
        .build(k, layer);
}

/// The `⋯` button of the segment at `index`, keyed `btn-segment-menu-<index>`. If its menu is
/// open, also adds the menu (keyed `menu-segment-<index>`, one item `Delete`) to `layer`.
pub(crate) fn menu(s: &Ui, index: usize, k: &Kit, layer: &mut Vec<El>) -> El {
    let button = IconButton::new(&ELLIPSIS)
        .variant(IconButtonVariant::Ghost)
        .label("Segment actions")
        .on_press(move |s: &mut Ui| s.segment.menu = Some(index))
        .build(k)
        .key(format!("btn-segment-menu-{index}"));
    let open = s.segment.menu == Some(index);
    let mut menu = Menu::new(format!("menu-segment-{index}"))
        .trigger(button)
        .open(open)
        .placement(Placement::BottomStart)
        .on_close(|s: &mut Ui| s.segment.menu = None);
    if open {
        menu = menu.item(
            MenuItem::new("Delete")
                .danger(true)
                .on_select(move |s: &mut Ui| s.delete_segment(index)),
        );
    }
    menu.build(k, layer)
}
