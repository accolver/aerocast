//! Session-only history. The launcher records accepted inline answers, never previews.
use super::*;
use rust_decimal::Decimal;
use std::collections::VecDeque;
use std::sync::Mutex;

const ID: &str = "builtin.calc-history";
const LIMIT: usize = 50;
const MAX_BYTES: usize = 256;

#[cfg(test)]
pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    plugin_with_rates(config, backend, markets::rates(config))
}

pub(super) fn plugin_with_rates(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
    rates: markets::Rates,
) -> Box<dyn BuiltinPlugin> {
    Box::new(History {
        currency: config.search.default_currency.clone(),
        backend,
        rates,
        session: Mutex::default(),
    })
}

struct History {
    currency: String,
    backend: Arc<dyn PlatformBackend>,
    rates: markets::Rates,
    session: Mutex<Session>,
}

fn splice_value(value: &str) -> Option<String> {
    if value.contains('_') {
        return None;
    }
    if Decimal::from_str_exact(value).is_ok() {
        // A signed answer is a single operand, even when followed by ^.
        return Some(if value.starts_with('-') {
            format!("({value})")
        } else {
            value.into()
        });
    }
    if let Some(prefix) = value.strip_suffix('%') {
        let ratio = Decimal::from_str_exact(prefix)
            .ok()?
            .checked_div(Decimal::ONE_HUNDRED)?;
        return splice_value(&ratio.normalize().to_string());
    }
    if let Some((n, d)) = value.split_once('/') {
        let _ = Decimal::from_str_exact(n).ok()?;
        let denom = Decimal::from_str_exact(d).ok()?;
        if denom.is_zero() {
            return None;
        }
        return Some(format!("({value})"));
    }
    let lower = value.to_ascii_lowercase();
    let is_base = lower
        .strip_prefix("0x")
        .is_some_and(|s| i128::from_str_radix(s, 16).is_ok())
        || lower
            .strip_prefix("0b")
            .is_some_and(|s| i128::from_str_radix(s, 2).is_ok())
        || lower
            .strip_prefix("0o")
            .is_some_and(|s| i128::from_str_radix(s, 8).is_ok());
    is_base.then(|| value.into())
}

#[derive(Default)]
struct Session {
    next_id: u64,
    entries: VecDeque<Entry>,
}

struct Entry {
    id: u64,
    expression: String,
    value: String,
}

fn action(id: &str, title: &str, shortcut: Option<&str>) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: shortcut.map(str::to_owned),
        destructive: id == "clear",
        section: None,
    }
}

fn command(id: &str, title: &str, mode: CommandMode) -> CommandContribution {
    CommandContribution {
        id: id.into(),
        title: title.into(),
        subtitle: None,
        mode,
        keywords: vec!["calculator".into(), "history".into(), "ans".into()],
        prefix: None,
        interval_secs: None,
        arguments: vec![],
        preferences: vec![],
    }
}

fn item(id: &str, title: &str, subtitle: &str) -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, id),
        title: title.into(),
        subtitle: Some(subtitle.into()),
        keywords: vec!["math".into(), "ans".into()],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("calculator".into()),
        actions: vec![action(id, title, Some("Enter"))],
        payload: BTreeMap::new(),
    }
}

impl BuiltinPlugin for History {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            "Calculator History",
            "Find recent calculations and reuse answers with ans",
            vec![
                command("search", "Calculator History", CommandMode::View),
                command("clear", "Clear Calculator History", CommandMode::NoView),
                command("inline", "Last Answer", CommandMode::InlineProvider),
            ],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![
            item(
                "search",
                "Calculator History",
                "Find and reuse recent answers",
            ),
            item(
                "clear",
                "Clear Calculator History",
                "Forget all calculations and ans",
            ),
        ]
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.calc-history:search" && action == "search")
            .then_some("Search expressions and answers…")
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn clear_session(&self) {
        // Do not recycle row IDs: a stale action must never resolve to a new answer.
        self.session.lock().unwrap().entries.clear();
    }

    fn record_calculation(&self, expression: &str, value: &str) {
        let expression = expression.trim();
        let value = value.trim();
        if [expression, value]
            .iter()
            .any(|s| s.is_empty() || s.len() > MAX_BYTES || s.chars().any(char::is_control))
        {
            return;
        }
        let mut session = self.session.lock().unwrap();
        session
            .entries
            .retain(|e| e.expression != expression || e.value != value);
        let id = session.next_id;
        session.next_id += 1;
        session.entries.push_front(Entry {
            id,
            expression: expression.into(),
            value: value.into(),
        });
        session.entries.truncate(LIMIT);
    }

    fn inline_query(&self, query: &str, now: SimWallTime) -> Option<InlineProviderResult> {
        if self.backend.is_session_locked() {
            self.clear_session();
            return None;
        }
        let query = query.trim();
        if query.len() > MAX_BYTES {
            return None;
        }
        let lower = query.to_ascii_lowercase();
        if !lower.contains("ans") {
            return None;
        }
        let value = self.session.lock().unwrap().entries.front()?.value.clone();
        let result = if lower == "ans" {
            cast_calc::CalcResult {
                expression: query.into(),
                formatted: value.clone(),
                copy_value: value,
                category: "Calculator".into(),
            }
        } else {
            let splice = splice_value(&value)?;
            // Substitute whole tokens only, preserving the original query for display.
            let mut expanded = String::new();
            let mut start = 0;
            let mut replaced = false;
            let adjacent = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
            for (i, _) in lower.match_indices("ans") {
                if lower[..i].ends_with(adjacent) || lower[i + 3..].starts_with(adjacent) {
                    continue;
                }
                expanded.push_str(&query[start..i]);
                expanded.push_str(&splice);
                if expanded.len() > MAX_BYTES {
                    return None;
                }
                start = i + 3;
                replaced = true;
            }
            if !replaced {
                return None;
            }
            expanded.push_str(&query[start..]);
            if expanded.len() > MAX_BYTES {
                return None;
            }
            let mut result = self
                .rates
                .eval(&expanded, now, &self.currency)
                .or_else(|| math::evaluate(&expanded, now))?;
            result.expression = query.into();
            result
        };
        Some(inline_answer(ID, result))
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if cancelled() || limit == 0 || query.len() > MAX_BYTES {
            return Ok(vec![]);
        }
        if self.backend.is_session_locked() {
            self.clear_session();
            return Ok(vec![]);
        }
        let query = query.trim().to_lowercase();
        let session = self.session.lock().unwrap();
        Ok(session
            .entries
            .iter()
            .filter(|e| {
                e.expression.to_lowercase().contains(&query)
                    || e.value.to_lowercase().contains(&query)
            })
            .take(limit)
            .map(|e| CatalogEntry {
                icon: IconSpec::Badge {
                    text: "=".into(),
                    accent: "#6366F1".into(),
                },
                actions: vec![
                    action("copy", "Copy Answer", Some("Enter")),
                    action("reuse", "Use as ans", Some("Mod+Enter")),
                    action("copy_expression", "Copy Expression", None),
                    action("copy-equation", "Copy Expression and Answer", None),
                    action("paste", "Paste Answer", None),
                ],
                payload: BTreeMap::from([("id".into(), e.id.to_string())]),
                ..item("search", &format!("= {}", e.value), &e.expression)
            })
            .collect())
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        if payload.is_empty() {
            if let Some(placeholder) = self.search_placeholder(key, action) {
                return PluginActionOutcome::PushSearch {
                    placeholder: placeholder.into(),
                };
            }
            if key.as_str() == "builtin.calc-history:clear" && action == "clear" {
                self.clear_session();
                return PluginActionOutcome::Done {
                    hide_overlay: true,
                    hud: Some("Calculator history cleared".into()),
                    toast: None,
                };
            }
        }
        if key.as_str() != "builtin.calc-history:search" {
            return PluginActionOutcome::Error("Unknown calculator history command".into());
        }
        if self.backend.is_session_locked() {
            self.clear_session();
            return PluginActionOutcome::Error("Session locked".into());
        }
        let id = payload.get("id").and_then(|s| s.parse::<u64>().ok());
        let mut session = self.session.lock().unwrap();
        let Some(index) = session.entries.iter().position(|e| Some(e.id) == id) else {
            return PluginActionOutcome::Error("Calculation no longer available".into());
        };
        match action {
            "reuse" => {
                let entry = session.entries.remove(index).unwrap();
                session.entries.push_front(entry);
                PluginActionOutcome::Done {
                    hide_overlay: true,
                    hud: Some("Answer saved as ans".into()),
                    toast: None,
                }
            }
            "paste" => PluginActionOutcome::PasteToOrigin {
                text: session.entries[index].value.clone(),
                hud: None,
                hide_overlay: true,
            },
            "copy" | "copy_expression" | "copy-equation" => {
                let entry = &session.entries[index];
                let (text, hud) = match action {
                    "copy" => (entry.value.clone(), "Answer copied"),
                    "copy_expression" => (entry.expression.clone(), "Expression copied"),
                    _ => (format!("{} = {}", entry.expression, entry.value), "Calculation copied"),
                };
                PluginActionOutcome::CopyToClipboard {
                    text,
                    concealed: false,
                    hud: Some(hud.into()),
                    hide_overlay: true,
                }
            }
            _ => PluginActionOutcome::Error("Unknown calculator history action".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::{MockPlatformBackend, OsProfile};

    fn provider() -> (Box<dyn BuiltinPlugin>, Arc<MockPlatformBackend>) {
        let backend = Arc::new(MockPlatformBackend::default());
        let config = AeroCastConfig::default_for_profile(OsProfile::Macos);
        (plugin(&config, backend.clone()), backend)
    }

    #[test]
    fn previews_never_change_ans_or_history() {
        let (p, _) = provider();
        let answer = |q| p.inline_query(q, SimWallTime(0)).map(|r| r.copy_value);
        assert_eq!(answer("ans"), None);
        p.record_calculation("2-5", "-3");
        assert_eq!(answer("ANS^2 + ans").as_deref(), Some("6"));
        assert_eq!(answer("ans").as_deref(), Some("-3"));
        for q in ["2ans+1", "ans2+1", "trans+1", "1+2", "ans/0"] {
            assert_eq!(answer(q), None, "{q}");
        }
        assert_eq!(p.search("", LIMIT, &|| false).unwrap().len(), 1);
        p.clear_session();
        assert_eq!(answer("ans"), None);
    }

    #[test]
    fn bounded_history_filters_before_limiting_and_deduplicates() {
        let (p, _) = provider();
        assert!(p.search_on_empty());
        for i in 0..=LIMIT {
            p.record_calculation(&format!("abs({i})"), &i.to_string());
        }
        p.record_calculation("abs(1)", "1");
        p.record_calculation(&"x".repeat(MAX_BYTES + 1), "2");
        let rows = p.search("", usize::MAX, &|| false).unwrap();
        assert_eq!(rows.len(), LIMIT);
        assert_eq!(rows[0].subtitle.as_deref(), Some("abs(1)"));
        assert!(!rows.iter().any(|r| r.title == "= 0"));
        assert_eq!(p.search("ABS(2)", 1, &|| false).unwrap()[0].title, "= 2");
        assert!(p.search("", LIMIT, &|| true).unwrap().is_empty());
    }

    #[test]
    fn actions_resolve_live_rows_and_clear_invalidates_old_handles() {
        let (p, backend) = provider();
        p.record_calculation("6*7", "42");
        p.record_calculation("2+3", "5");
        let row = p.search("42", 1, &|| false).unwrap().remove(0);
        let run = |action| p.execute(&row.stable_key, action, &row.payload, None);
        assert!(matches!(run("paste"), PluginActionOutcome::PasteToOrigin { text, .. } if text == "42"));
        for (action, expected) in [("copy", "42"), ("copy_expression", "6*7"), ("copy-equation", "6*7 = 42")] {
            assert!(
                matches!(run(action), PluginActionOutcome::CopyToClipboard { text, .. } if text == expected)
            );
        }
        assert!(matches!(run("reuse"), PluginActionOutcome::Done { .. }));
        assert_eq!(
            p.inline_query("ans+1", SimWallTime(0)).unwrap().copy_value,
            "43"
        );
        let clear = p
            .root_items()
            .into_iter()
            .find(|e| e.actions[0].destructive)
            .unwrap();
        assert!(matches!(
            p.execute(&clear.stable_key, "clear", &clear.payload, None),
            PluginActionOutcome::Done { .. }
        ));
        assert!(p.inline_query("ans", SimWallTime(0)).is_none());
        p.record_calculation("6*7", "42");
        assert!(matches!(run("copy"), PluginActionOutcome::Error(_)));
        *backend.locked.lock().unwrap() = true;
        assert!(p.search("", LIMIT, &|| false).unwrap().is_empty());
        *backend.locked.lock().unwrap() = false;
        assert!(p.inline_query("ans", SimWallTime(0)).is_none());
    }

    #[test]
    fn safe_ans_splicing_token_scanning_lock_and_math_fallback() {
        let (p, backend) = provider();
        let answer = |q| p.inline_query(q, SimWallTime(0)).map(|r| r.copy_value);

        // Fractions are parenthesized so precedence is preserved.
        p.record_calculation("simplify 21/63", "1/3");
        let div = answer("6 / ans").unwrap();
        assert_eq!(
            Decimal::from_str_exact(&div).unwrap().round_dp(12),
            Decimal::from(18)
        );
        p.record_calculation("simplify 4/6", "2/3");
        let sq = answer("ans^2").unwrap();
        assert!(sq.starts_with("0.4444444444"), "{sq}");
        p.record_calculation("simplify 2/5", "2/5");
        assert_eq!(answer("ans^2").as_deref(), Some("0.16"));

        // Substring occurrences like "radi[ans]" do not block whole-word "ans".
        p.record_calculation("90+90", "180");
        assert_eq!(answer("ans deg to radians").as_deref(), Some("3.1416"));

        // Trailing '%' converts to a decimal ratio and never triggers modulo.
        p.record_calculation("20 is what % of 80", "25%");
        assert_eq!(answer("ans").as_deref(), Some("25%"));
        assert_eq!(answer("ans 4"), None);
        assert_eq!(answer("ans * 100").as_deref(), Some("25"));

        // Falls back to natural-language / scientific math when cast_calc returns None.
        p.record_calculation("100+50", "150");
        assert_eq!(answer("20% of ans").as_deref(), Some("30"));
        p.record_calculation("1-1", "0");
        assert_eq!(answer("sin(ans)").as_deref(), Some("0"));

        // Inline queries clear and hide history while the session is locked.
        *backend.locked.lock().unwrap() = true;
        assert_eq!(answer("ans"), None);
        assert_eq!(answer("ans + 1"), None);
        *backend.locked.lock().unwrap() = false;
        assert_eq!(answer("ans"), None);
    }
}
