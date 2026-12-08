//! Screen views for `aidoku-eink` built exclusively with `kindle-eink-ui`
//! widgets, responsive to Kindle Scribe (`930x1240`) and Kindle Paperwhite 6
//! (`632x840`).

use kindle_eink_ui::{
    Align, BoxStyle, CatalogEntry, Edges, Gray, IconId, ImageFit, Justify, LayoutStyle,
    PopoverItem, PressStyle, Size, TextAlign, TextStyle, Ui, action_button, bottom_nav,
    catalog_shell, cover_card, empty_state, filter_chip, frontlight_panel, icon_button, page_bar,
    page_header, popover_menu, reader_header, reader_toolbar, refresh_policy_panel,
    segmented_control, sleep_screen, tab_strip, text_input, toast, toggle_row, touch_keyboard,
};

use crate::imaging::{ReaderFit, SpatialDither};
use crate::input::bundled_dictionary;
use crate::reader::ReadingDirection;

use super::state::{Action, AidokuEinkApp, LibrarySort, ReaderSubPanel, Screen};

fn nav_items() -> [(IconId, &'static str, Action); 4] {
    [
        (IconId::Book, "Library", Action::Navigate(Screen::Library)),
        (IconId::Grid, "Browse", Action::Navigate(Screen::Browse)),
        (IconId::List, "History", Action::Navigate(Screen::History)),
        (
            IconId::Settings,
            "Settings",
            Action::Navigate(Screen::Settings),
        ),
    ]
}

fn render_toast_overlay(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    if let Some(ref msg) = app.toast_message {
        let t = *ui.theme();
        ui.vstack(
            LayoutStyle::fill()
                .with_padding(Edges::new(0, t.margin, t.bottom_nav_height + t.gap_md, t.margin))
                .with_align(Align::Center)
                .with_justify(Justify::End),
            |ui| {
                toast(ui, msg);
            },
        );
    }
}

/// Library screen: KSC 4-col / KPW6 3-col manga cover grid, category tabs,
/// filter chips, sort popover, page bar, and bottom nav.
pub fn view_library(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let cols = app.library_grid_cols() as u16;
    let page_size = app.library_page_size().max(1);
    let filtered = app.filtered_library_books();
    let total_pages = filtered.len().div_ceil(page_size).max(1);
    let current_page = app.library_page.min(total_pages.saturating_sub(1));
    let start = current_page * page_size;
    let slice = &filtered[start..(start + page_size).min(filtered.len())];

    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            page_header(
                ui,
                "Library",
                Some((IconId::Search, Action::Navigate(Screen::Search))),
                Some((IconId::Sliders, Action::ToggleSortPopover)),
            );

            // Category tab strip.
            let tabs: Vec<(&str, Action)> = app
                .categories
                .iter()
                .enumerate()
                .map(|(idx, name)| (name.as_str(), Action::SelectCategory(idx)))
                .collect();
            tab_strip(ui, &tabs, app.selected_category_idx);

            // Filter chips + sort status bar.
            ui.panel(
                LayoutStyle::fill_width()
                    .with_height(Size::Fixed(t.touch + t.gap_sm * 2))
                    .with_padding(Edges::vh(t.gap_sm, t.margin)),
                BoxStyle::bordered(Some(t.palette.paper), t.palette.weak_line, t.rule_width),
                |ui| {
                    ui.hstack(
                        LayoutStyle::fill()
                            .with_align(Align::Center)
                            .with_justify(Justify::SpaceBetween)
                            .with_gap(t.gap_sm),
                        |ui| {
                            ui.hstack(
                                LayoutStyle::default()
                                    .with_align(Align::Center)
                                    .with_gap(t.gap_sm),
                                |ui| {
                                    filter_chip(
                                        ui,
                                        "Unread",
                                        app.filter_unread,
                                        Action::ToggleUnreadFilter,
                                    );
                                    filter_chip(
                                        ui,
                                        "Downloaded",
                                        app.filter_downloaded,
                                        Action::ToggleDownloadedFilter,
                                    );
                                },
                            );
                            let sort_label = format!("Sort: {}", app.sort.label());
                            filter_chip(
                                ui,
                                &sort_label,
                                app.sort_popover_open,
                                Action::ToggleSortPopover,
                            );
                        },
                    );
                },
            );

            // Cover grid body.
            ui.vstack(
                LayoutStyle::fill()
                    .with_padding(Edges::vh(t.gap_md, t.margin)),
                |ui| {
                    if slice.is_empty() {
                        empty_state(
                            ui,
                            IconId::Book,
                            "Library is Empty",
                            Some("Browse sources or import CBZ/EPUB manga in Settings."),
                            Some(("Browse Sources", Action::Navigate(Screen::Browse))),
                        );
                    } else {
                        ui.grid_with_gaps(
                            cols,
                            t.gap_md,
                            t.gap_md,
                            LayoutStyle::fill(),
                            |ui| {
                                for book in slice {
                                    let cover = app.images.get_cached_cover(&book.id);
                                    let badge = if book.unread > 0 {
                                        format!("{} unread", book.unread)
                                    } else {
                                        "Up to date".to_owned()
                                    };
                                    let subtitle = if book.author.is_empty() {
                                        None
                                    } else {
                                        Some(book.author.as_str())
                                    };
                                    cover_card(
                                        ui,
                                        &book.title,
                                        subtitle,
                                        cover,
                                        Some(&badge),
                                        Action::OpenBookDetail(book.id.clone()),
                                    );
                                }
                            },
                        );
                    }
                },
            );

            page_bar(
                ui,
                current_page + 1,
                total_pages,
                (current_page > 0).then_some(Action::LibraryPrevPage),
                (current_page + 1 < total_pages).then_some(Action::LibraryNextPage),
            );
            bottom_nav(ui, &nav_items(), 0);
        });

        // Sort popover overlay.
        if app.sort_popover_open {
            ui.vstack(
                LayoutStyle::fill()
                    .with_padding(Edges::new(t.header_height + t.gap_sm, t.margin, 0, t.margin))
                    .with_align(Align::End),
                |ui| {
                    let items = [
                        PopoverItem::new("Recently Read", Action::SetLibrarySort(LibrarySort::Recent))
                            .with_checked(app.sort == LibrarySort::Recent),
                        PopoverItem::new("Title (A-Z)", Action::SetLibrarySort(LibrarySort::Title))
                            .with_checked(app.sort == LibrarySort::Title),
                        PopoverItem::new("Unread Count", Action::SetLibrarySort(LibrarySort::Unread))
                            .with_checked(app.sort == LibrarySort::Unread),
                    ];
                    popover_menu(ui, Some("Sort Library"), &items);
                },
            );
        }

        render_toast_overlay(app, ui);
    });
}

/// Browse screen: installed WASM + local sources list, or active source catalog grid.
pub fn view_browse(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            if let Some(ref source_id) = app.active_source_id {
                let source_name = app
                    .sources
                    .iter()
                    .find(|s| &s.id == source_id)
                    .map(|s| s.name.as_str())
                    .unwrap_or(source_id.as_str());
                page_header(
                    ui,
                    source_name,
                    Some((IconId::Back, Action::BackFromSourceCatalog)),
                    Some((IconId::Search, Action::Navigate(Screen::Search))),
                );

                let cols = app.library_grid_cols() as u16;
                let page_size = app.library_page_size().max(1);
                let total_pages = app.browse_books.len().div_ceil(page_size).max(1);
                let current_page = app.browse_page.min(total_pages.saturating_sub(1));
                let start = current_page * page_size;
                let slice = &app.browse_books[start..(start + page_size).min(app.browse_books.len())];

                ui.vstack(
                    LayoutStyle::fill().with_padding(Edges::vh(t.gap_md, t.margin)),
                    |ui| {
                        if slice.is_empty() {
                            empty_state(
                                ui,
                                IconId::Grid,
                                "No Catalog Entries",
                                Some("Connect to Wi-Fi or enable demo mode to browse this source."),
                                Some(("Back to Sources", Action::BackFromSourceCatalog)),
                            );
                        } else {
                            ui.grid_with_gaps(
                                cols,
                                t.gap_md,
                                t.gap_md,
                                LayoutStyle::fill(),
                                |ui| {
                                    for book in slice {
                                        let cover = app.images.get_cached_cover(&book.id);
                                        let prog = if book.in_library {
                                            Some("In Library")
                                        } else {
                                            None
                                        };
                                        cover_card(
                                            ui,
                                            &book.title,
                                            (!book.author.is_empty()).then_some(book.author.as_str()),
                                            cover,
                                            prog,
                                            Action::OpenBookDetail(book.id.clone()),
                                        );
                                    }
                                },
                            );
                        }
                    },
                );
                page_bar(
                    ui,
                    current_page + 1,
                    total_pages,
                    (current_page > 0).then_some(Action::BrowsePrevPage),
                    (current_page + 1 < total_pages).then_some(Action::BrowseNextPage),
                );
            } else {
                page_header(
                    ui,
                    "Sources",
                    None,
                    Some((IconId::Search, Action::Navigate(Screen::Search))),
                );
                ui.vstack(
                    LayoutStyle::fill()
                        .with_padding(Edges::vh(t.gap_md, t.margin))
                        .with_gap(t.gap_sm),
                    |ui| {
                        if app.sources.is_empty() {
                            empty_state(
                                ui,
                                IconId::Grid,
                                "No Sources Installed",
                                Some("Install Aidoku WASM sources or import local CBZ/EPUB files."),
                                Some(("Open Settings", Action::Navigate(Screen::Settings))),
                            );
                        } else {
                            let row_h = (t.row_height + 10).max(t.touch);
                            for src in app.sources.iter().take(8) {
                                let meta = format!(
                                    "{} · v{} · {}",
                                    src.kind.to_uppercase(),
                                    src.version,
                                    if src.enabled { "Enabled" } else { "Disabled" }
                                );
                                let row = ui.panel(
                                    LayoutStyle::fill_width()
                                        .with_height(Size::Fixed(row_h))
                                        .with_padding(Edges::vh(t.gap_sm, t.gap_md)),
                                    BoxStyle::bordered(
                                        Some(t.palette.paper),
                                        t.palette.line,
                                        t.rule_width,
                                    ),
                                    |ui| {
                                        ui.hstack(
                                            LayoutStyle::fill()
                                                .with_align(Align::Center)
                                                .with_justify(Justify::SpaceBetween)
                                                .with_gap(t.gap_sm),
                                            |ui| {
                                                ui.vstack(
                                                    LayoutStyle::fill_width()
                                                        .with_justify(Justify::Center),
                                                    |ui| {
                                                        ui.text(
                                                            &src.name,
                                                            TextStyle::new(
                                                                t.body_size,
                                                                t.palette.ink,
                                                            )
                                                            .with_bold(true),
                                                        );
                                                        ui.text(
                                                            &meta,
                                                            TextStyle::new(
                                                                t.meta_size,
                                                                t.palette.muted,
                                                            ),
                                                        );
                                                    },
                                                );
                                                ui.icon(
                                                    IconId::Next,
                                                    t.icon_size,
                                                    t.palette.secondary,
                                                    false,
                                                );
                                            },
                                        );
                                    },
                                );
                                ui.on_touch(
                                    row,
                                    Action::OpenSourceCatalog(src.id.clone()),
                                    PressStyle::InvertBinary,
                                );
                            }
                        }
                    },
                );
            }
            bottom_nav(ui, &nav_items(), 1);
        });
        render_toast_overlay(app, ui);
    });
}

/// Search screen: `TextInputState` (with `AdmissionPolicy`), Pinyin `touch_keyboard`,
/// and paged search results.
pub fn view_search(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let per_page = if app.ime.is_open() { 3 } else { 6 };
    let total_pages = app.search_results.len().div_ceil(per_page).max(1);
    let current_page = app.search_page.min(total_pages.saturating_sub(1));
    let start = current_page * per_page;
    let slice = &app.search_results[start..(start + per_page).min(app.search_results.len())];

    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            page_header(
                ui,
                "Search",
                Some((IconId::Back, Action::Navigate(Screen::Library))),
                None,
            );

            // Search input bar + submit button.
            ui.panel(
                LayoutStyle::fill_width()
                    .with_padding(Edges::vh(t.gap_sm, t.margin)),
                BoxStyle::bordered(Some(t.palette.paper), t.palette.weak_line, t.rule_width),
                |ui| {
                    ui.hstack(
                        LayoutStyle::fill_width()
                            .with_align(Align::Center)
                            .with_gap(t.gap_sm),
                        |ui| {
                            let comp = if app.ime.is_open() && !app.ime.input.composition.is_empty() {
                                Some(app.ime.input.composition.as_str())
                            } else {
                                None
                            };
                            text_input(
                                ui,
                                &app.search_input,
                                comp,
                                Some(IconId::Search),
                                Action::FocusSearchInput,
                                (!app.search_input.is_empty()).then_some(Action::ClearSearchInput),
                            );
                            action_button(
                                ui,
                                "Go",
                                None,
                                true,
                                true,
                                Some(Action::SubmitSearch),
                            );
                        },
                    );
                },
            );

            // Results list.
            ui.vstack(
                LayoutStyle::fill()
                    .with_padding(Edges::vh(t.gap_sm, t.margin))
                    .with_gap(t.gap_sm),
                |ui| {
                    if slice.is_empty() {
                        empty_state(
                            ui,
                            IconId::Search,
                            if app.search_input.is_empty() {
                                "Search Manga"
                            } else {
                                "No Results Found"
                            },
                            Some("Use the Pinyin / English keyboard to search library and sources."),
                            None,
                        );
                    } else {
                        let row_h = (t.row_height + 8).max(t.touch);
                        for book in slice {
                            let meta = format!(
                                "{} · {} chapters",
                                if book.author.is_empty() {
                                    "Unknown Author"
                                } else {
                                    book.author.as_str()
                                },
                                book.chapter_count
                            );
                            let row = ui.panel(
                                LayoutStyle::fill_width()
                                    .with_height(Size::Fixed(row_h))
                                    .with_padding(Edges::vh(t.gap_sm, t.gap_md)),
                                BoxStyle::bordered(
                                    Some(t.palette.paper),
                                    t.palette.weak_line,
                                    t.rule_width,
                                ),
                                |ui| {
                                    ui.hstack(
                                        LayoutStyle::fill()
                                            .with_align(Align::Center)
                                            .with_justify(Justify::SpaceBetween),
                                        |ui| {
                                            ui.vstack(
                                                LayoutStyle::fill_width()
                                                    .with_justify(Justify::Center),
                                                |ui| {
                                                    ui.text(
                                                        &book.title,
                                                        TextStyle::new(t.body_size, t.palette.ink)
                                                            .with_bold(true),
                                                    );
                                                    ui.text(
                                                        &meta,
                                                        TextStyle::new(
                                                            t.meta_size,
                                                            t.palette.muted,
                                                        ),
                                                    );
                                                },
                                            );
                                            ui.icon(
                                                IconId::Next,
                                                t.icon_size,
                                                t.palette.secondary,
                                                false,
                                            );
                                        },
                                    );
                                },
                            );
                            ui.on_touch(
                                row,
                                Action::OpenBookDetail(book.id.clone()),
                                PressStyle::InvertBinary,
                            );
                        }
                    }
                },
            );

            if app.ime.is_open() {
                touch_keyboard(ui, &app.ime, bundled_dictionary(), Action::SearchKeyboard);
            } else {
                page_bar(
                    ui,
                    current_page + 1,
                    total_pages,
                    (current_page > 0).then_some(Action::SearchPrevPage),
                    (current_page + 1 < total_pages).then_some(Action::SearchNextPage),
                );
                bottom_nav(ui, &nav_items(), 0);
            }
        });
        render_toast_overlay(app, ui);
    });
}

/// Manga Detail screen: cover, metadata, library/download/read actions, and
/// paged chapter list.
pub fn view_detail(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            let back_screen = app.prev_screen.clone().unwrap_or(Screen::Library);
            let title = app
                .detail_book
                .as_ref()
                .map(|b| b.title.as_str())
                .unwrap_or("Manga Detail");
            page_header(
                ui,
                title,
                Some((IconId::Back, Action::Navigate(back_screen))),
                None,
            );

            if let Some(ref book) = app.detail_book {
                let cover_w = if t.scribe { 180 } else { 136 };
                let cover_h = if t.scribe { 250 } else { 188 };

                // Hero metadata card.
                ui.panel(
                    LayoutStyle::fill_width()
                        .with_padding(Edges::vh(t.gap_md, t.margin))
                        .with_gap(t.gap_md),
                    BoxStyle::bordered(Some(t.palette.paper), t.palette.weak_line, t.rule_width),
                    |ui| {
                        ui.hstack(
                            LayoutStyle::fill_width()
                                .with_align(Align::Start)
                                .with_gap(t.gap_md),
                            |ui| {
                                if let Some(img) = app.images.get_cached_cover(&book.id) {
                                    ui.panel(
                                        LayoutStyle::fixed(cover_w, cover_h),
                                        BoxStyle::bordered(
                                            Some(t.palette.pale),
                                            t.palette.line,
                                            t.rule_width,
                                        ),
                                        |ui| {
                                            ui.image(img, ImageFit::Cover, LayoutStyle::fill());
                                        },
                                    );
                                } else {
                                    ui.panel(
                                        LayoutStyle::fixed(cover_w, cover_h)
                                            .with_align(Align::Center)
                                            .with_justify(Justify::Center),
                                        BoxStyle::dashed(
                                            Some(t.palette.pale),
                                            t.palette.line,
                                            t.control_border,
                                        ),
                                        |ui| {
                                            ui.icon(
                                                IconId::Book,
                                                t.icon_size + 12,
                                                t.palette.muted,
                                                false,
                                            );
                                        },
                                    );
                                }

                                ui.vstack(LayoutStyle::fill_width().with_gap(t.gap_sm), |ui| {
                                    ui.text_with_layout(
                                        &book.title,
                                        TextStyle::new(t.heading_size, t.palette.ink)
                                            .with_bold(true)
                                            .with_max_lines(2),
                                        LayoutStyle::fill_width(),
                                    );
                                    let author = if book.author.is_empty() {
                                        "Unknown Author"
                                    } else {
                                        book.author.as_str()
                                    };
                                    let info_line = format!(
                                        "{author} · {} · {} ch",
                                        if book.status.is_empty() {
                                            "Ongoing"
                                        } else {
                                            book.status.as_str()
                                        },
                                        app.detail_chapters.len()
                                    );
                                    ui.text_with_layout(
                                        &info_line,
                                        TextStyle::new(t.caption_size, t.palette.secondary),
                                        LayoutStyle::fill_width(),
                                    );
                                    if !book.tags.is_empty() {
                                        let tags_str =
                                            book.tags.iter().take(4).cloned().collect::<Vec<_>>().join(" · ");
                                        ui.text_with_layout(
                                            &tags_str,
                                            TextStyle::new(t.meta_size, t.palette.muted),
                                            LayoutStyle::fill_width(),
                                        );
                                    }
                                    if !book.description.is_empty() {
                                        ui.text_with_layout(
                                            &book.description,
                                            TextStyle::new(t.caption_size, t.palette.secondary)
                                                .with_max_lines(3),
                                            LayoutStyle::fill_width(),
                                        );
                                    }
                                });
                            },
                        );

                        // Primary actions bar.
                        ui.hstack(
                            LayoutStyle::fill_width()
                                .with_align(Align::Center)
                                .with_gap(t.gap_sm),
                            |ui| {
                                action_button(
                                    ui,
                                    "Read",
                                    Some(IconId::Book),
                                    true,
                                    true,
                                    Some(Action::OpenReader {
                                        book_id: book.id.clone(),
                                        chapter_id: None,
                                        page: None,
                                    }),
                                );
                                action_button(
                                    ui,
                                    if book.in_library { "In Library" } else { "Add" },
                                    Some(IconId::Bookmark),
                                    false,
                                    true,
                                    Some(Action::ToggleLibrary(book.id.clone())),
                                );
                                action_button(
                                    ui,
                                    "Download",
                                    Some(IconId::Download),
                                    false,
                                    true,
                                    Some(Action::DownloadBookChapters(book.id.clone())),
                                );
                            },
                        );
                    },
                );

                // Paged chapter list.
                let per_page = if t.scribe { 8 } else { 5 };
                let total_pages = app.detail_chapters.len().div_ceil(per_page).max(1);
                let current_page = app.detail_chapter_page.min(total_pages.saturating_sub(1));
                let start = current_page * per_page;
                let slice = &app.detail_chapters
                    [start..(start + per_page).min(app.detail_chapters.len())];

                ui.vstack(LayoutStyle::fill(), |ui| {
                    if slice.is_empty() {
                        empty_state(
                            ui,
                            IconId::Toc,
                            "No Chapters",
                            Some("Tap Read to start a local preview chapter."),
                            None,
                        );
                    } else {
                        let row_h = t.row_height.max(t.touch);
                        for ch in slice {
                            let meta = format!(
                                "{}{}",
                                if ch.downloaded { "DL · " } else { "" },
                                if ch.read { "Read" } else { "Unread" }
                            );
                            let row = ui.panel(
                                LayoutStyle::fill_width()
                                    .with_height(Size::Fixed(row_h))
                                    .with_padding(Edges::vh(0, t.margin)),
                                BoxStyle::bordered(
                                    Some(t.palette.paper),
                                    t.palette.weak_line,
                                    t.rule_width,
                                ),
                                |ui| {
                                    ui.hstack(
                                        LayoutStyle::fill()
                                            .with_align(Align::Center)
                                            .with_justify(Justify::SpaceBetween)
                                            .with_gap(t.gap_sm),
                                        |ui| {
                                            ui.text_with_layout(
                                                &ch.title,
                                                TextStyle::new(
                                                    t.body_size,
                                                    if ch.read {
                                                        t.palette.muted
                                                    } else {
                                                        t.palette.ink
                                                    },
                                                )
                                                .with_bold(!ch.read),
                                                LayoutStyle::fill_width(),
                                            );
                                            ui.text(
                                                &meta,
                                                TextStyle::new(t.meta_size, t.palette.muted)
                                                    .with_align(TextAlign::Right),
                                            );
                                        },
                                    );
                                },
                            );
                            ui.on_touch(
                                row,
                                Action::OpenReader {
                                    book_id: book.id.clone(),
                                    chapter_id: Some(ch.id.clone()),
                                    page: Some(0),
                                },
                                PressStyle::InvertBinary,
                            );
                        }
                    }
                });

                page_bar(
                    ui,
                    current_page + 1,
                    total_pages,
                    (current_page > 0).then_some(Action::DetailPrevChapterPage),
                    (current_page + 1 < total_pages).then_some(Action::DetailNextChapterPage),
                );
            } else {
                empty_state(
                    ui,
                    IconId::Book,
                    "Manga Not Found",
                    Some("Return to library to select a title."),
                    Some(("Back to Library", Action::Navigate(Screen::Library))),
                );
            }
        });
        render_toast_overlay(app, ui);
    });
}

/// Unified ZStack Manga Reader:
/// - Bottom layer: full-screen `GrayImageRef` (`SurfaceClass::PhotoRaw`,
///   pre-encoded `FrameRenderSpec` matching exact framebuffer scanout).
/// - Center tap toggles `reader_header` + `reader_toolbar` overlay (partial
///   dirty < 25%, center manga pixels untouched).
/// - Sub-panels: `Chapters` (`catalog_shell`), `Settings` (RTL/LTR, Fit Mode,
///   Spatial Dither, Crop Borders), `Frontlight` (`frontlight_panel`), and
///   `RefreshPolicy` (`refresh_policy_panel`).
pub fn view_reader(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    ui.zstack(LayoutStyle::fill(), |ui| {
        // Layer 0: full-screen pre-encoded manga page (`SurfaceClass::PhotoRaw`).
        if let Some(ref session) = app.reader {
            if let Some(ref img) = session.current_image {
                // `ImageFit::Stretch` maps `dst = (0,0,canvas_w,canvas_h)` and
                // `src_crop = (0,0,fb_w,fb_h)` across all 4 rotations so
                // `PhysicalSurface::blit_image` always executes its zero-copy
                // scanline fast path!
                ui.image(img.clone(), ImageFit::Stretch, LayoutStyle::fill());
            } else {
                ui.panel(LayoutStyle::fill(), BoxStyle::solid(Gray::WHITE), |_| {});
            }
        } else {
            empty_state(
                ui,
                IconId::Book,
                "No Active Chapter",
                Some("Select a manga from Library to begin reading."),
                Some(("Library", Action::Navigate(Screen::Library))),
            );
            return;
        }

        let Some(ref session) = app.reader else {
            return;
        };

        // Layer 1: active sub-panel or top/bottom overlay chrome.
        if let Some(panel) = app.reader_panel {
            match panel {
                ReaderSubPanel::Chapters => {
                    let per_page = if t.scribe { 12 } else { 8 };
                    let total_pages = session.chapters.len().div_ceil(per_page).max(1);
                    let cur_page = app.reader_chapter_page.min(total_pages.saturating_sub(1));
                    let start = cur_page * per_page;
                    let end = (start + per_page).min(session.chapters.len());
                    let metas: Vec<String> = session.chapters[start..end]
                        .iter()
                        .map(|c| format!("{}p", c.page_count.max(1)))
                        .collect();
                    let entries: Vec<CatalogEntry<'_, Action>> = session.chapters[start..end]
                        .iter()
                        .enumerate()
                        .map(|(offset, ch)| {
                            let idx = start + offset;
                            CatalogEntry {
                                title: ch.title.as_str(),
                                meta: Some(metas[offset].as_str()),
                                current: idx == session.chapter_idx,
                                action: Action::ReaderSelectChapter(idx),
                            }
                        })
                        .collect();
                    catalog_shell(
                        ui,
                        "Chapters",
                        &entries,
                        cur_page + 1,
                        total_pages,
                        Action::CloseReaderPanel,
                        (cur_page > 0).then_some(Action::ReaderChaptersPrevPage),
                        (cur_page + 1 < total_pages).then_some(Action::ReaderChaptersNextPage),
                    );
                }
                ReaderSubPanel::Settings => {
                    ui.vstack(LayoutStyle::fill().with_justify(Justify::End), |ui| {
                        view_reader_settings_panel(app, ui);
                    });
                }
                ReaderSubPanel::Frontlight => {
                    ui.vstack(LayoutStyle::fill().with_justify(Justify::End), |ui| {
                        frontlight_panel(
                            ui,
                            app.prefs.brightness,
                            app.prefs.warmth,
                            app.device.has_warmth(),
                            Action::SetBrightness,
                            Action::SetWarmth,
                            Action::ApplyFrontlightPreset,
                            Some(Action::CloseReaderPanel),
                        );
                    });
                }
                ReaderSubPanel::RefreshPolicy => {
                    ui.vstack(LayoutStyle::fill().with_justify(Justify::End), |ui| {
                        refresh_policy_panel(
                            ui,
                            app.refresh_preset,
                            app.full_refresh_every,
                            Action::SetRefreshPreset,
                            Action::SetFullRefreshEvery,
                            Some(Action::ManualCleanFlash),
                            Some(Action::CloseReaderPanel),
                        );
                    });
                }
            }
        } else if app.reader_chrome_visible {
            let chapter = &session.chapters[session.chapter_idx];
            let total = session.pages.len().max(1);
            let page_label = format!("{} / {}", session.page_idx + 1, total);
            let ratio = ((session.page_idx + 1) as f32) / (total as f32);
            let toolbar_items = [
                (
                    IconId::Toc,
                    "Chapters",
                    false,
                    Action::ToggleReaderPanel(ReaderSubPanel::Chapters),
                ),
                (
                    IconId::Sliders,
                    "Reading",
                    false,
                    Action::ToggleReaderPanel(ReaderSubPanel::Settings),
                ),
                (
                    IconId::Light,
                    "Light",
                    false,
                    Action::ToggleReaderPanel(ReaderSubPanel::Frontlight),
                ),
                (
                    IconId::Refresh,
                    "Refresh",
                    false,
                    Action::ToggleReaderPanel(ReaderSubPanel::RefreshPolicy),
                ),
            ];
            ui.vstack(
                LayoutStyle::fill().with_justify(Justify::SpaceBetween),
                |ui| {
                    reader_header(
                        ui,
                        &session.book.title,
                        Some(&chapter.title),
                        Action::CloseReader,
                        Some((session.bookmarked, Action::ToggleBookmark)),
                        Some(Action::ToggleReaderPanel(ReaderSubPanel::Settings)),
                    );
                    reader_toolbar(ui, &toolbar_items, ratio, &page_label);
                },
            );
        }

        render_toast_overlay(app, ui);
    });
}

fn view_reader_settings_panel(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let dir_idx = match app.reading_direction() {
        ReadingDirection::LeftToRight => 1,
        _ => 0,
    };
    let fit_idx = match app.reader_fit() {
        ReaderFit::Page => 0,
        ReaderFit::Width => 1,
        ReaderFit::Height => 2,
        ReaderFit::Original => 3,
    };
    let dither_idx = match app.spatial_dither() {
        SpatialDither::Off => 0,
        SpatialDither::Bayer8 => 1,
        SpatialDither::FloydSteinberg => 2,
    };

    ui.panel(
        LayoutStyle::fill_width()
            .with_padding(Edges::all(t.margin))
            .with_gap(t.gap_md),
        BoxStyle::bordered(Some(t.palette.paper), t.palette.ink, t.popup_border),
        |ui| {
            ui.hstack(
                LayoutStyle::fill_width()
                    .with_align(Align::Center)
                    .with_justify(Justify::SpaceBetween),
                |ui| {
                    ui.text(
                        "Reader Settings",
                        TextStyle::new(t.heading_size, t.palette.ink).with_bold(true),
                    );
                    icon_button(ui, IconId::Close, false, Action::CloseReaderPanel);
                },
            );

            ui.text(
                "Reading Direction",
                TextStyle::new(t.caption_size, t.palette.secondary),
            );
            segmented_control(
                ui,
                &[
                    (
                        "RTL (Manga)",
                        Action::SetReadingDirection(ReadingDirection::RightToLeft),
                    ),
                    (
                        "LTR",
                        Action::SetReadingDirection(ReadingDirection::LeftToRight),
                    ),
                ],
                dir_idx,
            );

            ui.text("Fit Mode", TextStyle::new(t.caption_size, t.palette.secondary));
            segmented_control(
                ui,
                &[
                    ("Page", Action::SetReaderFit(ReaderFit::Page)),
                    ("Width", Action::SetReaderFit(ReaderFit::Width)),
                    ("Height", Action::SetReaderFit(ReaderFit::Height)),
                    ("Original", Action::SetReaderFit(ReaderFit::Original)),
                ],
                fit_idx,
            );

            ui.text(
                "Spatial Dither",
                TextStyle::new(t.caption_size, t.palette.secondary),
            );
            segmented_control(
                ui,
                &[
                    ("Off", Action::SetSpatialDither(SpatialDither::Off)),
                    ("Bayer 8x8", Action::SetSpatialDither(SpatialDither::Bayer8)),
                    (
                        "Floyd-Steinberg",
                        Action::SetSpatialDither(SpatialDither::FloydSteinberg),
                    ),
                ],
                dither_idx,
            );

            toggle_row(
                ui,
                "Crop White Borders",
                Some("Automatically trim scanner margins"),
                app.prefs.crop_borders,
                Action::ToggleCropBorders,
            );
        },
    );
}

/// History screen: reading progress timeline with quick resume and clear action.
pub fn view_history(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let per_page = if t.scribe { 10 } else { 7 };
    let total_pages = app.history_entries.len().div_ceil(per_page).max(1);
    let current_page = app.history_page.min(total_pages.saturating_sub(1));
    let start = current_page * per_page;
    let slice =
        &app.history_entries[start..(start + per_page).min(app.history_entries.len())];

    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            page_header(
                ui,
                "History",
                None,
                (!app.history_entries.is_empty()).then_some((IconId::Trash, Action::ClearHistory)),
            );

            ui.vstack(LayoutStyle::fill(), |ui| {
                if slice.is_empty() {
                    empty_state(
                        ui,
                        IconId::List,
                        "No Reading History",
                        Some("Recently opened manga chapters will appear here."),
                        Some(("Open Library", Action::Navigate(Screen::Library))),
                    );
                } else {
                    let row_h = (t.row_height + 8).max(t.touch);
                    for (prog, book_opt, ch_opt) in slice {
                        let title = book_opt
                            .as_ref()
                            .map(|b| b.title.as_str())
                            .unwrap_or(prog.book_id.as_str());
                        let ch_title = ch_opt
                            .as_ref()
                            .map(|c| c.title.as_str())
                            .unwrap_or("Chapter");
                        let meta = format!(
                            "{ch_title} · Page {} / {}",
                            prog.page + 1,
                            prog.total.max(1)
                        );
                        let row = ui.panel(
                            LayoutStyle::fill_width()
                                .with_height(Size::Fixed(row_h))
                                .with_padding(Edges::vh(t.gap_sm, t.margin)),
                            BoxStyle::bordered(
                                Some(t.palette.paper),
                                t.palette.weak_line,
                                t.rule_width,
                            ),
                            |ui| {
                                ui.hstack(
                                    LayoutStyle::fill()
                                        .with_align(Align::Center)
                                        .with_justify(Justify::SpaceBetween),
                                    |ui| {
                                        ui.vstack(
                                            LayoutStyle::fill_width()
                                                .with_justify(Justify::Center),
                                            |ui| {
                                                ui.text(
                                                    title,
                                                    TextStyle::new(t.body_size, t.palette.ink)
                                                        .with_bold(true),
                                                );
                                                ui.text(
                                                    &meta,
                                                    TextStyle::new(t.meta_size, t.palette.muted),
                                                );
                                            },
                                        );
                                        ui.icon(
                                            IconId::Next,
                                            t.icon_size,
                                            t.palette.secondary,
                                            false,
                                        );
                                    },
                                );
                            },
                        );
                        ui.on_touch(
                            row,
                            Action::ResumeHistory {
                                book_id: prog.book_id.clone(),
                                chapter_id: prog.chapter_id.clone(),
                                page: prog.page as usize,
                            },
                            PressStyle::InvertBinary,
                        );
                    }
                }
            });

            page_bar(
                ui,
                current_page + 1,
                total_pages,
                (current_page > 0).then_some(Action::HistoryPrevPage),
                (current_page + 1 < total_pages).then_some(Action::HistoryNextPage),
            );
            bottom_nav(ui, &nav_items(), 2);
        });
        render_toast_overlay(app, ui);
    });
}

/// Downloads queue screen.
pub fn view_downloads(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let per_page = if t.scribe { 10 } else { 7 };
    let total_pages = app.downloads.len().div_ceil(per_page).max(1);
    let current_page = app.downloads_page.min(total_pages.saturating_sub(1));
    let start = current_page * per_page;
    let slice = &app.downloads[start..(start + per_page).min(app.downloads.len())];

    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            page_header(
                ui,
                "Downloads",
                Some((IconId::Back, Action::Navigate(Screen::Settings))),
                None,
            );
            ui.vstack(LayoutStyle::fill(), |ui| {
                if slice.is_empty() {
                    empty_state(
                        ui,
                        IconId::Download,
                        "Download Queue Empty",
                        Some("Open a manga detail page to queue offline chapters."),
                        Some(("Back to Library", Action::Navigate(Screen::Library))),
                    );
                } else {
                    let row_h = (t.row_height + 10).max(t.touch);
                    for job in slice {
                        let status = format!(
                            "{} · {} / {} pages",
                            job.state,
                            job.completed,
                            job.total.max(1)
                        );
                        ui.panel(
                            LayoutStyle::fill_width()
                                .with_height(Size::Fixed(row_h))
                                .with_padding(Edges::vh(t.gap_sm, t.margin)),
                            BoxStyle::bordered(
                                Some(t.palette.paper),
                                t.palette.weak_line,
                                t.rule_width,
                            ),
                            |ui| {
                                ui.hstack(
                                    LayoutStyle::fill()
                                        .with_align(Align::Center)
                                        .with_justify(Justify::SpaceBetween)
                                        .with_gap(t.gap_sm),
                                    |ui| {
                                        ui.vstack(
                                            LayoutStyle::fill_width()
                                                .with_justify(Justify::Center),
                                            |ui| {
                                                ui.text(
                                                    &job.chapter_id,
                                                    TextStyle::new(t.body_size, t.palette.ink)
                                                        .with_bold(true),
                                                );
                                                ui.text(
                                                    &status,
                                                    TextStyle::new(t.meta_size, t.palette.muted),
                                                );
                                            },
                                        );
                                        action_button(
                                            ui,
                                            if job.state == "paused" {
                                                "Resume"
                                            } else {
                                                "Pause"
                                            },
                                            None,
                                            false,
                                            true,
                                            Some(Action::ToggleDownloadPause(
                                                job.chapter_id.clone(),
                                            )),
                                        );
                                        icon_button(
                                            ui,
                                            IconId::Trash,
                                            false,
                                            Action::DeleteDownload(job.chapter_id.clone()),
                                        );
                                    },
                                );
                            },
                        );
                    }
                }
            });
            page_bar(
                ui,
                current_page + 1,
                total_pages,
                (current_page > 0).then_some(Action::DownloadsPrevPage),
                (current_page + 1 < total_pages).then_some(Action::DownloadsNextPage),
            );
        });
        render_toast_overlay(app, ui);
    });
}

/// Settings screen: local CBZ/EPUB import, downloads link, frontlight & refresh
/// policy, shared font store, and Kindle device diagnostics.
pub fn view_settings(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            page_header(
                ui,
                "Settings",
                None,
                Some((IconId::Power, Action::Quit)),
            );

            ui.vstack(
                LayoutStyle::fill()
                    .with_padding(Edges::vh(t.gap_md, t.margin))
                    .with_gap(t.gap_sm),
                |ui| {
                    // Action rows.
                    settings_action_row(
                        ui,
                        IconId::Download,
                        "Downloads",
                        &format!("{} queued / active job(s)", app.downloads.len()),
                        Action::Navigate(Screen::Downloads),
                    );
                    settings_action_row(
                        ui,
                        IconId::Plus,
                        "Import Local CBZ / EPUB",
                        "Scan data/import/ and add comics to library",
                        Action::ImportLocalDirectory,
                    );
                    settings_action_row(
                        ui,
                        IconId::Light,
                        "Frontlight",
                        &format!(
                            "Brightness {} / 24 · Warmth {} / 24",
                            app.prefs.brightness, app.prefs.warmth
                        ),
                        Action::OpenSettingsFrontlight,
                    );
                    settings_action_row(
                        ui,
                        IconId::Refresh,
                        "E-Ink Refresh Policy",
                        &format!(
                            "Full refresh every {} pages",
                            app.full_refresh_every
                        ),
                        Action::OpenSettingsRefresh,
                    );

                    toggle_row(
                        ui,
                        "Crop White Borders",
                        Some("Default border cropping for manga pages"),
                        app.prefs.crop_borders,
                        Action::ToggleCropBorders,
                    );

                    // Storage & device info panel.
                    let font_summary = if let Some(ref fi) = app.font_info {
                        format!(
                            "Shared fonts: {} ({} KiB mmap)",
                            fi.store_root.display(),
                            fi.mmap_bytes / 1024
                        )
                    } else {
                        "Shared fonts: Fallback bitmap".to_owned()
                    };
                    let device_summary = format!(
                        "{} · {}x{} logical / {}x{} physical",
                        app.device.name(),
                        t.logical_width,
                        t.logical_height,
                        t.physical_width,
                        t.physical_height
                    );
                    let stats_summary = format!(
                        "Library: {} titles · Sources: {} · Mode: {}",
                        app.library_books.len(),
                        app.sources.len(),
                        if app.demo {
                            "Demo"
                        } else if app.offline {
                            "Offline"
                        } else {
                            "Online"
                        }
                    );

                    ui.panel(
                        LayoutStyle::fill_width()
                            .with_padding(Edges::all(t.gap_md))
                            .with_gap(t.gap_sm),
                        BoxStyle::bordered(Some(t.palette.pale), t.palette.line, t.rule_width),
                        |ui| {
                            ui.text(
                                "Device & Storage",
                                TextStyle::new(t.caption_size, t.palette.ink).with_bold(true),
                            );
                            ui.text(
                                &device_summary,
                                TextStyle::new(t.meta_size, t.palette.secondary),
                            );
                            ui.text(
                                &stats_summary,
                                TextStyle::new(t.meta_size, t.palette.secondary),
                            );
                            ui.text(
                                &font_summary,
                                TextStyle::new(t.meta_size, t.palette.muted),
                            );
                        },
                    );
                },
            );

            bottom_nav(ui, &nav_items(), 3);
        });

        if let Some(sub) = app.settings_sub_panel {
            ui.vstack(LayoutStyle::fill().with_justify(Justify::End), |ui| match sub {
                ReaderSubPanel::Frontlight => {
                    frontlight_panel(
                        ui,
                        app.prefs.brightness,
                        app.prefs.warmth,
                        app.device.has_warmth(),
                        Action::SetBrightness,
                        Action::SetWarmth,
                        Action::ApplyFrontlightPreset,
                        Some(Action::CloseSettingsSubPanel),
                    );
                }
                ReaderSubPanel::RefreshPolicy => {
                    refresh_policy_panel(
                        ui,
                        app.refresh_preset,
                        app.full_refresh_every,
                        Action::SetRefreshPreset,
                        Action::SetFullRefreshEvery,
                        Some(Action::ManualCleanFlash),
                        Some(Action::CloseSettingsSubPanel),
                    );
                }
                _ => {}
            });
        }

        render_toast_overlay(app, ui);
    });
}

fn settings_action_row(
    ui: &mut Ui<'_, Action>,
    icon: IconId,
    title: &str,
    subtitle: &str,
    action: Action,
) {
    let t = *ui.theme();
    let row_h = (t.row_height + 8).max(t.touch);
    let row = ui.panel(
        LayoutStyle::fill_width()
            .with_height(Size::Fixed(row_h))
            .with_padding(Edges::vh(t.gap_sm, t.gap_md)),
        BoxStyle::bordered(Some(t.palette.paper), t.palette.weak_line, t.rule_width),
        |ui| {
            ui.hstack(
                LayoutStyle::fill()
                    .with_align(Align::Center)
                    .with_gap(t.gap_md),
                |ui| {
                    ui.icon(icon, t.icon_size, t.palette.ink, false);
                    ui.vstack(
                        LayoutStyle::fill_width().with_justify(Justify::Center),
                        |ui| {
                            ui.text(
                                title,
                                TextStyle::new(t.body_size, t.palette.ink).with_bold(true),
                            );
                            ui.text(
                                subtitle,
                                TextStyle::new(t.meta_size, t.palette.muted),
                            );
                        },
                    );
                    ui.icon(IconId::Next, t.icon_size, t.palette.secondary, false);
                },
            );
        },
    );
    ui.on_touch(row, action, PressStyle::InvertBinary);
}

/// Sleep cover screen rendered on `SupervisorSockEndpoint` `SleepReq`.
pub fn view_sleep_cover(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let (title, subtitle, cover) = app.sleep_cover_content();
    sleep_screen(ui, &title, Some(&subtitle), cover);
}
