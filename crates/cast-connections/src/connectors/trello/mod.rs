//! Read-only Trello cards. Desktop registration gates are in README.md.
use crate::*;
use serde_json::Value;

struct Trello;

pub fn connector() -> impl Connector {
    Trello
}

struct Card {
    name: String,
    short_link: String,
}

fn board_id(id: &str) -> bool {
    id.len() == 24 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn name(item: &Value) -> Result<String> {
    item["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or(Error::Invalid)
}

impl Connector for Trello {
    type Record = Card;

    fn definition(&self) -> Definition {
        Definition {
            id: "trello.cards",
            version: 1,
            provider: "trello",
            title: "Trello Cards",
            permission: "List open boards and show card titles on selected boards. Trello grants read access to all accessible boards, including card contents.",
            scopes: &["read:board:trello"],
            links: &["https://trello.com"],
            operations: &[
                Operation {
                    name: "boards",
                    phase: Phase::Discover,
                    origin: "https://api.trello.com",
                    path: "/1/members/me/boards",
                    query: &["filter=open", "fields=name"],
                },
                Operation {
                    name: "cards",
                    phase: Phase::Fetch,
                    origin: "https://api.trello.com",
                    path: "/1/boards/{resource}/cards",
                    query: &["filter=open", "fields=name,idBoard,shortLink", "limit"],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        c.check()?;
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        let data = c.get("boards", &[])?;
        c.check()?;
        let mut items = Vec::new();
        for board in data.as_array().ok_or(Error::Invalid)? {
            c.check()?;
            let id = board["id"].as_str().ok_or(Error::Invalid)?;
            if !board_id(id) {
                return Err(Error::Invalid);
            }
            items.push(Resource {
                id: id.to_owned(),
                label: name(board)?,
            });
        }
        Ok(Page { items, next: None })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Card>> {
        c.check()?;
        if cursor.is_some() || !board_id(resource) {
            return Err(Error::Invalid);
        }
        // The nested cards endpoint accepts the entire selection budget in one request.
        let count = bounds.remaining.min(50);
        let mut items = Vec::new();
        if count == 0 {
            return Ok(Page { items, next: None });
        }
        let limit = count.to_string();
        let data = c.get("cards", &[("limit", limit.as_str())])?;
        c.check()?;
        for card in data.as_array().ok_or(Error::Invalid)?.iter().take(count) {
            c.check()?;
            if card["idBoard"].as_str() != Some(resource) {
                return Err(Error::Invalid);
            }
            let key = card["shortLink"].as_str().ok_or(Error::Invalid)?;
            if key.len() != 8 || !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(Error::Invalid);
            }
            items.push(Card {
                name: name(card)?,
                short_link: key.to_owned(),
            });
        }
        Ok(Page { items, next: None })
    }

    fn present(&self, card: &Card) -> Display {
        Display {
            title: card.name.clone(),
            detail: "Trello card".into(),
        }
    }

    fn act(&self, card: &Card) -> Action {
        Action::Open(format!("https://trello.com/c/{}", card.short_link))
    }
}

#[cfg(test)]
mod tests;
