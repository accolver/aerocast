use crate::*;
use serde::Deserialize;

#[cfg(test)]
mod tests;

const API: &str = "https://api.cloudflare.com";
const DASHBOARD: &str = "https://dash.cloudflare.com";

struct Cloudflare;

pub fn connector() -> impl Connector {
    Cloudflare
}

#[derive(Deserialize)]
struct Account {
    id: String,
}

#[derive(Deserialize)]
struct Zone {
    id: String,
    name: String,
    account: Account,
}

#[derive(Deserialize)]
struct Pagination {
    page: u32,
    total_pages: u32,
}

#[derive(Deserialize)]
struct Envelope<T> {
    success: bool,
    result: T,
    result_info: Option<Pagination>,
}

fn tag(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Zone {
    fn validate(&self) -> Result<()> {
        // Only ASCII DNS labels (including punycode) may enter the dashboard path.
        if !tag(&self.id)
            || !tag(&self.account.id)
            || self.name.len() > 253
            || !self.name.contains('.')
            || !self.name.split('.').all(|label| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

impl Connector for Cloudflare {
    type Record = Zone;

    fn definition(&self) -> Definition {
        Definition {
            id: "cloudflare.zones",
            version: 1,
            provider: "cloudflare",
            title: "Cloudflare Zones",
            permission: "Read zone details and configuration for all zones in the grant. Your selection limits which zones appear here.",
            scopes: &["zone.read"],
            links: &[DASHBOARD],
            operations: &[
                Operation {
                    name: "zones",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/client/v4/zones",
                    query: &["per_page=50", "page"],
                },
                Operation {
                    name: "zone",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/client/v4/zones/{resource}",
                    query: &[],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        let page = cursor.unwrap_or("1");
        let number = page.parse::<u32>().map_err(|_| Error::Invalid)?;
        if !(1..=10).contains(&number) || number.to_string() != page {
            return Err(Error::Invalid);
        }
        c.check()?;
        let data = c.get("zones", &[("page", page)])?;
        c.check()?;
        let response: Envelope<Vec<Zone>> =
            serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        let info = response.result_info.ok_or(Error::Invalid)?;
        if !response.success
            || info.page != number
            || response.result.len() > 50
            || (number > info.total_pages
                && !(number == 1 && info.total_pages == 0 && response.result.is_empty()))
        {
            return Err(Error::Invalid);
        }
        let mut items = Vec::with_capacity(response.result.len());
        for zone in response.result {
            zone.validate()?;
            items.push(Resource {
                id: zone.id,
                label: format!("{} · {}", zone.name, zone.account.id),
            });
        }
        Ok(Page {
            items,
            next: (number < info.total_pages.min(10)).then(|| (number + 1).to_string()),
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Zone>> {
        c.check()?;
        if !tag(resource) || cursor.is_some() {
            return Err(Error::Invalid);
        }
        if bounds.remaining == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        let data = c.get("zone", &[])?;
        c.check()?;
        let response: Envelope<Zone> = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        if !response.success || response.result.id != resource {
            return Err(Error::Invalid);
        }
        response.result.validate()?;
        Ok(Page {
            items: vec![response.result],
            next: None,
        })
    }

    fn present(&self, record: &Zone) -> Display {
        Display {
            title: record.name.clone(),
            detail: format!("Cloudflare · {}", record.account.id),
        }
    }

    fn act(&self, record: &Zone) -> Action {
        Action::Open(format!(
            "{DASHBOARD}/{}/{}/",
            record.account.id, record.name
        ))
    }
}
