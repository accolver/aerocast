use super::{oauth::*, providers::*, transport::*, *};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use cast_storage::Store;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use url::Url;
use zeroize::{Zeroize, Zeroizing};
mod agenda;
mod calendar;
mod records;
mod shortcuts;
pub use calendar::{CalendarEvent, calendar_destinations};
#[cfg(test)]
mod tests;

#[derive(Serialize, Deserialize, Clone, Zeroize)]
#[zeroize(drop)]
struct Grant {
    account: String,
    id: String,
    issuer: String,
    subject: String,
    label: String,
    client: String,
    audience: String,
    scopes: Vec<String>,
    refresh: String,
    feature: String,
    version: u32,
    selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    writable: Vec<(String, String)>,
    revision: u64,
    reconnect: bool,
}
impl Grant {
    fn matches(&self, p: &Provider, d: Definition) -> bool {
        let d = self.consent_spec(d);
        self.issuer == p.issuer
            && p.registration()
                .ok()
                .is_some_and(|r| r.client_id == self.client)
            && self.audience == p.audience
            && self.feature == d.id
            && self.version == d.version
            && !self.reconnect
            && d.scopes.iter().all(|s| self.scopes.iter().any(|a| a == s))
    }
}
fn random() -> Result<String> {
    let mut buf = [0; 24];
    getrandom::fill(&mut buf).map_err(|_| Error::Invalid)?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(1024)
        .collect()
}

/// Intents stay inside the daemon. UI receives a random, single-view handle only.
#[derive(Clone)]
pub struct Intent(Command);
#[derive(Clone)]
enum Command {
    Feature(String),
    Manage,
    Consent(&'static str, Option<String>),
    Connect(&'static str, Option<String>),
    ReviewWrite(String),
    EnableWrite(String),
    Insert(String, CalendarEvent),
    Configure(String),
    Toggle(usize),
    Stay,
    Save,
    Cancel,
    Read(String),
    Refresh(String),
    Meet(String, u64),
    Open(String, u64, &'static str, String),
    Record(std::sync::Arc<records::Record>, records::Operation),
    Local,
    Remove(String, bool),
    Confirm(String, bool),
    Manual(&'static str),
}
use Command::*;
impl Intent {
    pub fn manage() -> Self {
        Self(Manage)
    }
    pub fn feature(id: String) -> Self {
        Self(Feature(id))
    }
    pub fn cancel() -> Self {
        Self(Cancel)
    }
    /// Local, network-free picker edits. The daemon reconciles these in place
    /// instead of showing a "Working…" placeholder.
    pub fn is_quick(&self) -> bool {
        matches!(self.0, Toggle(_) | Stay)
    }
    pub fn is_cancel(&self) -> bool {
        matches!(self.0, Cancel)
    }
    pub fn is_connect(&self) -> bool {
        matches!(self.0, Connect(_, _) | EnableWrite(_))
    }
}
#[derive(Clone)]
pub struct Row {
    pub title: String,
    pub detail: String,
    pub action: &'static str,
    pub intent: Intent,
    /// Section heading. Consecutive rows with the same group share a heading.
    pub group: Option<String>,
    /// Symbolic Lucide icon name resolved by the UI.
    pub icon: &'static str,
    /// Short status tag shown at the end of the row.
    pub badge: Option<String>,
    /// Checkbox state; `Some` renders the view as a multi-select checklist.
    pub checked: Option<bool>,
    /// Additional actions in display order; the first uses ⌘↵.
    pub alternatives: Vec<(&'static str, Intent)>,
}
impl Row {
    pub fn new(title: &str, detail: &str, action: &'static str, intent: Intent) -> Self {
        Row {
            title: clean(title),
            detail: clean(detail),
            action,
            intent,
            group: None,
            icon: "settings",
            badge: None,
            checked: None,
            alternatives: vec![],
        }
    }
    fn in_group(mut self, group: &str) -> Self {
        self.group = Some(clean(group));
        self
    }
    fn with_icon(mut self, icon: &'static str) -> Self {
        self.icon = icon;
        self
    }
    fn with_badge(mut self, badge: &str) -> Self {
        self.badge = Some(clean(badge));
        self
    }
}
fn row(title: &str, detail: &str, action: &'static str, cmd: Command) -> Row {
    Row::new(title, detail, action, Intent(cmd))
}
fn feature_icon(id: &str) -> &'static str {
    match id {
        "google.calendar" => "brand-google-calendar",
        "google.gmail" => "brand-gmail",
        "google.drive" => "brand-google-drive",
        "google.tasks" => "brand-google-tasks",
        "google.meet" => "brand-google-meet",
        "google.youtube" => "brand-youtube",
        "microsoft.calendar" | "microsoft.mail" => "brand-outlook",
        "microsoft.teams" => "brand-teams",
        "microsoft.onedrive" => "brand-onedrive",
        "microsoft.onenote" => "brand-onenote",
        "microsoft.sharepoint" => "brand-sharepoint",
        "microsoft.todo" => "brand-todo",
        "spotify.playlists" => "brand-spotify",
        _ => "link",
    }
}
fn provider_icon(id: &str) -> &'static str {
    match id {
        "google" => "brand-google",
        "microsoft" => "brand-microsoft",
        "spotify" => "brand-spotify",
        _ => "globe",
    }
}
fn provider_name(id: &str) -> &'static str {
    match id {
        "google" => "Google",
        "microsoft" => "Microsoft",
        "spotify" => "Spotify",
        _ => "the provider",
    }
}
/// Provider ID for a stored grant's verified issuer.
fn issuer_provider(issuer: &str) -> &'static str {
    if issuer == "https://accounts.google.com" {
        "google"
    } else if issuer == "https://accounts.spotify.com" {
        "spotify"
    } else if issuer.starts_with("https://login.microsoftonline.com/") {
        "microsoft"
    } else {
        ""
    }
}
/// Plain-language description of an OAuth scope. Never show raw scope URLs.
fn scope_label(scope: &str) -> &'static str {
    match scope.rsplit('/').next().unwrap_or(scope) {
        "openid" | "email" | "userinfo.email" | "User.Read" => "Your account email",
        "offline_access" => "Stay signed in",
        "calendar.calendarlist.readonly" => "List of your calendars",
        "calendar.events.readonly" => "Events on your calendars",
        "calendar.events" => "Read, create, edit and delete events on your calendars",
        "gmail.metadata" => "Email senders, subjects and labels (no message bodies)",
        "tasks.readonly" => "Your task lists and tasks",
        "drive.metadata.readonly" => "File names and details in Drive (no file contents)",
        "youtube.readonly" => "Your YouTube channels, playlists and subscriptions",
        "Calendars.ReadBasic" => "Your calendars and event times",
        "Mail.ReadBasic" => "Email senders and subjects (no message bodies)",
        "Tasks.Read" => "Your To Do lists and tasks",
        "Team.ReadBasic.All" | "Channel.ReadBasic.All" => "Names of your teams and channels",
        "Notes.Read" => "Your OneNote notebooks",
        "Files.Read" => "Your OneDrive files",
        "Sites.Read.All" => "SharePoint sites you can access",
        "playlist-read-private" => "Your playlists",
        _ => "Other read-only access",
    }
}
fn permission_summary(scopes: &[&str]) -> String {
    let mut seen = vec![];
    for s in scopes {
        let label = scope_label(s);
        if !seen.contains(&label) {
            seen.push(label);
        }
    }
    seen.join(", ")
}
struct Picker {
    grant: Grant,
    // Reject a save if another writer changed the vault during setup.
    baseline: Option<Zeroizing<Vec<u8>>>,
    choices: Vec<Resource>,
    created: Instant,
}
struct Cached {
    revision: u64,
    when: Instant,
    rows: Vec<Row>,
}
#[derive(Default)]
struct Budget {
    window: Option<Instant>,
    used: u32,
    pause: Option<(Instant, Duration)>,
}
impl Budget {
    fn take(&mut self) -> Result<()> {
        if self.pause.is_some_and(|(t, d)| t.elapsed() < d) {
            return Err(Error::Limited);
        }
        if self
            .window
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            self.window = Some(Instant::now());
            self.used = 0;
        }
        if self.used >= 90 {
            return Err(Error::Limited);
        }
        self.used += 1;
        Ok(())
    }
}
#[derive(Default)]
pub struct Session {
    picker: Option<Picker>,
    access: HashMap<String, Token>,
    cache: HashMap<String, Cached>,
    budgets: HashMap<String, Budget>,
}
struct Work<'a> {
    previous: Option<Zeroizing<Vec<u8>>>,
    grants: Vec<Grant>,
    db: &'a mut Store,
    cancelled: &'a dyn Fn() -> bool,
    http: &'a mut dyn Transport,
}
impl Work<'_> {
    fn check(&self) -> Result<()> {
        if (self.cancelled)() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
    fn save(&mut self) -> Result<()> {
        self.check()?;
        let bytes = Zeroizing::new(serde_json::to_vec(&self.grants).map_err(|_| Error::Invalid)?);
        self.db
            .save_connection_vault(self.previous.as_ref().map(|b| b.as_slice()), &bytes)
            .map_err(|_| Error::Locked)?;
        self.previous = Some(bytes);
        Ok(())
    }
    fn grant(&self, id: &str) -> Result<&Grant> {
        self.grants.iter().find(|g| g.id == id).ok_or(Error::Denied)
    }
    fn replace(&mut self, g: &Grant) -> Result<()> {
        if let Some(old) = self.grants.iter_mut().find(|a| a.id == g.id) {
            *old = g.clone();
        } else {
            self.grants.push(g.clone());
        }
        self.save()
    }

    // A provider can issue the identical refresh credential to two separately
    // consented features. Rotate those references in one transaction, never
    // infer sharing from a label, issuer or overlapping scopes alone.
    fn rotate(
        &mut self,
        g: &mut Grant,
        mut token: Token,
        access: &mut HashMap<String, Token>,
    ) -> Result<()> {
        let shared = |other: &Grant| {
            other.account == g.account
                && other.client == g.client
                && other.audience == g.audience
                && other.refresh == g.refresh
        };
        for other in self.grants.iter_mut().filter(|other| shared(other)) {
            if let Some(replacement) = &token.refresh {
                other.refresh.zeroize();
                other.refresh = replacement.to_string();
            }
            other.scopes = token.scopes.clone();
            access.remove(&other.id);
        }
        self.save()?;
        *g = self.grant(&g.id)?.clone();
        token.refresh = None;
        access.insert(g.id.clone(), token);
        Ok(())
    }
}
fn enabled(id: &str) -> bool {
    option_env!("AEROCAST_CONNECTIONS")
        .unwrap_or_default()
        .split(',')
        .any(|s| s.trim() == id)
}

// Meet is a one-shot projection of an existing calendar selection, never
// a second OAuth registration or a grant inferred from matching scopes.
fn meet_view(parent: Definition) -> Result<impl Connector> {
    let view = connector_google_meet::connector();
    let d = view.definition();
    validate(d)?;
    if !enabled(d.id)
        || parent.id != "google.calendar"
        || parent.scopes != d.scopes
        || parent.provider != d.provider
        || parent.version != d.version
    {
        return Err(Error::Denied);
    }
    Ok(view)
}

fn registry() -> Result<Vec<Box<dyn Adapter>>> {
    let mut all = modules();
    let mut ids = HashSet::new();
    for a in &all {
        let d = a.spec();
        if !ids.insert(d.id) {
            return Err(Error::Invalid);
        }
        match validate(d) {
            Ok(()) | Err(Error::Unsupported) => {}
            Err(e) => return Err(e),
        }
    }
    // Discovery alone never opts a module into a release. In particular a
    // Calendar registration cannot make restricted Gmail access available.
    all.retain(|a| {
        let d = a.spec();
        enabled(d.id) && validate(d).is_ok()
    });
    Ok(all)
}
pub fn available() -> Vec<Definition> {
    registry()
        .unwrap_or_default()
        .iter()
        .map(|a| a.spec())
        .filter(|d| provider(d.provider).and_then(|p| p.registration()).is_ok())
        .collect()
}
impl Session {
    fn discover(
        &mut self,
        w: &mut Work<'_>,
        a: &dyn Adapter,
        g: &mut Grant,
        new: Option<Token>,
    ) -> Result<Vec<Resource>> {
        let provisional = new.is_some();
        if let Some(token) = new {
            self.access.insert(g.id.clone(), token);
        }
        let mut writable = Vec::new();
        let capture_roles = g.feature == "google.calendar" && g.version == 2;
        let result = self.scoped(w, a.spec(), g, None, provisional, |client| {
            let mut choices = vec![];
            let mut seen = HashSet::new();
            let mut cursor = None;
            for _ in 0..10 {
                client.check()?;
                let page = if capture_roles {
                    connector_google_calendar::discover_calendars(
                        client,
                        cursor.as_deref(),
                        |id, label| {
                            writable.push((id.to_owned(), clean(label)));
                        },
                    )?
                } else {
                    a.resources(client, cursor.as_deref())?
                };
                for r in page.items {
                    if r.id.is_empty()
                        || r.id.len() > 1024
                        || !seen.insert(r.id.clone())
                        || choices.len() >= 500
                    {
                        return Err(Error::Invalid);
                    }
                    choices.push(r);
                }
                cursor = page.next;
                if cursor.is_none() {
                    break;
                }
            }
            Ok(choices)
        });
        if provisional {
            self.access.remove(&g.id);
        }
        g.writable = writable;
        result
    }
    fn load(&mut self, w: &mut Work<'_>, a: &dyn Adapter, g: &mut Grant) -> Result<Vec<Row>> {
        let mut rows = vec![];
        let d = a.spec();
        for resource in g.selected.clone() {
            let id = g.id.clone();
            let label = g.label.clone();
            let revision = g.revision;
            self.scoped(w, d, g, Some(&resource), false, |client| {
                let mut cursor = None;
                let mut remaining = 50;
                for _ in 0..10 {
                    client.check()?;
                    let bounds = Bounds {
                        now: jiff::Timestamp::now().as_second(),
                        remaining,
                    };
                    let page = a.records(client, &resource, bounds, cursor.as_deref())?;
                    for item in page.items.into_iter().take(remaining) {
                        remaining -= 1;
                        if !matches!(
                            d.id,
                            "google.calendar" | "microsoft.calendar" | "google.meet"
                        ) {
                            rows.push(records::connected(
                                d, &id, revision, &resource, &label, item,
                            ));
                            continue;
                        }
                        let Presented {
                            display, action, ..
                        } = item;
                        let (title, cmd) = match action {
                            Action::Open(link) if destination(d, &link).is_ok() => {
                                ("Open original", Open(id.clone(), revision, d.id, link))
                            }
                            _ => ("Back", Manage),
                        };
                        rows.push(row(
                            &display.title,
                            &format!("{label} · {}", display.detail),
                            title,
                            cmd,
                        ));
                    }
                    cursor = page.next;
                    if cursor.is_none() || remaining == 0 {
                        break;
                    }
                }
                Ok(())
            })?;
        }
        Ok(rows)
    }
    fn scoped<T>(
        &mut self,
        w: &mut Work<'_>,
        d: Definition,
        g: &mut Grant,
        resource: Option<&str>,
        provisional: bool,
        run: impl FnOnce(&mut dyn Client) -> Result<T>,
    ) -> Result<T> {
        let cancelled = w.cancelled;
        self.authorized(w, d, g, resource, provisional, |send| {
            run(&mut Scoped {
                spec: d,
                resource,
                children: HashSet::new(),
                cancelled,
                read: &mut |url| send(url, None),
            })
        })
    }

    fn authorized<T>(
        &mut self,
        w: &mut Work<'_>,
        d: Definition,
        g: &mut Grant,
        resource: Option<&str>,
        provisional: bool,
        run: impl FnOnce(
            &mut dyn FnMut(Url, Option<&serde_json::Value>) -> Result<serde_json::Value>,
        ) -> Result<T>,
    ) -> Result<T> {
        let p = provider(d.provider)?;
        let grant_spec = if d.id == "google.meet" {
            let parent = connector_google_calendar::connector().definition();
            meet_view(parent)?;
            parent
        } else {
            d
        };
        let grant_spec = g.consent_spec(grant_spec);
        if !g.matches(&p, grant_spec)
            || resource.is_some_and(|r| !g.selected.iter().any(|s| s == r))
        {
            return Err(Error::Denied);
        }
        let budget = self.budgets.entry(g.account.clone()).or_default();
        let result = run(&mut |url, insert| {
            for attempt in 0..2 {
                w.check()?;
                budget.take()?;
                if !self
                    .access
                    .get(&g.id)
                    .is_some_and(|t| t.expires > Instant::now())
                {
                    let token = renew(&p, grant_spec, w.http, &g.refresh, &g.scopes)?;
                    w.check()?;
                    let identity = identify(&p, w.http, &token).map_err(|e| {
                        if token.refresh.is_some() {
                            Error::Reconnect
                        } else {
                            e
                        }
                    })?;
                    if identity.subject != g.subject {
                        return Err(Error::Reconnect);
                    }
                    w.check()?;
                    if provisional {
                        if let Some(refresh) = &token.refresh {
                            g.refresh.zeroize();
                            g.refresh = refresh.to_string();
                        }
                        g.scopes = token.scopes.clone();
                        self.access.insert(g.id.clone(), token);
                    } else {
                        w.rotate(g, token, &mut self.access)?;
                    }
                }
                w.check()?;
                let token = self.access.get(&g.id).ok_or(Error::Reconnect)?;
                let request = match insert {
                    Some(event) => Request::InsertEvent(&token.access, event),
                    None => Request::Get(&token.access),
                };
                match w.http.send(url.clone(), request) {
                    Err(Error::Reconnect) if attempt == 0 => {
                        self.access.remove(&g.id);
                    }
                    other => return other,
                }
            }
            Err(Error::Reconnect)
        });
        if !w.http.retry_after().is_zero() {
            budget.pause = Some((Instant::now(), w.http.retry_after()));
        }
        if matches!(result, Err(Error::Reconnect | Error::Denied)) {
            self.access.remove(&g.id);
            self.cache.remove(&g.id);
            if !provisional {
                g.reconnect = true;
                w.replace(g)?;
            }
        }
        result
    }
    pub fn run(
        &mut self,
        db: &mut Store,
        intent: Intent,
        cancelled: &dyn Fn() -> bool,
        open: &dyn Fn(&str) -> Result<()>,
    ) -> Result<Vec<Row>> {
        let mut http = Direct::new()?;
        self.execute(db, intent, cancelled, open, &mut http, &registry()?)
    }
    fn execute(
        &mut self,
        db: &mut Store,
        intent: Intent,
        cancelled: &dyn Fn() -> bool,
        open: &dyn Fn(&str) -> Result<()>,
        http: &mut dyn Transport,
        all: &[Box<dyn Adapter>],
    ) -> Result<Vec<Row>> {
        let previous = db.connection_vault().map_err(|_| Error::Locked)?;
        let grants = match &previous {
            Some(b) => serde_json::from_slice(b).map_err(|_| Error::Locked)?,
            None => vec![],
        };
        let mut w = Work {
            previous,
            grants,
            db,
            cancelled,
            http,
        };
        w.check()?;
        self.cache.retain(|id, c| {
            w.grants
                .iter()
                .any(|g| g.id == *id && g.revision == c.revision && !g.reconnect)
        });
        self.access.retain(|id, t| {
            t.expires > Instant::now() && w.grants.iter().any(|g| g.id == *id && !g.reconnect)
        });
        if self.picker.as_ref().is_some_and(|x| {
            x.created.elapsed() > Duration::from_secs(1800) || x.baseline != w.previous
        }) {
            self.picker = None;
        }
        let adapter = |id: &str| {
            all.iter()
                .find(|a| a.spec().id == id)
                .map(|a| a.as_ref())
                .ok_or(Error::Unsupported)
        };
        let mut filter = None;
        let force_refresh = matches!(intent.0, Refresh(_));
        match intent.0 {
            Feature(id) => {
                adapter(&id)?;
                filter = Some(id);
            }
            Manage => {}
            Stay => {
                if self.picker.is_none() {
                    return Err(Error::Cancelled);
                }
            }
            Cancel => self.picker = None,
            Consent(id, expected) => {
                // If OAuth already succeeded for this feature and no selection was
                // saved yet, jump straight back to its checklist instead of
                // forcing another browser sign-in.
                if expected.is_none() && self.picker.as_ref().is_some_and(|p| p.grant.feature == id)
                {
                    // Fall through to the picker renderer below.
                } else {
                    let d = adapter(id)?.spec();
                    let p = provider(d.provider)?;
                    p.registration()?;
                    let section = format!("Connect {}", d.title);
                    let who = provider_name(p.id);
                    return Ok(vec![
                        row(
                            &format!("Continue with {who}"),
                            &format!(
                                "Opens your browser to sign in. Read-only. {} After you approve, AeroCast will open so you can choose what to show.",
                                d.permission
                            ),
                            "Continue in browser",
                            Connect(id, expected),
                        )
                        .in_group(&section)
                        .with_icon(provider_icon(p.id)),
                        row(
                            "What AeroCast can see",
                            &permission_summary(&[p.baseline, d.scopes].concat()),
                            "Back",
                            Cancel,
                        )
                        .in_group(&section)
                        .with_icon("info"),
                        row(
                            "Cancel",
                            "Nothing is connected until you finish sign-in.",
                            "Cancel",
                            Cancel,
                        )
                        .in_group(&section)
                        .with_icon("log-out"),
                    ]);
                }
            }
            ReviewWrite(id) => {
                let g = w.grant(&id)?;
                let d = calendar::write_spec(adapter(&g.feature)?.spec())?;
                return Ok(vec![
                    row(
                        &format!("Enable event creation · {}", g.label),
                        d.permission,
                        "Continue in browser",
                        EnableWrite(id),
                    ),
                    row(
                        "Requested permissions",
                        &permission_summary(&[provider(d.provider)?.baseline, d.scopes].concat()),
                        "Back",
                        Cancel,
                    ),
                    row("Cancel", "Keep current access", "Cancel", Cancel),
                ]);
            }
            Insert(target, event) => {
                let d = calendar::write_spec(adapter("google.calendar")?.spec())?;
                self.insert_calendar_event(&mut w, d, &target, event)?;
                return Ok(vec![]);
            }
            command @ (Connect(..) | EnableWrite(_)) => {
                self.picker = None;
                let (id, expected, write) = match command {
                    EnableWrite(old) => ("google.calendar", Some(old), true),
                    Connect(id, expected) => (id, expected, false),
                    _ => unreachable!(),
                };
                let a = adapter(id)?;
                let d = if write {
                    calendar::write_spec(a.spec())?
                } else {
                    a.spec()
                };
                let p = provider(d.provider)?;
                let (mut token, identity) = authorize(&p, d, w.http, cancelled, open)?;
                w.check()?;
                let client = p.registration()?.client_id;
                let known = w.grants.iter().find(|g| {
                    g.issuer == p.issuer && g.client == client && g.subject == identity.subject
                });
                let mut selected = vec![];
                if let Some(old) = expected {
                    let old = w.grant(&old)?;
                    if old.feature != id
                        || old.subject != identity.subject
                        || old.issuer != p.issuer
                        || old.client != client
                    {
                        return Err(Error::Denied);
                    }
                    if write {
                        selected = old.selected.clone();
                    }
                }
                let mut grant = Grant {
                    account: known.map(|g| g.account.clone()).unwrap_or(random()?),
                    id: random()?,
                    issuer: p.issuer.clone(),
                    subject: identity.subject,
                    label: identity.label,
                    client: client.into(),
                    audience: p.audience.into(),
                    scopes: token.scopes.clone(),
                    refresh: token.refresh.take().ok_or(Error::Reconnect)?.to_string(),
                    feature: id.into(),
                    version: d.version,
                    selected,
                    writable: vec![],
                    revision: 1,
                    reconnect: false,
                };
                let choices = self.discover(&mut w, a, &mut grant, Some(token))?;
                grant
                    .selected
                    .retain(|id| choices.iter().any(|r| &r.id == id));
                self.picker = Some(Picker {
                    grant,
                    baseline: w.previous.clone(),
                    choices,
                    created: Instant::now(),
                });
            }
            Configure(id) => {
                let mut grant = w.grant(&id)?.clone();
                let a = adapter(&grant.feature)?;
                let choices = self.discover(&mut w, a, &mut grant, None)?;
                grant
                    .selected
                    .retain(|s| choices.iter().any(|r| r.id == *s));
                self.picker = Some(Picker {
                    grant,
                    baseline: w.previous.clone(),
                    choices,
                    created: Instant::now(),
                });
            }
            Toggle(i) => {
                let picker = self.picker.as_mut().ok_or(Error::Cancelled)?;
                // Active editing keeps setup alive.
                picker.created = Instant::now();
                let id = &picker.choices.get(i).ok_or(Error::Invalid)?.id;
                let selected = &mut picker.grant.selected;
                if selected.contains(id) {
                    selected.retain(|s| s != id);
                } else if selected.len() < 32 {
                    selected.push(id.clone());
                }
                // At the local 32-item cap, further selections are ignored and
                // the checklist re-renders unchanged.
            }
            Save => {
                let picker = self.picker.take().ok_or(Error::Cancelled)?;
                if picker.grant.selected.is_empty() {
                    self.picker = Some(picker);
                } else {
                    let mut g = picker.grant.clone();
                    g.writable.retain(|(id, _)| g.selected.contains(id));
                    drop(picker);
                    g.revision += 1;
                    w.grants.retain(|old| {
                        if old.account == g.account && old.feature == g.feature {
                            self.cache.remove(&old.id);
                            self.access.remove(&old.id);
                            false
                        } else {
                            true
                        }
                    });
                    w.replace(&g)?;
                }
            }
            Read(id) | Refresh(id) => {
                let mut g = w.grant(&id)?.clone();
                let a = adapter(&g.feature)?;
                if !g.matches(&provider(a.spec().provider)?, a.spec()) || g.selected.is_empty() {
                    return Err(Error::Denied);
                }
                let mut rows = vec![
                    row("Manage Connections", &g.label, "Back", Manage),
                    row(
                        "Change selection",
                        &format!(
                            "{} selected · choose what {} shows",
                            g.selected.len(),
                            a.spec().title
                        ),
                        "Edit",
                        Configure(id.clone()),
                    )
                    .with_icon("sliders"),
                ];
                let fresh = !force_refresh
                    && self.cache.get(&id).is_some_and(|c| {
                        c.revision == g.revision && c.when.elapsed() < Duration::from_secs(60)
                    });
                let result = if fresh {
                    Ok(None)
                } else {
                    self.load(&mut w, a, &mut g).map(Some)
                };
                w.check()?;
                match result {
                    Ok(None) => {}
                    Ok(Some(items)) => {
                        self.cache.insert(
                            id.clone(),
                            Cached {
                                when: Instant::now(),
                                rows: items,
                                revision: g.revision,
                            },
                        );
                    }
                    Err(Error::Offline | Error::Limited) => {
                        rows.push(row(
                            "Refresh unavailable",
                            "Offline or rate limited · Try again later",
                            "Retry",
                            Refresh(id.clone()),
                        ));
                    }
                    Err(e) => {
                        self.cache.remove(&id);
                        return Err(e);
                    }
                }
                if let Some(c) = self.cache.get(&id).filter(|c| c.revision == g.revision) {
                    rows.push(
                        row(
                            if c.rows.is_empty() {
                                "No results"
                            } else {
                                "Refresh"
                            },
                            &format!("{} · Updated {}s ago", g.label, c.when.elapsed().as_secs()),
                            "Refresh",
                            Refresh(id),
                        )
                        .with_icon("refresh-cw"),
                    );
                    rows.extend(c.rows.iter().cloned());
                }
                return Ok(rows);
            }
            Local => return shortcuts::rows(),
            Record(record, operation) => {
                let spec = if let Some(id) = record.grant_id() {
                    let g = w.grant(id)?;
                    Some((g, adapter(&g.feature)?.spec()))
                } else {
                    None
                };
                return record.execute(operation, spec, cancelled, open);
            }
            Meet(id, revision) => {
                let mut g = w.grant(&id)?.clone();
                let view = meet_view(adapter(&g.feature)?.spec())?;
                if g.revision != revision || g.selected.is_empty() {
                    return Err(Error::Denied);
                }
                let mut rows = vec![row("Manage Connections", &g.label, "Back", Manage)];
                rows.extend(self.load(&mut w, &view, &mut g)?);
                w.check()?;
                if rows.len() == 1 {
                    rows.push(row("No Meet links", "Next seven days", "Back", Manage));
                }
                return Ok(rows);
            }
            Open(id, revision, view, link) => {
                let g = w.grant(&id)?;
                let d = adapter(&g.feature)?.spec();
                if !g.matches(&provider(d.provider)?, d)
                    || g.revision != revision
                    || g.selected.is_empty()
                {
                    return Err(Error::Denied);
                }
                let spec = if view == d.id {
                    d
                } else if view == "google.meet" {
                    meet_view(d)?.definition()
                } else {
                    return Err(Error::Denied);
                };
                let target = destination(spec, &link)?;
                w.check()?;
                open(target.as_str())?;
            }
            Remove(id, account) => {
                let g = w.grant(&id)?;
                return Ok(vec![
                    row(
                        if account {
                            "Disconnect all tools for this account?"
                        } else {
                            "Turn off this tool?"
                        },
                        &g.label,
                        "Cancel",
                        Cancel,
                    ),
                    row(
                        if account {
                            "Disconnect account"
                        } else {
                            "Turn off"
                        },
                        if account {
                            "Provider revocation may also affect other devices and shared grants."
                        } else {
                            "Provider access may remain. Other tools stay connected."
                        },
                        "Confirm",
                        Confirm(id, account),
                    ),
                ]);
            }
            Confirm(id, account) => {
                let g = w.grant(&id)?.clone();
                self.picker = None;
                let mut removed = vec![];
                w.grants.retain(|old| {
                    if old.id == id || (account && g.account == old.account) {
                        self.cache.remove(&old.id);
                        self.access.remove(&old.id);
                        removed.push(old.clone());
                        false
                    } else {
                        true
                    }
                });
                w.save()?;
                if account {
                    let mut rows = vec![row("Disconnected locally", &g.label, "Done", Manage)];
                    for old in removed {
                        let Ok(p) = provider(issuer_provider(&old.issuer)) else {
                            continue;
                        };
                        w.check()?;
                        if !p.revoke.is_some_and(|s| {
                            w.http
                                .send(
                                    Url::parse(s).unwrap(),
                                    Request::Form(&[("token", &old.refresh)]),
                                )
                                .is_ok()
                        }) {
                            let who = provider_name(p.id);
                            rows.push(
                                row(
                                    &format!("Remove access at {who}"),
                                    &format!(
                                        "AeroCast couldn't revoke access automatically. Opens your {who} account settings."
                                    ),
                                    "Open",
                                    Manual(p.manual),
                                )
                                .with_icon(provider_icon(p.id)),
                            );
                            break;
                        }
                    }
                    return Ok(rows);
                }
            }
            Manual(url) => open(url)?,
        }
        w.check()?;
        if let Some(p) = &self.picker {
            let title = adapter(&p.grant.feature).map_or("this tool", |a| a.spec().title);
            let section = format!("Choose what {title} shows · {}", p.grant.label);
            let save = (!p.grant.selected.is_empty()).then_some(("Save", Intent(Save)));
            let with_save = |mut r: Row| {
                r.alternatives = save.clone().into_iter().collect();
                r
            };
            let mut rows = vec![];
            for (i, r) in p.choices.iter().enumerate() {
                let on = p.grant.selected.contains(&r.id);
                let access = if p.grant.feature == "google.calendar" && p.grant.version == 2 {
                    if p.grant.writable.iter().any(|(id, _)| id == &r.id) {
                        "Can create events"
                    } else {
                        "Read only"
                    }
                } else {
                    ""
                };
                let mut item = row(
                    &r.label,
                    access,
                    if on { "Deselect" } else { "Select" },
                    Toggle(i),
                )
                .in_group(&section);
                item.checked = Some(on);
                rows.push(with_save(item));
            }
            if p.choices.is_empty() {
                rows.push(
                    row(
                        "Nothing to choose",
                        "This account has nothing AeroCast can show. Check access in your provider account.",
                        "Back",
                        Cancel,
                    )
                    .in_group(&section)
                    .with_icon("info"),
                );
            }
            let permission =
                adapter(&p.grant.feature).map_or("", |a| p.grant.consent_spec(a.spec()).permission);
            rows.push(with_save(
                row("About this access", permission, "OK", Stay)
                    .in_group("Setup")
                    .with_icon("info"),
            ));
            rows.push(with_save(
                row(
                    "Cancel setup",
                    &format!(
                        "Discard this sign-in for {}. Nothing is saved.",
                        p.grant.label
                    ),
                    "Cancel",
                    Cancel,
                )
                .in_group("Setup")
                .with_icon("log-out"),
            ));
            return Ok(rows);
        }
        let mut rows = vec![];
        let mut connected = HashSet::new();
        let mut grants: Vec<&Grant> = w
            .grants
            .iter()
            .filter(|g| filter.as_ref().is_none_or(|id| id == &g.feature))
            .collect();
        // Group by account, not label: one account keeps one heading and one
        // set of account-wide actions even if its grants carry different labels.
        let mut heading: HashMap<&str, String> = HashMap::new();
        for g in &grants {
            heading.entry(g.account.as_str()).or_insert_with(|| {
                format!(
                    "{} · {}",
                    g.label,
                    provider_name(issuer_provider(&g.issuer))
                )
            });
        }
        // Two accounts with the same email and provider get a distinguishing suffix.
        let mut accounts: Vec<&str> = heading.keys().copied().collect();
        accounts.sort_by(|a, b| heading[a].cmp(&heading[b]).then(a.cmp(b)));
        let mut seen: HashMap<String, usize> = HashMap::new();
        for account in &accounts {
            let base = heading[account].clone();
            let count = seen.entry(base.clone()).or_insert(0);
            *count += 1;
            if *count > 1 {
                heading.insert(account, format!("{base} · account {count}"));
            }
        }
        let rank: HashMap<&str, usize> =
            accounts.iter().enumerate().map(|(i, a)| (*a, i)).collect();
        grants.sort_by(|a, b| {
            rank[a.account.as_str()]
                .cmp(&rank[b.account.as_str()])
                .then(a.feature.cmp(&b.feature))
        });
        for (n, g) in grants.iter().enumerate() {
            let id = &g.id;
            let section = heading[g.account.as_str()].as_str();
            if let Ok(a) = adapter(&g.feature) {
                let d = a.spec();
                let p = provider(d.provider)?;
                let icon = feature_icon(d.id);
                connected.insert(d.id);
                if g.matches(&p, d) {
                    let status = self
                        .cache
                        .get(id)
                        .map(|c| format!("Updated {}s ago", c.when.elapsed().as_secs()))
                        .unwrap_or("Ready".into());
                    rows.push(
                        row(
                            d.title,
                            &format!(
                                "Connected · {} selected · {status}. Press Enter to open.",
                                g.selected.len()
                            ),
                            "Open",
                            Read(id.clone()),
                        )
                        .in_group(section)
                        .with_icon(icon)
                        .with_badge("Connected"),
                    );
                    if d.id == "google.calendar" && g.version == 1 {
                        rows.push(
                            row(
                                "Enable event creation",
                                &g.label,
                                "Review permissions",
                                ReviewWrite(id.clone()),
                            )
                            .in_group(section)
                            .with_icon(icon),
                        );
                    }
                    if d.id == "google.calendar" && meet_view(d).is_ok() {
                        rows.push(
                            row(
                                "Meet links",
                                "Find Google Meet links in your selected calendars. Check which browser account is signed in before joining.",
                                "Open",
                                Meet(id.clone(), g.revision),
                            )
                            .in_group(section)
                            .with_icon("calendar"),
                        );
                    }
                    rows.push(
                        row(
                            "Change selection",
                            &format!("Choose what {} shows", d.title),
                            "Edit",
                            Configure(id.clone()),
                        )
                        .in_group(section)
                        .with_icon("sliders"),
                    );
                } else if p
                    .registration()
                    .ok()
                    .is_some_and(|r| r.client_id == g.client)
                {
                    rows.push(
                        row(
                            d.title,
                            "Needs reconnecting. Permissions or app registration changed.",
                            "Reconnect",
                            if d.id == "google.calendar" && g.version == 2 {
                                ReviewWrite(id.clone())
                            } else {
                                Consent(d.id, Some(id.clone()))
                            },
                        )
                        .in_group(section)
                        .with_icon(icon)
                        .with_badge("Reconnect"),
                    );
                }
            }
            let name = adapter(&g.feature).map_or("this tool", |a| a.spec().title);
            rows.push(
                row(
                    &format!("Turn off {name}"),
                    "Stops loading and clears its local data. Other tools on this account stay connected.",
                    "Review",
                    Remove(id.clone(), false),
                )
                .in_group(section)
                .with_icon("power"),
            );
            // Account-wide actions appear once, after the account's last tool.
            if grants
                .get(n + 1)
                .is_none_or(|next| next.account != g.account)
            {
                if let Ok(p) = provider(issuer_provider(&g.issuer)) {
                    let who = provider_name(p.id);
                    rows.push(
                        row(
                            &format!("Manage at {who}"),
                            &format!(
                                "Opens your {who} account settings to remove AeroCast's access. This may affect other devices."
                            ),
                            "Open",
                            Manual(p.manual),
                        )
                        .in_group(section)
                        .with_icon(provider_icon(p.id)),
                    );
                }
                rows.push(
                    row(
                        "Disconnect account",
                        &format!("Remove {} and all its tools from AeroCast", g.label),
                        "Review",
                        Remove(id.clone(), true),
                    )
                    .in_group(section)
                    .with_icon("log-out"),
                );
            }
        }
        let mut another = vec![];
        for a in all {
            let d = a.spec();
            if filter.as_ref().is_some_and(|id| id != d.id) {
                continue;
            }
            if provider(d.provider)?.registration().is_ok() {
                if connected.contains(d.id) {
                    another.push(
                        row(
                            d.title,
                            &format!("Connect a different account to {}", d.title),
                            "Connect",
                            Consent(d.id, None),
                        )
                        .in_group("Add another account")
                        .with_icon("user"),
                    );
                } else {
                    rows.push(
                        row(d.title, d.permission, "Set up", Consent(d.id, None))
                            .in_group("Available")
                            .with_icon(feature_icon(d.id)),
                    );
                }
            }
        }
        rows.extend(another);
        if filter.is_none() && shortcuts::configured() {
            rows.push(
                row(
                    "Local shortcuts",
                    "Uses your local file and current app or browser account",
                    "Browse",
                    Local,
                )
                .in_group("Other")
                .with_icon("link"),
            );
        }
        if rows.is_empty() {
            rows.push(row(
                "No connections available",
                "This build has no registered tools. No account access requested.",
                "Reload",
                Manage,
            ));
        }
        Ok(rows)
    }
}
