//! Direct desktop connections. Only the daemon owns a Session.
#![doc = include_str!("../../../docs/connector-implementation.md")]
#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_types,
    reason = "OAuth deadlines, token lifetimes and rate limits use the real monotonic clock"
)]
mod oauth;
mod agenda;
pub use agenda::Occurrence;
mod providers;
mod session;
mod transport;
pub use session::{CalendarEvent, Intent, Row, Session, available, calendar_destinations};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Cancelled,
    Denied,
    Offline,
    Limited,
    Invalid,
    Reconnect,
    Locked,
    Unsupported,
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy)]
pub struct Definition {
    pub id: &'static str,
    pub version: u32,
    pub provider: &'static str,
    pub title: &'static str,
    pub permission: &'static str,
    pub scopes: &'static [&'static str],
    pub operations: &'static [Operation],
    pub links: &'static [&'static str],
}

#[derive(Clone, Copy)]
pub struct Operation {
    pub name: &'static str,
    pub origin: &'static str,
    pub path: &'static str,
    pub query: &'static [&'static str],
    pub phase: Phase,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Discover,
    Fetch,
}

pub struct Resource {
    pub id: String,
    pub label: String,
}
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
}
pub struct Display {
    pub title: String,
    pub detail: String,
}
pub enum Action {
    Open(String),
    None,
}
pub struct Bounds {
    pub now: i64,
    pub remaining: usize,
}

pub trait Client {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<serde_json::Value>;
    fn check(&self) -> Result<()>;
}

pub trait Connector: Send + Sync + 'static {
    type Record;
    fn definition(&self) -> Definition;
    fn discover(&self, client: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>>;
    fn fetch(
        &self,
        client: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Self::Record>>;
    fn present(&self, record: &Self::Record) -> Display;
    /// A separately copyable part of the displayed metadata, never a raw payload.
    fn copy_field(&self, _: &Self::Record) -> Option<(&'static str, String)> {
        None
    }
    fn act(&self, record: &Self::Record) -> Action;
}

struct Presented {
    display: Display,
    action: Action,
    field: Option<(&'static str, String)>,
}

trait Adapter: Send + Sync {
    fn spec(&self) -> Definition;
    fn resources(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>>;
    fn records(
        &self,
        c: &mut dyn Client,
        id: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Presented>>;
}
impl<T: Connector> Adapter for T {
    fn spec(&self) -> Definition {
        self.definition()
    }
    fn resources(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        self.discover(c, cursor)
    }
    fn records(
        &self,
        c: &mut dyn Client,
        id: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Presented>> {
        let page = self.fetch(c, id, bounds, cursor)?;
        Ok(Page {
            next: page.next,
            items: page
                .items
                .iter()
                .map(|r| Presented {
                    display: self.present(r),
                    action: self.act(r),
                    field: self.copy_field(r),
                })
                .collect(),
        })
    }
}
include!(concat!(env!("OUT_DIR"), "/modules.rs"));
