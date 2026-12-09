//! Aidoku source wire types. Field order is part of the Postcard ABI.
//!
//! Adapted from Aidoku/aidoku-rs, Copyright (c) 2022-2025 Skittyblock.
//! Distributed under the MIT license in aidoku-rs.LICENSE.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MangaStatus {
    #[default]
    Unknown,
    Ongoing,
    Completed,
    Cancelled,
    Hiatus,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub enum ContentRating {
    #[default]
    Unknown,
    Safe,
    Suggestive,
    Nsfw,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub enum Viewer {
    #[default]
    Unknown,
    LeftToRight,
    RightToLeft,
    Vertical,
    Webtoon,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub enum UpdateStrategy {
    #[default]
    Always,
    Never,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Manga {
    pub key: String,
    pub title: String,
    pub cover: Option<String>,
    pub artists: Option<Vec<String>>,
    pub authors: Option<Vec<String>>,
    pub description: Option<String>,
    pub url: Option<String>,
    pub tags: Option<Vec<String>>,
    pub status: MangaStatus,
    pub content_rating: ContentRating,
    pub viewer: Viewer,
    pub update_strategy: UpdateStrategy,
    pub next_update_time: Option<i64>,
    pub chapters: Option<Vec<Chapter>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MangaPageResult {
    pub entries: Vec<Manga>,
    pub has_next_page: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Chapter {
    pub key: String,
    pub title: Option<String>,
    pub chapter_number: Option<f32>,
    pub volume_number: Option<f32>,
    pub date_uploaded: Option<i64>,
    pub scanlators: Option<Vec<String>>,
    pub url: Option<String>,
    pub language: Option<String>,
    pub thumbnail: Option<String>,
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PageContent {
    Url(String, Option<BTreeMap<String, String>>),
    Text(String),
    Image(i32),
    Zip(String, String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page {
    pub content: PageContent,
    pub thumbnail: Option<String>,
    pub has_description: bool,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub enum ListingKind {
    #[default]
    Default,
    List,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Listing {
    pub id: String,
    pub name: String,
    pub kind: ListingKind,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FilterValue {
    pub id: String,
    pub value: FilterValueKind,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub enum FilterValueKind {
    #[default]
    None,
    Text(String),
    Sort {
        index: i32,
        ascending: bool,
    },
    Check(i32),
    Select(String),
    MultiSelect {
        included: Vec<String>,
        excluded: Vec<String>,
    },
    Range {
        from: Option<f32>,
        to: Option<f32>,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DynamicFilter {
    pub id: String,
    pub title: Option<String>,
    pub kind: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HomeLayout {
    pub components: Vec<HomeComponent>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HomeComponent {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub value: HomeComponentValue,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub enum HomeComponentValue {
    #[default]
    Empty,
    ImageScroller {
        links: Vec<HomeLink>,
    },
    BigScroller {
        entries: Vec<Manga>,
        auto_scroll_interval: Option<f32>,
    },
    Scroller {
        entries: Vec<HomeLink>,
        listing: Option<Listing>,
    },
    MangaList {
        ranking: bool,
        page_size: Option<i32>,
        entries: Vec<HomeLink>,
        listing: Option<Listing>,
    },
    MangaChapterList {
        page_size: Option<i32>,
        entries: Vec<MangaWithChapter>,
        listing: Option<Listing>,
    },
    Filters(Vec<HomeFilterItem>),
    Links(Vec<HomeLink>),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HomeLink {
    pub title: String,
    pub image_url: Option<String>,
    pub subtitle: Option<String>,
    pub value: Option<HomeLinkValue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HomeLinkValue {
    Url(String),
    Listing(Listing),
    Manga(Manga),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MangaWithChapter {
    pub manga: Manga,
    pub chapter: Chapter,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HomeFilterItem {
    pub title: String,
    pub values: Option<Vec<FilterValue>>,
}
