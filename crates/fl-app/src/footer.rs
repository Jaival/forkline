//! Footer: draws [`SyncWatch`]: sync status ("Synced 12 s ago", pending /
//! failed actions, errors), the failed-actions list with Retry / Discard, and
//! the error toast.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, deferred, div, px,
};

use crate::motion::hover_bg;
use crate::overlay::DialogSurface as _;
use crate::sync_watch::{Op, Popover, SyncEvent, SyncWatch};
use crate::theme::{ActivePalette as _, FOOTER_HEIGHT, RADIUS, RADIUS_SM, TextScale as _, scaled};

/// Draws [`SyncWatch`].
pub struct Footer {
    watch: Entity<SyncWatch>,
    /// The errors last shown in the toast, kept while it fades out.
    toast_shown: Vec<SharedString>,
    _changes: Subscription,
}

impl Footer {
    pub fn new(watch: Entity<SyncWatch>, cx: &mut Context<Self>) -> Self {
        let changes = cx.observe(&watch, |_, _, cx| cx.notify());
        Self { watch, toast_shown: Vec::new(), _changes: changes }
    }

    /// A click handler that changes the watch.
    fn on_watch<E, F>(&self, f: F) -> impl Fn(&E, &mut Window, &mut App) + 'static + use<E, F>
    where
        F: Fn(&mut SyncWatch, &mut Context<SyncWatch>) + 'static,
    {
        let watch = self.watch.clone();
        move |_, _, cx| watch.update(cx, |w, cx| f(w, cx))
    }

    fn failed_list(&self, cx: &Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let failed = &self.watch.read(cx).failed;
        let rows = failed.iter().enumerate().map(|(ix, f)| {
            let id = f.id;
            h_flex()
                .gap_2()
                .py(px(6.))
                .items_start()
                .when(ix > 0, |d| d.border_t_1().border_color(p.border))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(f.summary.clone()))
                        .child(div().truncate().text_color(p.closed.fg).child(f.error.clone())),
                )
                .child(
                    Button::new(("failed-retry", ix))
                        .xsmall()
                        .ghost()
                        .label("Retry")
                        .on_click(self.on_watch(move |w, cx| w.run(Op::Retry(id), cx))),
                )
                .child(
                    Button::new(("failed-discard", ix))
                        .xsmall()
                        .ghost()
                        .label("Discard")
                        .on_click(self.on_watch(move |w, cx| w.run(Op::Discard(id), cx))),
                )
        });
        popover_box("footer-failed-list", cx)
            .left(px(8.))
            .w(px(440.))
            .child(
                h_flex()
                    .gap_2()
                    .pb_1()
                    .items_start()
                    .child(div().flex_1().text_color(p.text_muted).child("These changes did not reach GitHub and were undone."))
                    .when(failed.len() > 1, |d| {
                        d.child(
                            Button::new("failed-retry-all")
                                .xsmall()
                                .ghost()
                                .label("Retry all")
                                .on_click(self.on_watch(|w, cx| w.run(Op::RetryAll, cx))),
                        )
                        .child(
                            Button::new("failed-discard-all")
                                .xsmall()
                                .ghost()
                                .label("Discard all")
                                .on_click(self.on_watch(|w, cx| w.run(Op::DiscardAll, cx))),
                        )
                    }),
            )
            .child(div().id("footer-failed-rows").max_h(px(260.)).overflow_y_scroll().children(rows))
            .into_any_element()
    }
}

/// A box over the dock, just above the footer.
fn popover_box(id: &'static str, cx: &Context<Footer>) -> gpui_kit::Stateful<gpui_kit::Div> {
    let p = cx.palette();
    div()
        .id(id)
        .occlude()
        .absolute()
        .bottom(px(30.))
        .p_2()
        .dialog_surface(p)
        .rounded(RADIUS)
        .text_small()
}

impl Render for Footer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let watch = self.watch.read(cx);
        let errors = watch.errors();
        let (synced, pending, failed, note) = match &watch.status {
            None => ("Loading…".to_owned(), 0, 0, None),
            Some(s) => (
                // Until every pinned repo had its first deep sync, say how
                // far it got: lists fill in over minutes on a first run.
                if s.repos_synced < s.repos_pinned {
                    format!("Syncing repos: {} of {}", s.repos_synced, s.repos_pinned)
                } else {
                    s.last_synced_at.map_or("Not synced yet".to_owned(), |t| {
                        format!("Synced {} ago", crate::text::ago(fl_sync::now() - t))
                    })
                },
                s.pending_actions,
                s.failed_actions,
                s.note.clone(),
            ),
        };
        let syncing = watch.status.as_ref().is_some_and(|s| s.repos_synced < s.repos_pinned);
        let signed_out = watch.auth().is_some_and(|a| !a.signed_in);
        let (icon, icon_color) = match (!errors.is_empty(), signed_out, &watch.status) {
            (true, _, _) => (IconName::TriangleAlert, p.closed.fg),
            (_, true, _) => (IconName::CircleUser, p.text_muted),
            (_, _, Some(s)) if s.last_synced_at.is_some() && !syncing => (IconName::CircleCheck, p.open.fg),
            _ => (IconName::Loader, p.text_muted),
        };
        let left = h_flex()
            .gap(px(8.))
            .items_center()
            .map(|d| {
                let icon = Icon::new(icon).with_size(px(12.)).text_color(icon_color);
                if errors.is_empty() {
                    return d.child(icon);
                }
                // The alert opens the error toast.
                let n = errors.len();
                d.child(
                    div()
                        .id("footer-error")
                        .test_support()
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_1()
                        .rounded(RADIUS_SM)
                        .cursor_pointer()
                        .text_color(p.closed.fg)
                        .on_click(self.on_watch(|w, cx| w.toggle_toast(cx)))
                        .map(|d| hover_bg(d, if watch.toast { p.hover } else { p.hover.opacity(0.) }, Some(p.hover)))
                        .child(icon)
                        .child(if n == 1 { "1 error".to_owned() } else { format!("{n} errors") }),
                )
            })
            .map(|d| {
                if signed_out {
                    d.child(
                        Button::new("footer-sign-in")
                            .xsmall()
                            .link()
                            .label("Sign in to sync")
                            .on_click(self.on_watch(|_, cx| cx.emit(SyncEvent::SignIn))),
                    )
                } else {
                    d.child(synced)
                }
            })
            .when_some((pending > 0).then_some(pending), |el, n| el.child(format!("{n} pending")))
            .when_some((failed > 0).then_some(failed), |el, n| {
                el.child(
                    div()
                        .id("footer-failed")
                        .test_support()
                        .cursor_pointer()
                        .text_color(p.closed.fg)
                        .hover(|s| s.underline())
                        .child(format!("{n} failed"))
                        .on_click(self.on_watch(|w, cx| w.toggle(Popover::Failed, cx))),
                )
            })
            .when_some(note, |el, n| {
                el.child(div().id("footer-note").test_support().min_w_0().truncate().text_color(p.text_faint).child(n))
            });
        let hints = ["Ctrl K commands", "j / k move", "Enter open"];
        let mut right = h_flex().gap(px(8.)).items_center().text_color(p.text_faint);
        for (ix, hint) in hints.into_iter().enumerate() {
            if ix > 0 {
                right = right.child("·");
            }
            right = right.child(hint);
        }
        let popover = match watch.popover {
            Some(Popover::Failed) if !watch.failed.is_empty() => Some(self.failed_list(cx)),
            _ => None,
        };
        // The toast fades in and, once closed (or its errors clear), out.
        let live = watch.toast && !errors.is_empty();
        if live {
            self.toast_shown = errors;
        }
        let t = crate::motion::presence("footer-toast", live, crate::motion::MENU, window, cx);
        if t.is_none() {
            self.toast_shown.clear();
        }
        let toast = t.filter(|_| !self.toast_shown.is_empty()).map(|t| {
            let title = if self.toast_shown.len() == 1 { "Error" } else { "Errors" };
            let toast = fl_ui::Toast::error("footer-toast", title, self.toast_shown.clone())
                .on_close({
                    let watch = self.watch.clone();
                    move |_, cx| watch.update(cx, |w, cx| w.close_toast(cx))
                });
            div().absolute().left(px(8.)).bottom(px(30.)).child(crate::motion::surface(
                div().relative().child(toast).when(!live, |d| d.child(crate::motion::shield())),
                t,
                -6.,
            ))
        });
        div()
            .relative()
            .flex_none()
            .child(
                h_flex()
                    .id("footer")
                    .h(scaled(FOOTER_HEIGHT))
                    .px(px(14.))
                    .gap(px(8.))
                    .items_center()
                    .justify_between()
                    .bg(p.surface)
                    .border_t_1()
                    .border_color(p.border)
                    .text_small()
                    .text_color(p.text_muted)
                    .child(left)
                    .child(right),
            )
            .children(popover.map(|p| deferred(p).with_priority(1)))
            .children(toast.map(|t| deferred(t).with_priority(1)))
    }
}
