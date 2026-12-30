//! Semantics for the launcher's single-focus composite. GPUI allows only one
//! active descendant per frame; popovers take precedence over the underlying list.
use super::*;
use gpui::{
    AccessibleAction as Action, Role, Toggled,
    accesskit::{ActionData, Live, Node},
};

pub(super) trait Accessible: StatefulInteractiveElement + Sized {
    fn at_focus(self, active: bool) -> Self {
        if active {
            self.aria_active_descendant()
        } else {
            self
        }
    }

    // Mouse-down controls don't get GPUI's automatic Click action. Advertise
    // it explicitly; GPUI dispatches a down/up pair at the control's bounds.
    fn clickable(self, role: Role, name: &str) -> Self {
        self.role(role)
            .aria_label(name.to_owned())
            .a11y_synthetic_children(|tree| tree.parent_node().add_action(Action::Click))
    }

    fn setting(self, name: &str, value: Option<&str>, active: bool) -> Self {
        let control = match value {
            Some(state @ ("On" | "Off")) => {
                self.role(Role::Switch).aria_toggled(if state == "On" {
                    Toggled::True
                } else {
                    Toggled::False
                })
            }
            Some(value) => self.role(Role::Button).aria_value(value.to_owned()),
            None => self.role(Role::Button),
        };
        control.aria_label(name.to_owned()).at_focus(active)
    }

    fn option(self, name: &str, selected: bool, foreground: bool, action: Option<&str>) -> Self {
        let option = self
            .role(Role::ListBoxOption)
            .aria_label(name.to_owned())
            .aria_selected(selected)
            .at_focus(selected && foreground);
        match action {
            Some(title) => option.aria_description(format!("Enter: {title}")),
            None => option,
        }
    }

    fn search(
        self,
        name: &str,
        query: &str,
        active: bool,
        replace: impl Fn(String, &mut App) + 'static,
    ) -> Self {
        self.role(Role::SearchInput)
            .aria_label(name.to_owned())
            .aria_value(query.to_owned())
            .at_focus(active)
            .on_a11y_action(Action::SetValue, move |data, _, cx| {
                if let Some(ActionData::Value(value)) = data {
                    replace(value.to_string(), cx);
                }
            })
    }

    fn live(self, role: Role, label: String) -> Self {
        self.role(role)
            .aria_label(label)
            .a11y_synthetic_children(|tree| configure_live(tree.parent_node()))
    }
}

impl<E: StatefulInteractiveElement> Accessible for E {}

fn result_dispatch(
    mb: UiMailbox,
    session: Option<cast_protocol::SessionId>,
    frame_id: FrameId,
    view_gen: cast_protocol::ViewGen,
    index: usize,
    target_item_id: cast_protocol::ItemId,
    action_id: Option<cast_protocol::ActionId>,
) -> impl Fn(bool) + Clone {
    move |activate: bool| {
        let Some(session_id) = session else { return };
        mb.emit(UiIntent::SelectIndex {
            session_id,
            frame_id,
            view_gen,
            index,
        });
        if activate && let Some(action_id) = &action_id {
            mb.emit(UiIntent::ActivateSelection {
                session_id,
                frame_id,
                view_gen,
                target_item_id: target_item_id.clone(),
                action_id: action_id.clone(),
            });
        }
    }
}

pub(super) fn result(
    item: &ListItem,
    index: usize,
    selected: bool,
    view: &LauncherView,
    frame_id: FrameId,
    view_gen: cast_protocol::ViewGen,
    cx: &mut Context<LauncherView>,
) -> gpui::Stateful<gpui::Div> {
    let foreground = view.results_foreground();
    let action = item.actions.first();
    let dispatch = result_dispatch(
        view.mailbox.clone(),
        view.snapshot.session_id,
        frame_id,
        view_gen,
        index,
        item.id.clone(),
        action.map(|a| a.id.clone()),
    );
    let click = dispatch.clone();
    div()
        .id(SharedString::from(format!(
            "result-{}-{}",
            frame_id.0, item.id.0
        )))
        .option(
            &item.title,
            selected,
            foreground,
            action.map(|a| a.title.as_str()),
        )
        .when(foreground, |d| {
            d.on_a11y_action(Action::Click, move |_, _, _| click(true))
                .on_a11y_action(Action::Focus, {
                    let focus = dispatch.clone();
                    move |_, _, _| focus(false)
                })
        })
        .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |view, ev: &gpui::MouseDownEvent, _, cx| {
            view.editor.results = true;
            cx.notify();
            dispatch(ev.click_count >= 2)
        }))
}

fn configure_live(node: &mut Node) {
    node.set_live(if node.role() == Role::Alert {
        Live::Assertive
    } else {
        Live::Polite
    });
    node.set_live_atomic();
}

impl LauncherView {
    pub(super) fn results_foreground(&self) -> bool {
        self.app_menu.is_none()
            && !self.filter_menu_open
            && self.snapshot.action_panel.is_none()
            && self.snapshot.confirmation.is_none()
    }

    pub(super) fn search_field(
        &self,
        name: &str,
        query: &str,
        empty: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let mb = self.mailbox.clone();
        let target = self.snapshot.session_id.zip(self.active_frame_id());
        let foreground = self.results_foreground();
        div()
            .id("launcher-search")
            .search(name, query, foreground && empty, move |query, _| {
                if foreground && let Some((session_id, frame_id)) = target {
                    mb.emit(UiIntent::QueryChanged {
                        session_id,
                        frame_id,
                        query,
                    });
                }
            })
    }
}

// Reuse the caret repaint rather than scheduling a timer per keystroke.
const QUIET: Duration = Duration::from_millis(350);

#[derive(Default)]
pub(super) struct Results {
    pending: Option<((u64, usize), Instant)>,
}

impl Results {
    fn update(&mut self, next: Option<(u64, usize)>, now: Instant) -> Option<String> {
        if self.pending.map(|(key, _)| key) != next {
            self.pending = next.map(|key| (key, now));
        }
        let ((_, count), since) = self.pending?;
        (now.duration_since(since) >= QUIET).then(|| match count {
            0 => "No results".into(),
            1 => "1 result".into(),
            n => format!("{n} results"),
        })
    }

    pub(super) fn status(&mut self, view: Option<&ViewNode>) -> impl IntoElement + use<> {
        let next = match view {
            Some(
                ViewNode::List {
                    view_gen,
                    sections,
                    is_loading: false,
                    ..
                }
                | ViewNode::Grid {
                    view_gen,
                    sections,
                    is_loading: false,
                    ..
                },
            ) => Some((view_gen.0, sections.iter().map(|s| s.items.len()).sum())),
            _ => None,
        };
        let text = self.update(next, Instant::now()).unwrap_or_default();
        div()
            .id("result-status")
            .absolute()
            .size(px(1.))
            .live(Role::Status, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Element, accesskit::Node};

    fn inspect(element: impl Element) -> Node {
        let mut node = Node::new(element.a11y_role().expect("missing accessible role"));
        element.write_a11y_info(&mut node);
        node
    }

    #[test]
    fn search_exposes_current_query_and_accepts_replacement() {
        let node = inspect(
            div()
                .id("search")
                .search("Search settings", "色", true, |_, _| {}),
        );
        assert_eq!(node.role(), Role::SearchInput);
        assert_eq!(node.label(), Some("Search settings"));
        assert_eq!(node.value(), Some("色"));
        assert!(node.supports_action(Action::SetValue));
    }

    #[test]
    fn announcements_have_distinct_urgency() {
        let mut status = Node::new(Role::Status);
        configure_live(&mut status);
        assert_eq!(status.live(), Some(Live::Polite));
        let mut error = Node::new(Role::Alert);
        configure_live(&mut error);
        assert_eq!(error.live(), Some(Live::Assertive));
        assert!(error.is_live_atomic());
    }

    #[test]
    fn named_switch_reports_both_states_and_picker_reports_value() {
        for (value, state) in [("On", Toggled::True), ("Off", Toggled::False)] {
            let node = inspect(div().id("s").setting("Launch at login", Some(value), false));
            assert_eq!(node.role(), Role::Switch);
            assert_eq!(node.label(), Some("Launch at login"));
            assert_eq!(node.toggled(), Some(state));
        }
        let picker = inspect(div().id("p").setting("Theme", Some("Light"), true));
        assert_eq!(picker.role(), Role::Button);
        assert_eq!(picker.value(), Some("Light"));
    }

    #[test]
    fn option_exposes_selection_and_primary_action() {
        for selected in [true, false] {
            let node = inspect(
                div()
                    .id("item")
                    .option("Mail", selected, true, Some("Open")),
            );
            assert_eq!(node.role(), Role::ListBoxOption);
            assert_eq!(node.label(), Some("Mail"));
            assert_eq!(node.is_selected(), Some(selected));
            assert_eq!(node.description(), Some("Enter: Open"));
        }
    }

    #[test]
    fn result_focus_selects_and_click_activates_the_painted_item() {
        use cast_protocol::{ActionId, ItemId, SessionId, ViewGen};
        let (tx, rx) = std::sync::mpsc::channel();
        let mb = UiMailbox::new(UiSnapshot::hidden(0), move |intent| {
            tx.send(intent).unwrap()
        });
        let dispatch = result_dispatch(
            mb,
            Some(SessionId(1)),
            FrameId(2),
            ViewGen(3),
            5,
            ItemId("mail".into()),
            Some(ActionId("open".into())),
        );
        dispatch(false);
        assert!(matches!(
            rx.try_recv(),
            Ok(UiIntent::SelectIndex { index: 5, .. })
        ));
        assert!(rx.try_recv().is_err());
        dispatch(true);
        assert!(matches!(
            rx.try_recv(),
            Ok(UiIntent::SelectIndex { index: 5, .. })
        ));
        assert_eq!(
            rx.try_recv().unwrap(),
            UiIntent::ActivateSelection {
                session_id: SessionId(1),
                frame_id: FrameId(2),
                view_gen: ViewGen(3),
                target_item_id: ItemId("mail".into()),
                action_id: ActionId("open".into()),
            }
        );
    }

    #[test]
    fn result_announcements_wait_for_quiet_and_ignore_rerenders() {
        let now = Instant::now();
        let mut status = Results::default();
        assert_eq!(status.update(Some((1, 4)), now), None);
        assert_eq!(status.update(Some((2, 1)), now + QUIET), None);
        assert_eq!(
            status.update(Some((2, 1)), now + QUIET * 2),
            Some("1 result".into())
        );
        assert_eq!(status.update(None, now + QUIET * 3), None);
        assert_eq!(status.update(Some((3, 0)), now + QUIET * 4), None);
        assert_eq!(
            status.update(Some((3, 0)), now + QUIET * 5),
            Some("No results".into())
        );
    }
}
