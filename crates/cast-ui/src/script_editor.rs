//! Route private input before any launcher shortcuts or query editing.
use cast_protocol::{SessionId, ViewNode};
use cast_script::{Edit, SecretString};
use std::sync::Arc;

pub(super) type Editor = Arc<dyn Fn(SessionId, u64, Edit) + Send + Sync>;

fn target(view: &ViewNode) -> Option<(u64, bool)> {
    match view {
        ViewNode::Form { frame_id, .. } if frame_id.0 >= 1 << 63 => Some((frame_id.0, true)),
        ViewNode::Detail {
            frame_id,
            is_loading: true,
            ..
        } if frame_id.0 >= 1 << 63 => Some((frame_id.0, false)),
        _ => None,
    }
}

pub(super) fn footer(view: &ViewNode) -> Option<&'static str> {
    target(view).map(|(_, form)| {
        if form {
            "Tab Next · ↑↓ Choose · Enter Run · Esc Cancel"
        } else {
            "Ctrl+C / Esc Cancel"
        }
    })
}

pub(super) fn consume(
    send: &Editor,
    session: SessionId,
    view: &ViewNode,
    key: &gpui::Keystroke,
) -> bool {
    let Some((token, form)) = target(view) else {
        return false;
    };
    let mods = &key.modifiers;
    let edit = match key.key.as_str() {
        "escape" => Edit::Cancel,
        "c" if mods.control => Edit::Cancel,
        _ if !form => return true,
        "tab" if mods.shift => Edit::Previous,
        "tab" => Edit::Next,
        "up" | "left" => Edit::Left,
        "down" | "right" => Edit::Right,
        "backspace" => Edit::Backspace,
        "enter" => Edit::Submit,
        _ if !mods.control && !mods.platform => {
            let Some(ch) = &key.key_char else { return true };
            if ch.chars().any(char::is_control) {
                return true;
            }
            Edit::Insert(SecretString::new(ch.to_string()))
        }
        _ => return true,
    };
    send(session, token, edit);
    true
}

#[test]
fn private_keys_never_fall_through_and_ctrl_c_cancels() {
    use cast_protocol::{FrameId, ViewGen};
    use std::sync::Mutex;
    let events = Arc::new(Mutex::new(Vec::new()));
    let captured = events.clone();
    let editor: Editor = Arc::new(move |_, _, e| captured.lock().unwrap().push(e));
    let view = ViewNode::Form {
        frame_id: FrameId(1 << 63),
        view_gen: ViewGen(1),
        title: String::new(),
        submit_label: String::new(),
        fields: vec![],
        focused_index: 0,
        validation_errors: Default::default(),
    };
    for key in ["ctrl-k", "tab", "right", "enter", "ctrl-c"] {
        assert!(consume(
            &editor,
            SessionId(1),
            &view,
            &gpui::Keystroke::parse(key).unwrap()
        ));
    }
    assert!(matches!(
        &events.lock().unwrap()[..],
        [Edit::Next, Edit::Right, Edit::Submit, Edit::Cancel]
    ));
}
