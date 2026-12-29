use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

fn provider() -> Todoist {
    Todoist {
        enabled: true,
        tasks: Default::default(),
    }
}

#[test]
fn quick_add_is_opt_in_and_opens_a_blank_local_form() {
    let config = AeroCastConfig::default_for_profile(cast_platform::OsProfile::current_default());
    let disabled = plugin(
        &config,
        Arc::new(cast_platform::MockPlatformBackend::default()),
    );
    assert!(disabled.root_items().is_empty());
    let p = provider();
    let row = &p.root_items()[0];
    assert_eq!(row.stable_key.as_str(), "builtin.todoist:quick-add");
    let PluginActionOutcome::PushForm { fields, .. } = p.execute(
        &row.stable_key,
        &row.actions[0].id.0,
        &row.payload,
        Some("ignored"),
    ) else {
        panic!("expected form")
    };
    assert_eq!(fields.len(), 1);
    assert!(matches!(fields[0].kind, FormFieldKind::Text));
    assert!(fields[0].required && fields[0].value.is_empty());
}

#[test]
fn rejects_invalid_and_cancelled_submissions_before_transport() {
    let p = provider();
    let key = StableCommandKey::new(ID, QUICK);
    let submit = |text: &str, cancelled: bool| {
        let result = p.submit(
            &key,
            &BTreeMap::from([("text".into(), text.into())]),
            &|| cancelled,
            |_, _| panic!("must not send"),
        );
        assert!(
            matches!(result, PluginActionOutcome::FormValidationErrors(errors) if errors.contains_key("text"))
        );
    };
    submit(" ", false);
    submit("test", true);
}

#[test]
fn missing_credentials_push_a_masked_setup_form_above_the_draft() {
    let values = BTreeMap::from([("text".into(), "Call Sam".into())]);
    let result = provider().submit(
        &StableCommandKey::new(ID, QUICK),
        &values,
        &|| false,
        |_, _| Err(SETUP),
    );
    let PluginActionOutcome::PushForm { fields, .. } = result else {
        panic!("expected setup")
    };
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].id, "token");
    assert!(fields[0].value.is_empty() && fields[0].required);
    assert!(matches!(fields[0].kind, FormFieldKind::Password));
    assert_eq!(
        post(QUICK_URL, json!({}), "invalid\nheader", &|| false),
        Err(SETUP)
    );
}

#[test]
fn create_task_uses_structured_fields() {
    let result = provider().submit(
        &StableCommandKey::new(ID, CREATE),
        &BTreeMap::from([
            ("text".into(), "Title".into()),
            ("due".into(), "tomorrow".into()),
        ]),
        &|| false,
        |url, body| {
            assert_eq!(url, TASKS);
            assert_eq!(body, json!({"content":"Title", "due_string":"tomorrow"}));
            Ok(())
        },
    );
    assert!(matches!(
        result,
        PluginActionOutcome::Done {
            hide_overlay: true,
            ..
        }
    ));
}

#[test]
fn quick_add_posts_exact_json_and_keeps_failures_on_the_form() {
    if !std::path::Path::new(curl_command().get_program()).is_file() {
        return;
    }
    let text = r#"Call "Sam" tomorrow at 10 #Work @home p1 \ 🎂"#;
    let values = BTreeMap::from([("text".into(), text.into())]);
    for (status, expected) in [
        (200, ""),
        (401, "token"),
        (429, "rate limit"),
        (503, "connection"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!(
            "http://{}/api/v1/tasks/quick",
            listener.local_addr().unwrap()
        );
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let headers: Vec<_> = reader
                .by_ref()
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect();
            assert_eq!(headers[0], "POST /api/v1/tasks/quick HTTP/1.1");
            assert!(
                headers
                    .iter()
                    .any(|h| h == "Authorization: Bearer fake-token")
            );
            let length = headers
                .iter()
                .find_map(|h| {
                    h.to_ascii_lowercase()
                        .strip_prefix("content-length: ")?
                        .parse::<usize>()
                        .ok()
                })
                .unwrap();
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"text":text})
            );
            write!(
                stream,
                "HTTP/1.1 {status} Stub\r\nConnection: close\r\n\r\nprivate response"
            )
            .unwrap();
        });
        let result = provider().submit(
            &StableCommandKey::new(ID, QUICK),
            &values,
            &|| false,
            |endpoint, body| {
                assert_eq!(endpoint, "https://api.todoist.com/api/v1/tasks/quick");
                post(&url, body, "fake-token", &|| false)
            },
        );
        server.join().unwrap();
        match result {
            PluginActionOutcome::Done {
                hide_overlay: true, ..
            } => assert_eq!(status, 200),
            PluginActionOutcome::FormValidationErrors(errors) => {
                let message = &errors["text"];
                assert_ne!(status, 200);
                assert!(message.contains(expected));
                assert!(
                    !message.contains(text)
                        && !message.contains("private response")
                        && !message.contains("fake-token")
                );
            }
            _ => panic!("unexpected submission outcome"),
        }
    }
}
