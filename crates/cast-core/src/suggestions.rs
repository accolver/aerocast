//! Balanced root-screen app suggestions combining recently opened and frequently opened apps.
use super::*;

pub(crate) const MAX_SUGGESTIONS: usize = 6;
const RRF_SCALE: u64 = 1_000_000_000_000;
const RRF_K: u64 = 4;

fn is_app_entry(entry: &CatalogEntry) -> bool {
    entry.plugin_id.as_str() == "builtin.apps" && entry.category == "Application"
}

impl LauncherState {
    /// Computes deterministic, balanced app suggestions for an empty root query.
    ///
    /// Eligible candidates are active `builtin.apps` entries with recorded usage
    /// that are not already pinned in Favorites. Selection alternates between the
    /// most frequently opened apps (decayed frecency) and the most recently opened
    /// apps (`last_used_epoch_secs`), guaranteeing fair representation of both
    /// even under skewed history. The selected apps are then ordered by exact
    /// integer Reciprocal Rank Fusion so apps that are both frequent and recent
    /// rise to the top while maintaining a balanced mix.
    pub(super) fn suggestion_ranks(
        &self,
        query: &str,
        favorites: &HashMap<&StableCommandKey, usize>,
        wall_now: SimWallTime,
    ) -> HashMap<StableCommandKey, usize> {
        if !query.trim().is_empty()
            || self.scope(query).is_some()
            || self.frecency.is_empty()
            || !self.plugins.is_active(&PluginId::new("builtin.apps"))
        {
            return HashMap::new();
        }

        struct Candidate<'a> {
            key: &'a StableCommandKey,
            frecency_pts: i64,
            last_used: i64,
            title_lower: &'a str,
        }

        let mut candidates = Vec::new();
        for (key, rec) in &self.frecency {
            if !rec.score.is_finite() || rec.score <= 0.0 || favorites.contains_key(key) {
                continue;
            }
            let Some(&id) = self.by_key.get(key) else {
                continue;
            };
            let Some(entry) = self.entries.get(id) else {
                continue;
            };
            if !is_app_entry(entry) {
                continue;
            }
            let Some(title_lower) = self.titles.get(id) else {
                continue;
            };
            let frecency_pts = (decay_frecency(rec, wall_now) * 1000.0) as i64;
            candidates.push(Candidate {
                key,
                frecency_pts,
                last_used: rec.last_used_epoch_secs,
                title_lower: title_lower.as_str(),
            });
        }

        if candidates.is_empty() {
            return HashMap::new();
        }

        let count = candidates.len();
        let mut by_frequency: Vec<usize> = (0..count).collect();
        by_frequency.sort_unstable_by_key(|&idx| {
            let c = &candidates[idx];
            (
                std::cmp::Reverse(c.frecency_pts),
                std::cmp::Reverse(c.last_used),
                c.title_lower,
                c.key,
            )
        });

        let mut by_recency: Vec<usize> = (0..count).collect();
        by_recency.sort_unstable_by_key(|&idx| {
            let c = &candidates[idx];
            (
                std::cmp::Reverse(c.last_used),
                std::cmp::Reverse(c.frecency_pts),
                c.title_lower,
                c.key,
            )
        });

        let mut freq_rank = vec![0usize; count];
        for (rank, &idx) in by_frequency.iter().enumerate() {
            freq_rank[idx] = rank;
        }
        let mut rec_rank = vec![0usize; count];
        for (rank, &idx) in by_recency.iter().enumerate() {
            rec_rank[idx] = rank;
        }

        let target = count.min(MAX_SUGGESTIONS);
        let mut selected = Vec::with_capacity(target);
        let mut picked = vec![false; count];
        let mut fi = 0;
        let mut ri = 0;
        let mut pick_frequent = true;

        while selected.len() < target {
            let next_idx = if pick_frequent {
                while fi < by_frequency.len() && picked[by_frequency[fi]] {
                    fi += 1;
                }
                let idx = by_frequency.get(fi).copied();
                if idx.is_some() {
                    fi += 1;
                }
                idx
            } else {
                while ri < by_recency.len() && picked[by_recency[ri]] {
                    ri += 1;
                }
                let idx = by_recency.get(ri).copied();
                if idx.is_some() {
                    ri += 1;
                }
                idx
            };
            pick_frequent = !pick_frequent;
            if let Some(idx) = next_idx {
                picked[idx] = true;
                selected.push(idx);
            } else if fi >= by_frequency.len() && ri >= by_recency.len() {
                break;
            }
        }

        selected.sort_unstable_by_key(|&idx| {
            let c = &candidates[idx];
            let rrf = RRF_SCALE / (RRF_K + freq_rank[idx] as u64)
                + RRF_SCALE / (RRF_K + rec_rank[idx] as u64);
            (
                std::cmp::Reverse(rrf),
                std::cmp::Reverse(c.frecency_pts),
                std::cmp::Reverse(c.last_used),
                c.title_lower,
                c.key,
            )
        });

        selected
            .into_iter()
            .enumerate()
            .map(|(rank, idx)| (candidates[idx].key.clone(), rank))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_manifest;
    use cast_platform::OsProfile;
    use cast_protocol::IconSpec;

    const NOW: SimWallTime = SimWallTime(1_000_000);

    fn app_entry(id: &str, title: &str) -> CatalogEntry {
        CatalogEntry {
            stable_key: StableCommandKey::new("builtin.apps", id),
            plugin_id: PluginId::new("builtin.apps"),
            title: title.into(),
            subtitle: None,
            keywords: Vec::new(),
            icon: IconSpec::AppPath(format!("/Applications/{title}.app")),
            category: "Application".into(),
            priority: 20,
            actions: vec![ActionNode {
                id: ActionId("open".into()),
                title: "Open Application".into(),
                shortcut: Some("Enter".into()),
                destructive: false,
                section: None,
            }],
            payload: BTreeMap::new(),
        }
    }

    fn command_entry(plugin: &str, id: &str, title: &str) -> CatalogEntry {
        CatalogEntry {
            stable_key: StableCommandKey::new(plugin, id),
            plugin_id: PluginId::new(plugin),
            title: title.into(),
            subtitle: None,
            keywords: Vec::new(),
            icon: IconSpec::Symbol("cmd".into()),
            category: "Command".into(),
            priority: 10,
            actions: vec![ActionNode {
                id: ActionId("open".into()),
                title: "Open".into(),
                shortcut: Some("Enter".into()),
                destructive: false,
                section: None,
            }],
            payload: BTreeMap::new(),
        }
    }

    fn setup_launcher(
        apps: &[(&str, &str)],
        records: &[(&str, f64, i64)],
        favorites: &[&str],
    ) -> LauncherState {
        let config = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let mut state = LauncherState::new(config, BackendCapabilities::GLOBAL_HOTKEYS);
        state
            .configure_plugins(
                [
                    test_manifest("builtin.apps"),
                    test_manifest("builtin.favorites"),
                    test_manifest("builtin.settings"),
                ],
                &HashMap::new(),
            )
            .unwrap();
        state
            .set_plugin_entries(
                &PluginId::new("builtin.apps"),
                apps.iter().map(|(id, title)| app_entry(id, title)).collect(),
                NOW,
            )
            .unwrap();
        state
            .set_plugin_entries(
                &PluginId::new("builtin.settings"),
                vec![command_entry("builtin.settings", "prefs", "AeroCast Settings")],
                NOW,
            )
            .unwrap();
        state.set_favorites(favorites.iter().map(|s| s.to_string()).collect());
        let frecency = records
            .iter()
            .map(|&(key, score, last_used_epoch_secs)| {
                (
                    StableCommandKey(key.into()),
                    FrecencyRecord {
                        score,
                        last_used_epoch_secs,
                    },
                )
            })
            .collect();
        state.load_frecency(frecency);
        assert!(state.show(None, SimInstant(1), NOW));
        state
    }

    fn sections(state: &LauncherState) -> Vec<ListSection> {
        let ViewNode::List { sections, .. } = state.snapshot().active_view.unwrap() else {
            panic!("expected root list view");
        };
        sections
    }

    #[test]
    fn no_usage_history_omits_suggestions_section() {
        let state = setup_launcher(&[("safari", "Safari"), ("notes", "Notes")], &[], &[]);
        let secs = sections(&state);
        assert_eq!(secs.len(), 1);
        assert_eq!(secs[0].title, None);
    }

    #[test]
    fn balances_recently_opened_and_frequently_opened_apps() {
        let apps = [
            ("freq1", "VS Code"),
            ("freq2", "Terminal"),
            ("freq3", "Safari"),
            ("freq4", "Slack"),
            ("freq5", "Spotify"),
            ("rec1", "Preview"),
            ("rec2", "Calculator"),
            ("rec3", "Disk Utility"),
            ("rec4", "Activity Monitor"),
            ("rec5", "Font Book"),
            ("unused", "Books"),
        ];
        // 5 frequent apps used hours ago + 5 one-off recent apps used minutes ago
        let records = [
            ("builtin.apps:freq1", 40.0, NOW.0 - 7_200),
            ("builtin.apps:freq2", 30.0, NOW.0 - 10_800),
            ("builtin.apps:freq3", 25.0, NOW.0 - 14_400),
            ("builtin.apps:freq4", 20.0, NOW.0 - 18_000),
            ("builtin.apps:freq5", 15.0, NOW.0 - 21_600),
            ("builtin.apps:rec1", 1.0, NOW.0 - 60),
            ("builtin.apps:rec2", 1.0, NOW.0 - 120),
            ("builtin.apps:rec3", 1.0, NOW.0 - 180),
            ("builtin.apps:rec4", 1.0, NOW.0 - 240),
            ("builtin.apps:rec5", 1.0, NOW.0 - 300),
        ];

        let state = setup_launcher(&apps, &records, &[]);
        let secs = sections(&state);
        assert_eq!(secs.len(), 2);
        assert_eq!(secs[0].title.as_deref(), Some("Suggestions"));
        assert_eq!(secs[1].title.as_deref(), Some("Apps and Commands"));

        let suggested: Vec<&str> = secs[0].items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            suggested,
            vec![
                "VS Code",
                "Preview",
                "Terminal",
                "Calculator",
                "Safari",
                "Disk Utility",
            ]
        );

        // No duplicates across Suggestions and Apps and Commands
        let suggested_set: HashSet<&str> = suggested.iter().copied().collect();
        for item in &secs[1].items {
            assert!(
                !suggested_set.contains(item.title.as_str()),
                "{} appeared in both Suggestions and Apps and Commands",
                item.title
            );
        }
        // All 11 apps + 1 settings command are accounted for
        assert_eq!(secs[0].items.len() + secs[1].items.len(), 12);
    }

    #[test]
    fn burst_of_recent_opens_preserves_frequent_apps_and_vice_versa() {
        let apps = [
            ("daily1", "Editor"),
            ("daily2", "Browser"),
            ("daily3", "Mail"),
            ("r1", "OneOff 1"),
            ("r2", "OneOff 2"),
            ("r3", "OneOff 3"),
            ("r4", "OneOff 4"),
            ("r5", "OneOff 5"),
            ("r6", "OneOff 6"),
            ("r7", "OneOff 7"),
            ("r8", "OneOff 8"),
        ];
        // 3 daily drivers opened 1 day ago, followed by 8 one-off opens in the last 10 minutes
        let records = [
            ("builtin.apps:daily1", 50.0, NOW.0 - 86_400),
            ("builtin.apps:daily2", 40.0, NOW.0 - 86_500),
            ("builtin.apps:daily3", 30.0, NOW.0 - 86_600),
            ("builtin.apps:r1", 1.0, NOW.0 - 10),
            ("builtin.apps:r2", 1.0, NOW.0 - 20),
            ("builtin.apps:r3", 1.0, NOW.0 - 30),
            ("builtin.apps:r4", 1.0, NOW.0 - 40),
            ("builtin.apps:r5", 1.0, NOW.0 - 50),
            ("builtin.apps:r6", 1.0, NOW.0 - 60),
            ("builtin.apps:r7", 1.0, NOW.0 - 70),
            ("builtin.apps:r8", 1.0, NOW.0 - 80),
        ];

        let state = setup_launcher(&apps, &records, &[]);
        let secs = sections(&state);
        assert_eq!(secs[0].title.as_deref(), Some("Suggestions"));
        let suggested: HashSet<&str> = secs[0].items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(suggested.len(), MAX_SUGGESTIONS);
        assert!(suggested.contains("Editor"));
        assert!(suggested.contains("Browser"));
        assert!(suggested.contains("Mail"));
        assert!(suggested.contains("OneOff 1"));
        assert!(suggested.contains("OneOff 2"));
        assert!(suggested.contains("OneOff 3"));
    }

    #[test]
    fn app_that_is_both_frequent_and_recent_ranks_first_without_duplication() {
        let apps = [
            ("both", "Terminal"),
            ("freq_only", "VS Code"),
            ("rec_only", "Preview"),
            ("other", "Notes"),
        ];
        let records = [
            ("builtin.apps:both", 30.0, NOW.0 - 30),
            ("builtin.apps:freq_only", 35.0, NOW.0 - 86_400),
            ("builtin.apps:rec_only", 1.0, NOW.0 - 10),
            ("builtin.apps:other", 5.0, NOW.0 - 3_600),
        ];

        let state = setup_launcher(&apps, &records, &[]);
        let secs = sections(&state);
        let suggested: Vec<&str> = secs[0].items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(suggested[0], "Terminal");
        assert_eq!(suggested.len(), 4);
    }

    #[test]
    fn favorites_come_first_and_are_excluded_from_suggestions() {
        let apps = [
            ("a1", "App One"),
            ("a2", "App Two"),
            ("a3", "App Three"),
            ("a4", "App Four"),
        ];
        let records = [
            ("builtin.apps:a1", 20.0, NOW.0 - 10),
            ("builtin.apps:a2", 15.0, NOW.0 - 20),
            ("builtin.apps:a3", 10.0, NOW.0 - 30),
            // Non-app command usage must never appear in Suggestions
            ("builtin.settings:prefs", 99.0, NOW.0 - 1),
        ];

        let state = setup_launcher(&apps, &records, &["builtin.apps:a1"]);
        let secs = sections(&state);
        assert_eq!(secs.len(), 3);
        assert_eq!(secs[0].title.as_deref(), Some("Favorites"));
        assert_eq!(secs[0].items.len(), 1);
        assert_eq!(secs[0].items[0].title, "App One");

        assert_eq!(secs[1].title.as_deref(), Some("Suggestions"));
        let suggested: Vec<&str> = secs[1].items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(suggested, vec!["App Two", "App Three"]);

        assert_eq!(secs[2].title.as_deref(), Some("Apps and Commands"));
        let rest: Vec<&str> = secs[2].items.iter().map(|i| i.title.as_str()).collect();
        assert!(rest.contains(&"AeroCast Settings"));
        assert!(rest.contains(&"App Four"));
        assert!(!rest.contains(&"App One"));
        assert!(!rest.contains(&"App Two"));
    }

    #[test]
    fn typing_query_hides_suggestions_and_clearing_restores_them() {
        let mut state = setup_launcher(
            &[("safari", "Safari"), ("notes", "Notes")],
            &[("builtin.apps:safari", 5.0, NOW.0 - 60)],
            &[],
        );
        assert_eq!(sections(&state)[0].title.as_deref(), Some("Suggestions"));

        let (ticket, _) = state.active_root_query().unwrap();
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: ticket.session,
                frame_id: ticket.frame,
                query: "saf".into(),
            },
            SimInstant(2),
            NOW,
        );
        let typed_secs = sections(&state);
        assert!(typed_secs
            .iter()
            .all(|s| s.title.as_deref() != Some("Suggestions")));

        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: ticket.session,
                frame_id: ticket.frame,
                query: String::new(),
            },
            SimInstant(3),
            NOW,
        );
        assert_eq!(sections(&state)[0].title.as_deref(), Some("Suggestions"));
        assert_eq!(sections(&state)[0].items[0].title, "Safari");
    }

    #[test]
    fn activating_app_populates_suggestions_on_next_open() {
        let mut state = setup_launcher(&[("safari", "Safari"), ("notes", "Notes")], &[], &[]);
        assert_eq!(sections(&state)[0].title, None);

        let (ticket, _) = state.active_root_query().unwrap();
        let safari_id = sections(&state)[0]
            .items
            .iter()
            .find(|i| i.title == "Safari")
            .unwrap()
            .id
            .clone();
        let effects = state.handle_intent(
            UiIntent::Activate {
                session_id: ticket.session,
                frame_id: ticket.frame,
                target_item_id: safari_id,
                action_id: ActionId("open".into()),
            },
            SimInstant(2),
            SimWallTime(NOW.0 + 10),
        );
        assert!(effects
            .iter()
            .any(|e| matches!(e, CoreEffect::PersistFrecency { .. })));

        state.hide(false, SimInstant(3));
        assert!(state.show(None, SimInstant(500), SimWallTime(NOW.0 + 20)));
        let secs = sections(&state);
        assert_eq!(secs[0].title.as_deref(), Some("Suggestions"));
        assert_eq!(secs[0].items.len(), 1);
        assert_eq!(secs[0].items[0].title, "Safari");
    }

    #[test]
    fn pinning_and_unpinning_suggested_app_moves_between_sections_cleanly() {
        let mut state = setup_launcher(
            &[("a1", "Alpha"), ("a2", "Beta"), ("a3", "Gamma")],
            &[
                ("builtin.apps:a1", 10.0, NOW.0 - 10),
                ("builtin.apps:a2", 5.0, NOW.0 - 20),
            ],
            &[],
        );
        let secs = sections(&state);
        assert_eq!(secs[0].title.as_deref(), Some("Suggestions"));
        assert_eq!(secs[0].items[0].title, "Alpha");

        let (ticket, _) = state.active_root_query().unwrap();
        state.handle_intent(
            UiIntent::ToggleActionPanel {
                session_id: ticket.session,
                frame_id: ticket.frame,
            },
            SimInstant(2),
            NOW,
        );
        let panel = state.snapshot().action_panel.unwrap();
        let pin_idx = panel
            .actions
            .iter()
            .position(|a| a.id.0 == "builtin.favorites:pin")
            .unwrap();
        state.handle_intent(
            UiIntent::ActionPanelClick {
                session_id: ticket.session,
                revision: panel.revision,
                index: pin_idx,
                action_id: ActionId("builtin.favorites:pin".into()),
            },
            SimInstant(3),
            NOW,
        );

        let secs = sections(&state);
        assert_eq!(secs.len(), 3);
        assert_eq!(secs[0].title.as_deref(), Some("Favorites"));
        assert_eq!(secs[0].items[0].title, "Alpha");
        assert_eq!(secs[1].title.as_deref(), Some("Suggestions"));
        assert_eq!(secs[1].items.len(), 1);
        assert_eq!(secs[1].items[0].title, "Beta");
        assert_eq!(secs[2].title.as_deref(), Some("Apps and Commands"));
        assert_eq!(secs[2].items.len(), 2);
        assert_eq!(secs[2].items[0].title, "Gamma");
        assert_eq!(secs[2].items[1].title, "AeroCast Settings");

        // Unpinning returns Alpha to Suggestions
        state.handle_intent(
            UiIntent::ToggleActionPanel {
                session_id: ticket.session,
                frame_id: ticket.frame,
            },
            SimInstant(4),
            NOW,
        );
        let panel = state.snapshot().action_panel.unwrap();
        let unpin_idx = panel
            .actions
            .iter()
            .position(|a| a.id.0 == "builtin.favorites:unpin")
            .unwrap();
        state.handle_intent(
            UiIntent::ActionPanelClick {
                session_id: ticket.session,
                revision: panel.revision,
                index: unpin_idx,
                action_id: ActionId("builtin.favorites:unpin".into()),
            },
            SimInstant(5),
            NOW,
        );

        let secs = sections(&state);
        assert_eq!(secs.len(), 2);
        assert_eq!(secs[0].title.as_deref(), Some("Suggestions"));
        let suggested: Vec<&str> = secs[0].items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(suggested, vec!["Alpha", "Beta"]);
        assert_eq!(secs[1].title.as_deref(), Some("Apps and Commands"));
        assert_eq!(secs[1].items.len(), 2);
    }

    #[test]
    fn skips_missing_or_uninstalled_apps_and_respects_disabled_apps_plugin() {
        let state = setup_launcher(
            &[("safari", "Safari")],
            &[
                ("builtin.apps:uninstalled", 50.0, NOW.0 - 1),
                ("builtin.apps:safari", 2.0, NOW.0 - 60),
            ],
            &[],
        );
        let secs = sections(&state);
        assert_eq!(secs[0].title.as_deref(), Some("Suggestions"));
        assert_eq!(secs[0].items.len(), 1);
        assert_eq!(secs[0].items[0].title, "Safari");

        // Disable builtin.apps
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        cfg.plugin_overrides
            .entry("builtin.apps".into())
            .or_default()
            .enabled = false;
        let mut disabled = LauncherState::new(cfg, BackendCapabilities::GLOBAL_HOTKEYS);
        disabled
            .configure_plugins(
                [test_manifest("builtin.apps"), test_manifest("builtin.settings")],
                &HashMap::new(),
            )
            .unwrap();
        disabled
            .set_plugin_entries(
                &PluginId::new("builtin.settings"),
                vec![command_entry("builtin.settings", "prefs", "AeroCast Settings")],
                NOW,
            )
            .unwrap();
        disabled.load_frecency(HashMap::from([(
            StableCommandKey::new("builtin.apps", "safari"),
            FrecencyRecord {
                score: 20.0,
                last_used_epoch_secs: NOW.0 - 10,
            },
        )]));
        assert!(disabled.show(None, SimInstant(1), NOW));
        let secs = sections(&disabled);
        assert_eq!(secs.len(), 1);
        assert_eq!(secs[0].title, None);
    }
}
