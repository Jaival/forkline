//! The Merge button of an open pull request: its method menu and the confirm.

use fl_db::queries::repo;
use fl_types::{Action, CheckState, IssueState, MergeMethod};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex};
use gpui_kit::{
    AnyElement, AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _,
    StatefulInteractiveElement as _, TestSupportExt as _, Window, div, px,
};

use super::action_bar::StartMerge;
use super::{Detail, ReadingPane};
use crate::motion::DropdownMenu as _;
use crate::theme::{ActivePalette as _, TextScale as _};

const METHODS: [(MergeMethod, &str); 3] = [
    (MergeMethod::Merge, "Merge commit"),
    (MergeMethod::Squash, "Squash and merge"),
    (MergeMethod::Rebase, "Rebase and merge"),
];

fn method_label(method: MergeMethod) -> &'static str {
    METHODS.iter().find(|(m, _)| *m == method).map_or("Merge", |(_, label)| label)
}

/// What the Merge button can do for the item on show.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum MergeState {
    /// Not an open pull request with details: no button.
    None,
    Ready,
    /// A disabled button and the reason.
    Blocked(&'static str),
}

impl ReadingPane {
    pub(super) fn merge_state(&self) -> MergeState {
        let Some(pr) = self.shown.detail.as_ref().and_then(Detail::pr) else { return MergeState::None };
        if pr.row.state != IssueState::Open {
            return MergeState::None;
        }
        // The checks of the Tauri merge box; GitHub checks the rest.
        if pr.is_draft {
            MergeState::Blocked("Draft")
        } else if pr.mergeable.as_deref() == Some("CONFLICTING") {
            MergeState::Blocked("Has conflicts")
        } else if !pr.pending_fields.is_empty() {
            MergeState::Blocked("A change is waiting to sync")
        } else {
            MergeState::Ready
        }
    }

    /// A method picked from the Merge menu; the reply bar then asks to confirm.
    pub(super) fn pick_merge(&mut self, method: MergeMethod, cx: &mut Context<Self>) {
        self.shown.merge_confirm = Some(method);
        cx.notify();
    }

    /// "Merge…" in the palette: the button's click. It only asks to confirm.
    pub(crate) fn start_merge(&mut self, _: &StartMerge, _: &mut Window, cx: &mut Context<Self>) {
        if self.merge_state() == MergeState::Ready {
            self.pick_merge(self.shown.merge_method, cx);
        }
    }

    pub(super) fn confirm_merge(&mut self, cx: &mut Context<Self>) {
        let Some(method) = self.shown.merge_confirm.take() else { return };
        cx.notify();
        if self.merge_state() != MergeState::Ready {
            return;
        }
        let Some(pr_id) = self.open_pr() else { return };
        let Some(repo_id) = self.shown.detail.as_ref().map(|d| d.row().repo_id) else { return };
        self.send_approval_now(cx);
        // Remember it for the repo now, not on GitHub's answer.
        self.shown.merge_method = method;
        let db = self.store.read(cx).db().clone();
        cx.background_spawn(async move { db.write(|c| repo::set_merge_method(c, repo_id, method)) }).detach();
        self.enqueue(Action::Merge { pr_id, method }, cx);
    }

    /// The PR's combined check state, beside Merge.
    pub(super) fn check_state(&self) -> Option<CheckState> {
        let pr = self.shown.detail.as_ref().and_then(Detail::pr)?;
        CheckState::parse(pr.check_state.as_deref()?)
    }

    /// Merge: the repo's method as a button and the other methods in a menu,
    /// then Confirm / Cancel; disabled with the reason when GitHub would
    /// refuse. The PR's check state sits beside it.
    pub(super) fn merge_element(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = *cx.palette();
        let checks = self.check_state().map(|state| {
            let (icon, color, text) = match state {
                CheckState::Success => (IconName::Check, p.open.fg, "Checks pass"),
                CheckState::Failure => (IconName::X, p.closed.fg, "Checks fail"),
                CheckState::Pending => (IconName::Clock, p.pending.fg, "Checks running"),
            };
            div()
                .id("merge-checks")
                .test_support()
                .flex_none()
                .text_color(color)
                .tooltip(move |window, cx| Tooltip::new(text).build(window, cx))
                .child(Icon::new(icon).with_size(px(14.)))
        });
        let el = match (self.merge_state(), self.shown.merge_confirm) {
            (MergeState::None, _) => return None,
            (MergeState::Blocked(reason), _) => h_flex()
                .min_w_0()
                .gap(px(6.))
                .items_center()
                .child(Button::new("action-merge").small().ghost().label("Merge").disabled(true))
                .child(div().mr(px(6.)).min_w_0().truncate().text_small().text_color(p.text_muted).child(reason))
                .into_any_element(),
            (MergeState::Ready, Some(method)) => h_flex()
                .gap(px(2.))
                .items_center()
                .child(
                    Button::new("action-merge-confirm")
                        .small()
                        .primary()
                        .label(format!("Confirm: {}", method_label(method)))
                        .on_click(cx.listener(|this, _, _, cx| this.confirm_merge(cx))),
                )
                .child(
                    Button::new("action-merge-cancel")
                        .small()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shown.merge_confirm = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
            (MergeState::Ready, None) => {
                let pane = cx.weak_entity();
                let current = self.shown.merge_method;
                h_flex()
                    .items_center()
                    .child(
                        Button::new("action-merge")
                            .small()
                            .ghost()
                            .text_color(p.text_muted)
                            .label(method_label(current))
                            .on_click(cx.listener(move |this, _, _, cx| this.pick_merge(current, cx))),
                    )
                    .child(Button::new("action-merge-method").small().ghost().px(px(3.)).text_color(p.text_muted).dropdown_caret(true).dropdown_menu(
                        move |mut menu, _, _| {
                            for (method, label) in METHODS {
                                let pane = pane.clone();
                                menu = menu.item(PopupMenuItem::new(label).checked(method == current).on_click(
                                    move |_, _, cx| {
                                        let _ = pane.update(cx, |pane, cx| pane.pick_merge(method, cx));
                                    },
                                ));
                            }
                            menu
                        },
                    ))
                    .into_any_element()
            }
        };
        Some(h_flex().min_w_0().gap(px(4.)).items_center().children(checks).child(el).into_any_element())
    }
}
