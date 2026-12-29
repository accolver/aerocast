use crate::*;

struct Salesforce;

pub fn connector() -> impl Connector {
    Salesforce
}

// One reviewed production My Domain per build. Never route using response URLs.
const ORIGIN: &str = match option_env!("AEROCAST_SALESFORCE_ORIGIN") {
    Some(origin) => origin,
    None => "",
};

fn production_domain(origin: &str) -> bool {
    origin
        .strip_prefix("https://")
        .and_then(|host| host.strip_suffix(".my.salesforce.com"))
        .is_some_and(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

const OPERATIONS: &[Operation] = &[
    Operation {
        name: "objects",
        phase: Phase::Discover,
        origin: ORIGIN,
        path: "/services/data/v68.0/sobjects",
        query: &[],
    },
    Operation {
        name: "recent",
        phase: Phase::Fetch,
        origin: ORIGIN,
        path: "/services/data/v68.0/sobjects/{resource}",
        query: &[],
    },
];

#[derive(Clone, Copy)]
enum Object {
    Account,
    Opportunity,
}

impl Object {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "Account" => Some(Self::Account),
            "Opportunity" => Some(Self::Opportunity),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Account => "Recent accounts",
            Self::Opportunity => "Recent opportunities",
        }
    }
}

struct Record {
    object: Object,
    name: String,
}

impl Connector for Salesforce {
    type Record = Record;

    fn definition(&self) -> Definition {
        Definition {
            id: "salesforce.recent",
            version: 1,
            provider: "salesforce",
            title: "Recent Salesforce records",
            permission: "Read object metadata and recent names and IDs for each record type you select. Salesforce API access also permits other reads and writes allowed by your user.",
            scopes: &["api"],
            links: &[],
            operations: if production_domain(ORIGIN) {
                OPERATIONS
            } else {
                &[]
            },
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        c.check()?;
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        let data = c.get("objects", &[])?;
        c.check()?;
        let mut items = Vec::new();
        for entry in data["sobjects"].as_array().ok_or(Error::Invalid)? {
            let name = entry["name"].as_str().ok_or(Error::Invalid)?;
            let Some(object) = Object::parse(name) else {
                continue;
            };
            if entry["retrieveable"].as_bool().ok_or(Error::Invalid)?
                && !items.iter().any(|r: &Resource| r.id == name)
            {
                items.push(Resource {
                    id: name.into(),
                    label: object.label().into(),
                });
            }
        }
        Ok(Page { items, next: None })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Record>> {
        c.check()?;
        let object = Object::parse(resource).ok_or(Error::Denied)?;
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        let mut items = Vec::new();
        if bounds.remaining == 0 {
            return Ok(Page { items, next: None });
        }
        let data = c.get("recent", &[])?;
        c.check()?;
        if data["objectDescribe"]["name"] != resource {
            return Err(Error::Invalid);
        }
        let recent = data["recentItems"].as_array().ok_or(Error::Invalid)?;
        for row in recent.iter().take(bounds.remaining.min(50)) {
            if row["attributes"]["type"] != resource {
                return Err(Error::Invalid);
            }
            let name = row["Name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.contains(char::is_control))
                .ok_or(Error::Invalid)?;
            items.push(Record {
                object,
                name: name.into(),
            });
        }
        Ok(Page { items, next: None })
    }

    fn present(&self, record: &Record) -> Display {
        Display {
            title: record.name.clone(),
            detail: record.object.label().into(),
        }
    }

    fn act(&self, _: &Record) -> Action {
        Action::None
    }
}

#[cfg(test)]
mod tests;
