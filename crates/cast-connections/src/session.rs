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
mod shortcuts;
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
    revision: u64,
    reconnect: bool,
}
impl Grant {
    fn matches(&self, p: &Provider, d: Definition) -> bool {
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
    Configure(String),
    Toggle(usize),
    Save,
    Cancel,
    Read(String),
    Refresh(String),
    Meet(String, u64),
    Open(String, u64, &'static str, String),
    Local,
    Shortcut(String),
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
}
pub struct Row {
    pub title: String,
    pub detail: String,
    pub action: &'static str,
    pub intent: Intent,
}
fn row(title: &str, detail: &str, action: &'static str, cmd: Command) -> Row {
    Row {
        title: clean(title),
        detail: clean(detail),
        action,
        intent: Intent(cmd),
    }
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
        let result = self.scoped(w, a.spec(), g, None, provisional, |client| {
            let mut choices = vec![];
            let mut seen = HashSet::new();
            let mut cursor = None;
            for _ in 0..10 {
                client.check()?;
                let page = a.resources(client, cursor.as_deref())?;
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
                    for (display, action) in page.items.into_iter().take(remaining) {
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
                        remaining -= 1;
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
        let p = provider(d.provider)?;
        let grant_spec = if d.id == "google.meet" {
            let parent = connector_google_calendar::connector().definition();
            meet_view(parent)?;
            parent
        } else {
            d
        };
        if !g.matches(&p, grant_spec)
            || resource.is_some_and(|r| !g.selected.iter().any(|s| s == r))
        {
            return Err(Error::Denied);
        }
        let cancelled = w.cancelled;
        let budget = self.budgets.entry(g.account.clone()).or_default();
        let result = run(&mut Scoped {
            spec: d,
            resource,
            children: HashSet::new(),
            cancelled,
            read: &mut |url| {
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
                    match w.http.send(url.clone(), Request::Get(&token.access)) {
                        Err(Error::Reconnect) if attempt == 0 => {
                            self.access.remove(&g.id);
                        }
                        other => return other,
                    }
                }
                Err(Error::Reconnect)
            },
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
            x.created.elapsed() > Duration::from_secs(300) || x.baseline != w.previous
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
            Cancel => self.picker = None,
            Consent(id, expected) => {
                let d = adapter(id)?.spec();
                let p = provider(d.provider)?;
                p.registration()?;
                return Ok(vec![
                    row(
                        &format!("Connect {} · {}", d.title, p.id),
                        &format!(
                            "{} Read only in this private view. Your provider also shares your account identity.",
                            d.permission
                        ),
                        "Continue in browser",
                        Connect(id, expected),
                    ),
                    row(
                        "Requested permissions",
                        &[p.baseline, d.scopes].concat().join(" "),
                        "Back",
                        Cancel,
                    ),
                    row(
                        "Cancel",
                        "No global search, widgets or notifications",
                        "Cancel",
                        Cancel,
                    ),
                ]);
            }
            Connect(id, expected) => {
                self.picker = None;
                let a = adapter(id)?;
                let d = a.spec();
                let p = provider(d.provider)?;
                let (mut token, identity) = authorize(&p, d, w.http, cancelled, open)?;
                w.check()?;
                let client = p.registration()?.client_id;
                let known = w.grants.iter().find(|g| {
                    g.issuer == p.issuer && g.client == client && g.subject == identity.subject
                });
                if let Some(old) = expected {
                    let old = w.grant(&old)?;
                    if old.feature != id
                        || old.subject != identity.subject
                        || old.issuer != p.issuer
                        || old.client != client
                    {
                        return Err(Error::Denied);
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
                    selected: vec![],
                    revision: 1,
                    reconnect: false,
                };
                let choices = self.discover(&mut w, a, &mut grant, Some(token))?;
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
                let id = &picker.choices.get(i).ok_or(Error::Invalid)?.id;
                let selected = &mut picker.grant.selected;
                if selected.contains(id) {
                    selected.retain(|s| s != id);
                } else if selected.len() < 32 {
                    selected.push(id.clone());
                } else {
                    return Err(Error::Limited);
                }
            }
            Save => {
                let mut g = self.picker.take().ok_or(Error::Cancelled)?.grant;
                if g.selected.is_empty() {
                    return Err(Error::Denied);
                }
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
            Read(id) | Refresh(id) => {
                let mut g = w.grant(&id)?.clone();
                let a = adapter(&g.feature)?;
                if !g.matches(&provider(a.spec().provider)?, a.spec()) || g.selected.is_empty() {
                    return Err(Error::Denied);
                }
                let mut rows = vec![row("Manage Connections", &g.label, "Back", Manage)];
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
                    rows.push(row(
                        if c.rows.is_empty() {
                            "No results"
                        } else {
                            "Refresh"
                        },
                        &format!("{} · Updated {}s ago", g.label, c.when.elapsed().as_secs()),
                        "Refresh",
                        Refresh(id),
                    ));
                    rows.extend(
                        c.rows
                            .iter()
                            .map(|r| row(&r.title, &r.detail, r.action, r.intent.0.clone())),
                    );
                }
                return Ok(rows);
            }
            Local => return shortcuts::rows(),
            Shortcut(link) => {
                let rows = shortcuts::rows()?;
                if !rows
                    .iter()
                    .any(|r| matches!(&r.intent.0, Shortcut(current) if current == &link))
                {
                    return Err(Error::Denied);
                }
                w.check()?;
                open(&link)?;
                return Ok(rows);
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
                            "Disable this tool?"
                        },
                        &g.label,
                        "Cancel",
                        Cancel,
                    ),
                    row(
                        if account {
                            "Disconnect account"
                        } else {
                            "Disable locally"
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
                        let p = if old.issuer == "https://accounts.google.com" {
                            provider("google")?
                        } else {
                            provider("microsoft")?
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
                            rows.push(row(
                                "Remove access at provider",
                                p.manual,
                                "Open provider",
                                Manual(p.manual),
                            ));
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
            let mut rows = vec![
                row("Cancel setup", &p.grant.label, "Cancel", Cancel),
                row(
                    "Provider grant · Local selection only filters this view",
                    &p.grant.scopes.join(" "),
                    "Cancel",
                    Cancel,
                ),
            ];
            for (i, r) in p.choices.iter().enumerate() {
                let on = p.grant.selected.contains(&r.id);
                rows.push(row(
                    &r.label,
                    if on { "Selected" } else { "Off" },
                    if on { "Deselect" } else { "Select" },
                    Toggle(i),
                ));
            }
            if !p.grant.selected.is_empty() {
                rows.push(row("Save selection", "Enable private view", "Save", Save));
            } else if p.choices.is_empty() {
                rows.push(row(
                    "No resources available",
                    "Check access at your provider",
                    "Back",
                    Cancel,
                ));
            }
            return Ok(rows);
        }
        let mut rows = vec![];
        for g in &w.grants {
            if filter.as_ref().is_some_and(|id| id != &g.feature) {
                continue;
            }
            let id = &g.id;
            if let Ok(a) = adapter(&g.feature) {
                let d = a.spec();
                let p = provider(d.provider)?;
                let label = format!("{} · {}", g.label, d.title);
                if g.matches(&p, d) {
                    let status = self
                        .cache
                        .get(id)
                        .map(|c| format!("Updated {}s ago", c.when.elapsed().as_secs()))
                        .unwrap_or("Connected".into());
                    rows.push(row(
                        &label,
                        &format!("{status} · {} selected", g.selected.len()),
                        "Open private view",
                        Read(id.clone()),
                    ));
                    if d.id == "google.calendar" && meet_view(d).is_ok() {
                        rows.push(row(
                            "Find Meet links in selected calendars",
                            &format!("{} · Check your browser account before joining", g.label),
                            "Load meetings",
                            Meet(id.clone(), g.revision),
                        ));
                    }
                    rows.push(row(
                        "Choose resources",
                        &g.scopes.join(" "),
                        "Edit selection",
                        Configure(id.clone()),
                    ));
                } else if p
                    .registration()
                    .ok()
                    .is_some_and(|r| r.client_id == g.client)
                {
                    rows.push(row(
                        &label,
                        "Permission or registration changed",
                        "Reconnect",
                        Consent(d.id, Some(id.clone())),
                    ));
                }
                rows.push(row(
                    "Remove access at provider",
                    "May affect other tools and devices",
                    "Open provider",
                    Manual(p.manual),
                ));
            }
            rows.push(row(
                &format!("Disable {}", g.feature),
                &g.label,
                "Review",
                Remove(id.clone(), false),
            ));
            rows.push(row(
                "Disconnect account",
                &g.label,
                "Review",
                Remove(id.clone(), true),
            ));
        }
        for a in all {
            let d = a.spec();
            if filter.as_ref().is_some_and(|id| id != d.id) {
                continue;
            }
            if provider(d.provider)?.registration().is_ok() {
                rows.push(row(
                    d.title,
                    d.permission,
                    "Review permissions",
                    Consent(d.id, None),
                ));
            }
        }
        if filter.is_none() && shortcuts::configured() {
            rows.push(row(
                "Local shortcuts",
                "Uses your local file and current app or browser account",
                "Browse",
                Local,
            ));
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
