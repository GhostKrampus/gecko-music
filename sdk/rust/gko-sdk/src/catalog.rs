//! Browse and search (`catalog`): what a streaming service offers beyond
//! the person's library (Spotify, `YouTube` Music, TIDAL, Bandcamp, radio…).
//!
//! Methods (all take `settings`):
//!
//! * `home` `{}` → a [`Page`] of shelves (rows of items) for the start page.
//! * `search` `{query, kinds?, offset?, limit?}` → a [`Page`].
//! * `browse` `{id, offset?, limit?}` → a [`Page`]: an album's tracks, a
//!   playlist, an artist's albums, a shelf's "see all".
//! * `item` `{id}` → one [`Item`] with full details.
//!
//! Playable items carry a `uri`, usually a package URI resolved at play
//! time (see [`crate::stream`]). Items with `browse: true` open with
//! `browse`.

use serde::{Deserialize, Serialize};

/// What an item is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    #[default]
    Track,
    Album,
    Artist,
    Playlist,
    Radio,
    Podcast,
    Episode,
    /// A folder or category.
    Folder,
}

/// One thing in a list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Item {
    pub id: String,
    pub kind: ItemKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Cover image: an https URL, or a file name in the artwork folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Playable: what the player opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    /// Opens a page with `browse`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub browse: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    /// "FLAC 24/96", "Dolby Atmos", "Explicit"… shown as small badges.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<String>,
}

impl Item {
    pub fn track(id: impl Into<String>, title: impl Into<String>, uri: impl Into<String>) -> Item {
        Item {
            id: id.into(),
            kind: ItemKind::Track,
            title: title.into(),
            uri: Some(uri.into()),
            ..Default::default()
        }
    }

    /// An album, artist, playlist or folder that opens with `browse`.
    pub fn container(kind: ItemKind, id: impl Into<String>, title: impl Into<String>) -> Item {
        Item {
            id: id.into(),
            kind,
            title: title.into(),
            browse: true,
            ..Default::default()
        }
    }

    #[must_use]
    pub fn subtitle(mut self, s: impl Into<String>) -> Item {
        self.subtitle = Some(s.into());
        self
    }

    #[must_use]
    pub fn image(mut self, s: impl Into<String>) -> Item {
        self.image = Some(s.into());
        self
    }
}

/// A row of items with a title ("Made for you", "New releases").
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Shelf {
    pub title: String,
    pub items: Vec<Item>,
    /// `browse` id for "See all".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
}

/// A page: a header item, shelves and/or a flat list, and paging.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Page {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shelves: Vec<Shelf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Item>,
    /// Offset for the next page of `items`, if there is more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
}

impl Shelf {
    #[must_use]
    pub fn new(title: impl Into<String>, items: Vec<Item>) -> Shelf {
        Shelf {
            title: title.into(),
            items,
            more: None,
        }
    }
}

impl Page {
    /// A flat list of items.
    #[must_use]
    pub fn list(items: Vec<Item>) -> Page {
        Page {
            items,
            ..Page::default()
        }
    }

    /// Shelves, as on a home page.
    #[must_use]
    pub fn shelves(shelves: Vec<Shelf>) -> Page {
        Page {
            shelves,
            ..Page::default()
        }
    }

    #[must_use]
    pub fn with_header(mut self, header: Item) -> Page {
        self.header = Some(header);
        self
    }

    /// More items start at `offset`.
    #[must_use]
    pub fn with_next(mut self, offset: Option<u64>) -> Page {
        self.next = offset;
        self
    }
}

/// What `search` gets.
#[derive(Debug, Clone, Default, Deserialize)]
#[non_exhaustive]
pub struct SearchInput {
    #[serde(default)]
    pub settings: serde_json::Value,
    pub query: String,
    #[serde(default)]
    pub kinds: Vec<ItemKind>,
    #[serde(default)]
    pub offset: u64,
    #[serde(default = "default_limit")]
    pub limit: u64,
}

/// What `browse` gets.
#[derive(Debug, Clone, Default, Deserialize)]
#[non_exhaustive]
pub struct BrowseInput {
    #[serde(default)]
    pub settings: serde_json::Value,
    pub id: String,
    #[serde(default)]
    pub offset: u64,
    #[serde(default = "default_limit")]
    pub limit: u64,
}

fn default_limit() -> u64 {
    50
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn json_shape() {
        let p = Page {
            shelves: vec![Shelf {
                title: "New".into(),
                items: vec![
                    Item::container(ItemKind::Album, "al1", "Night Ferry").subtitle("Juno Vale")
                ],
                more: None,
            }],
            next: Some(50),
            ..Default::default()
        };
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(
            v["shelves"][0]["items"][0],
            json!({"id": "al1", "kind": "album", "title": "Night Ferry", "subtitle": "Juno Vale", "browse": true})
        );
        let s: SearchInput =
            serde_json::from_value(json!({"query": "x", "kinds": ["track"]})).unwrap();
        assert_eq!(s.limit, 50);
    }
}
