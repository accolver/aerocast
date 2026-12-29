//! Local handoff only. A view's filters and the signed-in user belong to monday.com.
use crate::*;
use std::num::NonZeroU64;

pub struct BoardView {
    account: String,
    board: NonZeroU64,
    view: NonZeroU64,
}

fn id(raw: &str) -> Result<NonZeroU64> {
    let value = raw.parse::<NonZeroU64>().map_err(|_| Error::Invalid)?;
    if value.to_string() != raw {
        return Err(Error::Invalid);
    }
    Ok(value)
}

impl BoardView {
    /// Supply the account slug independently of the selected view link.
    pub fn parse(account: &str, link: &str) -> Result<Self> {
        if account.is_empty()
            || account.len() > 63
            || account.starts_with('-')
            || account.ends_with('-')
            || account.starts_with("xn--")
            || !account
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(Error::Invalid);
        }
        let (board, view) = link
            .strip_prefix(&format!("https://{account}.monday.com/boards/"))
            .and_then(|path| path.split_once("/views/"))
            .ok_or(Error::Invalid)?;
        Ok(Self {
            account: account.into(),
            board: id(board)?,
            view: id(view)?,
        })
    }

    pub fn present(&self) -> Display {
        Display {
            title: "monday.com board view — Open in app".into(),
            detail: format!(
                "{} · Board {} · View {}",
                self.account, self.board, self.view
            ),
        }
    }

    pub fn act(&self) -> Action {
        Action::Open(format!(
            "https://{}.monday.com/boards/{}/views/{}",
            self.account, self.board, self.view
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_views_are_account_bound() {
        for account in ["demo-one", "demo2"] {
            let link = format!("https://{account}.monday.com/boards/18412502537/views/42");
            let view = BoardView::parse(account, &link).unwrap();
            assert!(view.present().title.contains("Open in app"));
            assert!(matches!(view.act(), Action::Open(url) if url == link));
            assert!(BoardView::parse("other", &link).is_err());
        }
    }

    #[test]
    fn rejects_ambiguous_or_untrusted_destinations() {
        for link in [
            "",
            "http://demo.monday.com/boards/1/views/2",
            "https://demo.monday.com@evil.invalid/boards/1/views/2",
            "https://demo.monday.com.evil.invalid/boards/1/views/2",
            "https://demo.monday.com/login",
            "https://demo.monday.com/boards/1/views/2?redirect=elsewhere",
            "https://demo.monday.com/boards/1/views/2#fragment",
            "https://demo.monday.com/boards/1/views/2/../../login",
            "https://demo.monday.com/boards/0/views/2",
            "https://demo.monday.com/boards/1/views/02",
            "https://demo.monday.com/boards/%31/views/2",
            "https://demo.monday.com/boards/1/views/18446744073709551616",
        ] {
            assert!(BoardView::parse("demo", link).is_err());
        }
        for slug in [
            "",
            "demo.other",
            "evil.invalid/",
            "demo@",
            "-demo",
            "xn--demo",
        ] {
            let link = format!("https://{slug}.monday.com/boards/1/views/2");
            assert!(BoardView::parse(slug, &link).is_err());
        }
    }
}
