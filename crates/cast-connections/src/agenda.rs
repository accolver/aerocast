use jiff::Zoned;

/// A single expanded occurrence. Never persisted or indexed in the catalog.
pub struct Occurrence {
    pub title: String,
    pub start: Zoned,
    pub end: Zoned,
    pub all_day: bool,
    pub location: String,
    pub description: String,
    pub video: Vec<String>,
    pub open_url: Option<String>,
    pub source_app: Option<String>,
}
