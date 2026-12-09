//! Screen views for `aidoku-eink` built exclusively with `kindle-eink-ui`
//! widgets, localized via `crate::tr` (Simplified Chinese default) and
//! responsive to Kindle Scribe (`930x1240`) and Kindle Paperwhite 6 (`632x840`).

use kindle_eink_ui::{
    Align, BoxStyle, Edges, Gray, IconId, ImageFit, Justify, LayoutStyle, NodeId,
    PopoverItem, PressStyle, Size, TextAlign, TextStyle, Ui, action_button, bottom_nav,
    cover_card, empty_state, filter_chip, frontlight_panel, icon_button, page_bar,
    page_header, popover_menu, reader_toolbar, refresh_policy_panel,
    segmented_control, sleep_screen, slider, tab_strip, text_input, toast, toggle_row,
    touch_keyboard,
};
use kindle_hw::frontlight::FRONTLIGHT_MAX_LEVEL;
use kindle_hw::refresh_policy::RefreshPreset;
use kindle_reader_kit::{
    ComicControlState, ComicDirection, ComicLayoutMode, ControlProfile, ImageLightboxState,
    PageScene, ReaderAction, ReaderExtensionSlot, ReaderPanelTab, SlotPlacement,
    render_reader_view,
};

use crate::imaging::SpatialDither;
use crate::input::bundled_dictionary;
use crate::tr;

use super::state::{Action, AidokuEinkApp, LibrarySort, ReaderSubPanel, Screen};

struct NavLabels {
    library: String,
    browse: String,
    history: String,
    settings: String,
}

impl NavLabels {
    fn load() -> Self {
        Self {
            library: tr("library"),
            browse: tr("browse"),
            history: tr("history"),
            settings: tr("settings"),
        }
    }

    fn items(&self) -> [(IconId, &str, Action); 4] {
        [
            (
                IconId::Book,
                self.library.as_str(),
                Action::Navigate(Screen::Library),
            ),
            (
                IconId::Grid,
                self.browse.as_str(),
                Action::Navigate(Screen::Browse),
            ),
            (
                IconId::List,
                self.history.as_str(),
                Action::Navigate(Screen::History),
            ),
            (
                IconId::Settings,
                self.settings.as_str(),
                Action::Navigate(Screen::Settings),
            ),
        ]
    }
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
    let nav = NavLabels::load();
    let cols = app.library_grid_cols() as u16;
    let page_size = app.library_page_size().max(1);
    let filtered = app.filtered_library_books();
    let total_pages = filtered.len().div_ceil(page_size).max(1);
    let current_page = app.library_page.min(total_pages.saturating_sub(1));
    let start = current_page * page_size;
    let slice = &filtered[start..(start + page_size).min(filtered.len())];

    let title_library = tr("library");
    let lbl_unread = tr("unread");
    let lbl_downloaded = tr("downloaded");
    let sort_label = format!("{}: {}", tr("sort"), app.sort.label());

    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            page_header(
                ui,
                &title_library,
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
                                        &lbl_unread,
                                        app.filter_unread,
                                        Action::ToggleUnreadFilter,
                                    );
                                    filter_chip(
                                        ui,
                                        &lbl_downloaded,
                                        app.filter_downloaded,
                                        Action::ToggleDownloadedFilter,
                                    );
                                },
                            );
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
                LayoutStyle::fill().with_padding(Edges::vh(t.gap_md, t.margin)),
                |ui| {
                    if slice.is_empty() {
                        let empty_t = tr("empty_library");
                        let empty_h = tr("empty_library_help");
                        let browse_s = tr("browse_sources");
                        empty_state(
                            ui,
                            IconId::Book,
                            &empty_t,
                            Some(&empty_h),
                            Some((&browse_s, Action::Navigate(Screen::Browse))),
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
                                        format!("{} {}", book.unread, lbl_unread)
                                    } else {
                                        tr("finished_reading")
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
            bottom_nav(ui, &nav.items(), 0);
        });

        // Sort popover overlay.
        if app.sort_popover_open {
            let lbl_recent = tr("sort_recent");
            let lbl_title = tr("sort_title");
            let lbl_sort = tr("sort");
            ui.vstack(
                LayoutStyle::fill()
                    .with_padding(Edges::new(t.header_height + t.gap_sm, t.margin, 0, t.margin))
                    .with_align(Align::End),
                |ui| {
                    let items = [
                        PopoverItem::new(&lbl_recent, Action::SetLibrarySort(LibrarySort::Recent))
                            .with_checked(app.sort == LibrarySort::Recent),
                        PopoverItem::new(&lbl_title, Action::SetLibrarySort(LibrarySort::Title))
                            .with_checked(app.sort == LibrarySort::Title),
                        PopoverItem::new(&lbl_unread, Action::SetLibrarySort(LibrarySort::Unread))
                            .with_checked(app.sort == LibrarySort::Unread),
                    ];
                    popover_menu(ui, Some(&lbl_sort), &items);
                },
            );
        }

        render_toast_overlay(app, ui);
    });
}

/// Browse screen: installed WASM + local sources list, or active source catalog grid.
pub fn view_browse(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let nav = NavLabels::load();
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

                if !app.active_source_filters.is_empty() {
                    ui.panel(
                        LayoutStyle::fill_width()
                            .with_height(Size::Fixed(t.touch + t.gap_sm * 2))
                            .with_padding(Edges::vh(t.gap_sm, t.margin)),
                        BoxStyle::bordered(Some(t.palette.paper), t.palette.weak_line, t.rule_width),
                        |ui| {
                            ui.hstack(
                                LayoutStyle::fill()
                                    .with_align(Align::Center)
                                    .with_gap(t.gap_sm),
                                |ui| {
                                    for (idx, flt) in app.active_source_filters.iter().take(4).enumerate() {
                                        filter_chip(
                                            ui,
                                            &flt.title,
                                            app.selected_filter_idx == Some(idx),
                                            Action::SelectSourceFilter(idx),
                                        );
                                    }
                                },
                            );
                        },
                    );
                }

                let cols = app.library_grid_cols() as u16;
                let page_size = app.library_page_size().max(1);
                let total_pages = app.browse_books.len().div_ceil(page_size).max(1);
                let current_page = app.browse_page.min(total_pages.saturating_sub(1));
                let start = current_page * page_size;
                let slice =
                    &app.browse_books[start..(start + page_size).min(app.browse_books.len())];

                let in_lib_str = tr("in_library");
                ui.vstack(
                    LayoutStyle::fill().with_padding(Edges::vh(t.gap_md, t.margin)),
                    |ui| {
                        if slice.is_empty() {
                            let empty_t = if app.browse_loading {
                                tr("loading")
                            } else {
                                tr("empty_catalog")
                            };
                            let empty_h = tr("offline_help");
                            let back_lbl = tr("source_list");
                            empty_state(
                                ui,
                                IconId::Grid,
                                &empty_t,
                                Some(&empty_h),
                                Some((&back_lbl, Action::BackFromSourceCatalog)),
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
                                        let prog = book.in_library.then_some(in_lib_str.as_str());
                                        cover_card(
                                            ui,
                                            &book.title,
                                            (!book.author.is_empty())
                                                .then_some(book.author.as_str()),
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
                let title_sources = tr("source_list");
                page_header(
                    ui,
                    &title_sources,
                    None,
                    Some((IconId::Search, Action::Navigate(Screen::Search))),
                );
                ui.vstack(
                    LayoutStyle::fill()
                        .with_padding(Edges::vh(t.gap_md, t.margin))
                        .with_gap(t.gap_sm),
                    |ui| {
                        if app.sources.is_empty() {
                            let empty_t = tr("empty_catalog");
                            let empty_h = tr("empty_library_help");
                            let settings_lbl = tr("settings");
                            empty_state(
                                ui,
                                IconId::Grid,
                                &empty_t,
                                Some(&empty_h),
                                Some((&settings_lbl, Action::Navigate(Screen::Settings))),
                            );
                        } else {
                            let row_h = (t.row_height + 10).max(t.touch);
                            let enabled_lbl = tr("setting_enabled");
                            let disabled_lbl = tr("offline");
                            for src in app.sources.iter().take(8) {
                                let meta = format!(
                                    "{} · v{} · {}",
                                    src.kind.to_uppercase(),
                                    src.version,
                                    if src.enabled {
                                        enabled_lbl.as_str()
                                    } else {
                                        disabled_lbl.as_str()
                                    }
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
                            if let Some(ref repo) = app.repository {
                                ui.text(
                                    &format!("仓库: {} ({} 个可用)", repo.name, repo.sources.len()),
                                    TextStyle::new(t.caption_size, t.palette.secondary).with_bold(true),
                                );
                                for rsrc in repo.sources.iter().take(3) {
                                    let installed_ver = app
                                        .sources
                                        .iter()
                                        .find(|s| s.id == rsrc.id)
                                        .map(|s| s.version);
                                    let btn_lbl = match installed_ver {
                                        Some(v) if v >= rsrc.version => "已安装",
                                        Some(_) => "更新",
                                        None => "安装",
                                    };
                                    ui.panel(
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
                                                    .with_justify(Justify::SpaceBetween)
                                                    .with_gap(t.gap_sm),
                                                |ui| {
                                                    ui.text_with_layout(
                                                        &format!("{} (v{})", rsrc.name, rsrc.version),
                                                        TextStyle::new(t.body_size, t.palette.ink)
                                                            .with_max_lines(1),
                                                        LayoutStyle::fill_width(),
                                                    );
                                                    action_button(
                                                        ui,
                                                        btn_lbl,
                                                        None,
                                                        installed_ver.is_none(),
                                                        installed_ver.is_none_or(|v| v < rsrc.version),
                                                        Some(Action::InstallRepositorySource(
                                                            rsrc.clone(),
                                                        )),
                                                    );
                                                },
                                            );
                                        },
                                    );
                                }
                            }
                        }
                    },
                );
            }
            bottom_nav(ui, &nav.items(), 1);
        });
        render_toast_overlay(app, ui);
    });
}

/// Search screen: `TextInputState` (with `AdmissionPolicy`), Pinyin `touch_keyboard`,
/// and paged search results.
pub fn view_search(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let nav = NavLabels::load();
    let per_page = if app.ime.is_open() { 3 } else { 6 };
    let total_pages = app.search_results.len().div_ceil(per_page).max(1);
    let current_page = app.search_page.min(total_pages.saturating_sub(1));
    let start = current_page * per_page;
    let slice = &app.search_results[start..(start + per_page).min(app.search_results.len())];

    let title_search = tr("search");
    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            page_header(
                ui,
                &title_search,
                Some((IconId::Back, Action::Navigate(Screen::Library))),
                None,
            );

            // Search input bar + submit button.
            ui.panel(
                LayoutStyle::fill_width().with_padding(Edges::vh(t.gap_sm, t.margin)),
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
                                &title_search,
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
                        let empty_t = if app.search_loading {
                            tr("searching")
                        } else if app.search_input.is_empty() {
                            tr("empty_search")
                        } else {
                            tr("no_results")
                        };
                        let hint = tr("search_hint");
                        empty_state(ui, IconId::Search, &empty_t, Some(&hint), None);
                    } else {
                        let row_h = (t.row_height + 8).max(t.touch);
                        let ch_unit = tr("chapters_unit");
                        for book in slice {
                            let meta = format!(
                                "{} · {} {}",
                                if book.author.is_empty() {
                                    "-"
                                } else {
                                    book.author.as_str()
                                },
                                book.chapter_count,
                                ch_unit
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
                bottom_nav(ui, &nav.items(), 0);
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
            let fallback_title = tr("library");
            let title = app
                .detail_book
                .as_ref()
                .map(|b| b.title.as_str())
                .unwrap_or(fallback_title.as_str());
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
                                        "-"
                                    } else {
                                        book.author.as_str()
                                    };
                                    let status = if book.status.is_empty() {
                                        tr("ongoing")
                                    } else {
                                        book.status.clone()
                                    };
                                    let info_line = format!(
                                        "{author} · {status} · {} {}",
                                        app.detail_chapters.len(),
                                        tr("chapters_unit")
                                    );
                                    ui.text_with_layout(
                                        &info_line,
                                        TextStyle::new(t.caption_size, t.palette.secondary),
                                        LayoutStyle::fill_width(),
                                    );
                                    if !book.tags.is_empty() {
                                        let tags_str = book
                                            .tags
                                            .iter()
                                            .take(4)
                                            .cloned()
                                            .collect::<Vec<_>>()
                                            .join(" · ");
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
                        let lbl_read = tr("start_reading");
                        let lbl_lib = if book.in_library {
                            tr("in_library")
                        } else {
                            tr("add_to_library")
                        };
                        let lbl_dl = tr("download");
                        ui.hstack(
                            LayoutStyle::fill_width()
                                .with_align(Align::Center)
                                .with_gap(t.gap_sm),
                            |ui| {
                                action_button(
                                    ui,
                                    &lbl_read,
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
                                    &lbl_lib,
                                    Some(IconId::Bookmark),
                                    false,
                                    true,
                                    Some(Action::ToggleLibrary(book.id.clone())),
                                );
                                action_button(
                                    ui,
                                    &lbl_dl,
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

                let dl_tag = tr("downloaded");
                let read_tag = tr("finished_reading");
                let unread_tag = tr("unread");
                ui.vstack(LayoutStyle::fill(), |ui| {
                    if slice.is_empty() {
                        let empty_t = if app.detail_loading {
                            tr("loading")
                        } else {
                            tr("chapters_empty")
                        };
                        empty_state(ui, IconId::Toc, &empty_t, None, None);
                    } else {
                        let row_h = t.row_height.max(t.touch);
                        for ch in slice {
                            let meta = format!(
                                "{}{}",
                                if ch.downloaded {
                                    format!("{dl_tag} · ")
                                } else {
                                    String::new()
                                },
                                if ch.read {
                                    read_tag.as_str()
                                } else {
                                    unread_tag.as_str()
                                }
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
                let empty_t = tr("chapters_empty");
                let back_lbl = tr("return_library");
                empty_state(
                    ui,
                    IconId::Book,
                    &empty_t,
                    None,
                    Some((&back_lbl, Action::Navigate(Screen::Library))),
                );
            }
        });
        render_toast_overlay(app, ui);
    });
}

/// Direct `kindle-reader-kit::render_reader_view` bridge rendering the active
/// `AidokuEinkApp` comic session (`ReaderController` + `PageScene::FullBleedRaster`
/// + `ControlProfile::Comic` + `ReaderExtensionSlot`s) into a `Ui<'_, ReaderAction>`.
pub fn render_unified_comic_reader(
    app: &AidokuEinkApp,
    ui: &mut Ui<'_, ReaderAction>,
) -> Option<NodeId> {
    let session = app.reader.as_ref()?;
    let scene = session.scene.as_ref()?;
    Some(render_reader_view(ui, &session.unified, scene, &session.toc))
}

/// Unified ZStack Manga Reader powered by `kindle-reader-kit` (`PageScene::FullBleedRaster`,
/// `ControlProfile::Comic`, shared `ReaderControlPanel`, `ReaderExtensionSlot`s, and
/// `ImageLightboxState`) with Wave 2B direct-scanout fast path on clean pages.
pub fn view_reader(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let Some(ref session) = app.reader else {
        let empty_t = tr("chapters_empty");
        let back_lbl = tr("return_library");
        empty_state(
            ui,
            IconId::Book,
            &empty_t,
            None,
            Some((&back_lbl, Action::Navigate(Screen::Library))),
        );
        return;
    };

    let page_img = match session.scene.as_ref() {
        Some(PageScene::FullBleedRaster(img)) => Some(img.clone()),
        _ => session.current_image.clone(),
    };

    let has_lightbox = session.unified.lightbox().is_some();
    let chrome_visible = session.unified.chrome_visible() || app.reader_chrome_visible;
    let active_tab = session.unified.panel.active_tab;
    let has_overlay = has_lightbox || chrome_visible || app.toast_message.is_some();

    // Wave 2B Direct Scanout Fast Path: when reading cleanly with no chrome,
    // lightbox, or toast, emit ONLY the single full-bleed `DrawImage` command so
    // `EinkRuntime::detect_direct_scanout_image` presents directly to `/dev/fb0`.
    if !has_overlay
        && let Some(img) = page_img.clone()
    {
        ui.image(img, ImageFit::Stretch, LayoutStyle::fill());
        return;
    }

    ui.zstack(LayoutStyle::fill(), |ui| {
        // Layer 0: full-bleed pre-encoded manga page (`PageScene::FullBleedRaster`, `SurfaceClass::PhotoRaw`).
        if let Some(img) = page_img {
            ui.image(img, ImageFit::Stretch, LayoutStyle::fill());
        } else {
            ui.panel(LayoutStyle::fill(), BoxStyle::solid(Gray::WHITE), |_| {});
        }

        // Layer 1: Unified ImageLightbox overlay (comic zoom/pan).
        if let Some(lb) = session.unified.lightbox() {
            render_reader_lightbox(ui, lb);
            render_toast_overlay(app, ui);
            return;
        }

        // Layer 2: Unified `ReaderControlPanel` chrome (top bar + docked panel + bottom bar).
        if chrome_visible {
            let chapter = &session.chapters[session.chapter_idx];
            let total = session.pages.len().max(1);
            let page_label = format!("{} / {}", session.page_idx + 1, total);
            let ratio = ((session.page_idx + 1) as f32) / (total as f32);

            let lbl_toc = tr("table_of_contents");
            let lbl_marks = tr("bookmark");
            let lbl_display = tr("brightness");
            let lbl_comic = tr("reader_mode");
            let toolbar_items = [
                (
                    IconId::Toc,
                    lbl_toc.as_str(),
                    active_tab == ReaderPanelTab::Toc,
                    Action::Reader(ReaderAction::SelectTab(ReaderPanelTab::Toc)),
                ),
                (
                    IconId::Bookmark,
                    lbl_marks.as_str(),
                    active_tab == ReaderPanelTab::Bookmarks,
                    Action::Reader(ReaderAction::SelectTab(ReaderPanelTab::Bookmarks)),
                ),
                (
                    IconId::Light,
                    lbl_display.as_str(),
                    active_tab == ReaderPanelTab::Display,
                    Action::Reader(ReaderAction::SelectTab(ReaderPanelTab::Display)),
                ),
                (
                    IconId::Sliders,
                    lbl_comic.as_str(),
                    active_tab == ReaderPanelTab::ModeSettings,
                    Action::Reader(ReaderAction::SelectTab(ReaderPanelTab::ModeSettings)),
                ),
                (
                    IconId::More,
                    "更多",
                    active_tab == ReaderPanelTab::Extensions,
                    Action::Reader(ReaderAction::SelectTab(ReaderPanelTab::Extensions)),
                ),
            ];

            ui.vstack(
                LayoutStyle::fill().with_justify(Justify::SpaceBetween),
                |ui| {
                    render_unified_top_bar(
                        ui,
                        &session.book.title,
                        &chapter.title,
                        session.bookmarked,
                        &session.unified.panel.extensions,
                    );

                    // Middle area: keep completely transparent when no tab is docked
                    // so center manga artwork stays untouched and dirty area stays < 25%.
                    if active_tab != ReaderPanelTab::None {
                        ui.vstack(LayoutStyle::fill().with_justify(Justify::End), |ui| {
                            render_unified_control_panel(app, session, ui);
                        });
                    }

                    reader_toolbar(ui, &toolbar_items, ratio, &page_label);
                },
            );
        }

        render_toast_overlay(app, ui);
    });
}

fn reader_pill_button(
    ui: &mut Ui<'_, Action>,
    label: &str,
    width: u16,
    active: bool,
    enabled: bool,
    on_tap: Option<Action>,
) {
    let t = *ui.theme();
    let (accent_bg, accent_fg) = if t.dark_surface {
        (Gray::WHITE, Gray::BLACK)
    } else {
        (Gray::BLACK, Gray::WHITE)
    };
    let (bg, fg, border) = if !enabled {
        (t.palette.pale, t.palette.disabled, t.palette.weak_line)
    } else if active {
        (accent_bg, accent_fg, accent_bg)
    } else {
        (t.palette.paper, t.palette.ink, t.palette.ink)
    };
    let btn = ui.panel(
        LayoutStyle::fixed(width.max(t.touch), t.touch)
            .with_align(Align::Center)
            .with_justify(Justify::Center),
        BoxStyle::bordered(Some(bg), border, t.control_border),
        |ui| {
            ui.text(
                label,
                TextStyle::new(t.caption_size, fg)
                    .with_bold(active)
                    .with_align(TextAlign::Center)
                    .with_max_lines(1),
            );
        },
    );
    if enabled && let Some(act) = on_tap {
        ui.on_touch(btn, act, PressStyle::InvertBinary);
    }
}

fn render_unified_top_bar(
    ui: &mut Ui<'_, Action>,
    title: &str,
    chapter_title: &str,
    bookmarked: bool,
    extensions: &[ReaderExtensionSlot],
) {
    let t = *ui.theme();
    let max_top_slots = if t.scribe { 2 } else { 1 };
    let top_slots: Vec<&ReaderExtensionSlot> = extensions
        .iter()
        .filter(|s| s.placement == SlotPlacement::TopBar)
        .take(max_top_slots)
        .collect();

    ui.panel(
        LayoutStyle::fill_width()
            .with_height(Size::Fixed(t.header_height))
            .with_padding(Edges::vh(0, t.gap_md)),
        BoxStyle::bordered(Some(t.palette.paper), t.palette.ink, t.control_border),
        |ui| {
            ui.hstack(
                LayoutStyle::fill()
                    .with_align(Align::Center)
                    .with_gap(t.gap_sm),
                |ui| {
                    icon_button(ui, IconId::Back, false, Action::Reader(ReaderAction::Back));
                    ui.vstack(
                        LayoutStyle::fill_width().with_justify(Justify::Center),
                        |ui| {
                            ui.text(
                                title,
                                TextStyle::new(t.heading_size, t.palette.ink)
                                    .with_bold(true)
                                    .with_max_lines(1),
                            );
                            if !chapter_title.is_empty() {
                                ui.text(
                                    chapter_title,
                                    TextStyle::new(t.meta_size, t.palette.muted).with_max_lines(1),
                                );
                            }
                        },
                    );
                    for slot in top_slots {
                        let chip_w = if t.scribe { 112 } else { 88 };
                        reader_pill_button(
                            ui,
                            &slot.label,
                            chip_w,
                            slot.active,
                            true,
                            Some(Action::Reader(ReaderAction::Extension(slot.id.clone()))),
                        );
                    }
                    icon_button(
                        ui,
                        IconId::Bookmark,
                        bookmarked,
                        Action::Reader(ReaderAction::ToggleBookmark),
                    );
                },
            );
        },
    );
}

fn render_reader_lightbox(ui: &mut Ui<'_, Action>, lb: &ImageLightboxState) {
    let t = *ui.theme();
    let zoom_text = format!("{:.0}%", lb.zoom_pan.zoom * 100.0);
    let caption = lb.caption.as_deref().unwrap_or("缩放预览");
    let target_w = t.logical_width.saturating_sub(u32::from(t.margin) * 2).max(64);
    let target_h = t
        .logical_height
        .saturating_sub(u32::from(t.header_height) + u32::from(t.toolbar_height) + 32)
        .max(64);
    let view_img = lb.render_image(target_w, target_h);

    ui.modal_barrier(
        LayoutStyle::fill(),
        BoxStyle::solid(t.palette.paper),
        None,
        |ui| {
            ui.vstack(LayoutStyle::fill(), |ui| {
                ui.panel(
                    LayoutStyle::fill_width()
                        .with_height(Size::Fixed(t.header_height))
                        .with_padding(Edges::vh(0, t.gap_md)),
                    BoxStyle::bordered(Some(t.palette.paper), t.palette.ink, t.control_border),
                    |ui| {
                        ui.hstack(
                            LayoutStyle::fill()
                                .with_align(Align::Center)
                                .with_gap(t.gap_sm),
                            |ui| {
                                ui.text_with_layout(
                                    caption,
                                    TextStyle::new(t.heading_size, t.palette.ink)
                                        .with_bold(true)
                                        .with_max_lines(1),
                                    LayoutStyle::fill_width(),
                                );
                                ui.text_with_layout(
                                    &zoom_text,
                                    TextStyle::new(t.caption_size, t.palette.secondary)
                                        .with_bold(true)
                                        .with_align(TextAlign::Center),
                                    LayoutStyle::fixed(64, t.touch),
                                );
                                reader_pill_button(
                                    ui,
                                    "-",
                                    t.touch,
                                    false,
                                    lb.is_zoomed(),
                                    Some(Action::Reader(ReaderAction::LightboxZoomStep(-1))),
                                );
                                reader_pill_button(
                                    ui,
                                    "1:1",
                                    t.touch + 12,
                                    false,
                                    lb.is_zoomed(),
                                    Some(Action::Reader(ReaderAction::LightboxResetZoom)),
                                );
                                reader_pill_button(
                                    ui,
                                    "+",
                                    t.touch,
                                    false,
                                    lb.zoom_pan.zoom < 2.99,
                                    Some(Action::Reader(ReaderAction::LightboxZoomStep(1))),
                                );
                                icon_button(
                                    ui,
                                    IconId::Close,
                                    false,
                                    Action::Reader(ReaderAction::CloseLightbox),
                                );
                            },
                        );
                    },
                );
                ui.panel(
                    LayoutStyle::fill().with_padding(Edges::all(t.gap_md)),
                    BoxStyle::solid(t.palette.paper),
                    |ui| {
                        ui.image(view_img, ImageFit::Contain, LayoutStyle::fill());
                    },
                );
            });
        },
    );
}

fn render_unified_control_panel(
    app: &AidokuEinkApp,
    session: &super::state::ReaderSession,
    ui: &mut Ui<'_, Action>,
) {
    let t = *ui.theme();
    ui.panel(
        LayoutStyle::fill_width()
            .with_padding(Edges::all(t.gap_md))
            .with_gap(t.gap_sm),
        BoxStyle::bordered(Some(t.palette.paper), t.palette.ink, t.popup_border),
        |ui| match session.unified.panel.active_tab {
            ReaderPanelTab::None => {}
            ReaderPanelTab::Toc => render_unified_toc_tab(session, ui),
            ReaderPanelTab::Bookmarks => render_unified_bookmarks_tab(session, ui),
            ReaderPanelTab::Display => render_unified_display_tab(app, session, ui),
            ReaderPanelTab::ModeSettings => {
                if let ControlProfile::Comic(ref comic) = session.unified.panel.profile {
                    render_unified_comic_settings_tab(comic, ui);
                }
            }
            ReaderPanelTab::Extensions => render_unified_extensions_tab(app, session, ui),
        },
    );
}

fn render_unified_toc_tab(session: &super::state::ReaderSession, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let per_page = if t.scribe { 6 } else { 4 };
    let total_pages = session.toc.len().div_ceil(per_page).max(1);
    let cur_page = session.unified.panel.toc_page.min(total_pages - 1);
    let start = cur_page * per_page;
    let end = (start + per_page).min(session.toc.len());

    ui.hstack(
        LayoutStyle::fill_width()
            .with_align(Align::Center)
            .with_justify(Justify::SpaceBetween),
        |ui| {
            ui.text(
                &format!("{} ({}/{})", tr("table_of_contents"), cur_page + 1, total_pages),
                TextStyle::new(t.heading_size, t.palette.ink).with_bold(true),
            );
            icon_button(ui, IconId::Close, false, Action::CloseReaderPanel);
        },
    );

    if session.toc.is_empty() {
        let empty_t = tr("chapters_empty");
        empty_state(ui, IconId::Toc, &empty_t, None, None);
        return;
    }

    for item in &session.toc[start..end] {
        let is_current = item.chapter_index == session.chapter_idx;
        let row = ui.panel(
            LayoutStyle::fill_width()
                .with_height(Size::Fixed(t.touch))
                .with_padding(Edges::vh(0, t.gap_md)),
            BoxStyle::bordered(Some(t.palette.paper), t.palette.weak_line, t.rule_width),
            |ui| {
                ui.hstack(
                    LayoutStyle::fill()
                        .with_align(Align::Center)
                        .with_justify(Justify::SpaceBetween)
                        .with_gap(t.gap_sm),
                    |ui| {
                        ui.text_with_layout(
                            &item.title,
                            TextStyle::new(t.body_size, t.palette.ink)
                                .with_bold(is_current)
                                .with_max_lines(1),
                            LayoutStyle::fill_width(),
                        );
                        if let Some(meta) = &item.meta {
                            ui.text_with_layout(
                                meta,
                                TextStyle::new(t.meta_size, t.palette.muted)
                                    .with_align(TextAlign::Right)
                                    .with_max_lines(1),
                                LayoutStyle::fixed(72, t.touch),
                            );
                        }
                        if is_current {
                            ui.icon(IconId::Check, t.icon_size, t.palette.ink, true);
                        }
                    },
                );
            },
        );
        ui.on_touch(
            row,
            Action::Reader(ReaderAction::SelectChapter(item.chapter_index)),
            PressStyle::InvertBinary,
        );
    }

    if total_pages > 1 {
        ui.hstack(
            LayoutStyle::fill_width()
                .with_justify(Justify::SpaceBetween)
                .with_align(Align::Center),
            |ui| {
                action_button(
                    ui,
                    "上一页",
                    Some(IconId::Prev),
                    false,
                    cur_page > 0,
                    Some(Action::Reader(ReaderAction::TocPageStep(-1))),
                );
                ui.text(
                    &format!("{} / {}", cur_page + 1, total_pages),
                    TextStyle::new(t.caption_size, t.palette.secondary),
                );
                action_button(
                    ui,
                    "下一页",
                    Some(IconId::Next),
                    false,
                    cur_page + 1 < total_pages,
                    Some(Action::Reader(ReaderAction::TocPageStep(1))),
                );
            },
        );
    }
}

fn render_unified_bookmarks_tab(session: &super::state::ReaderSession, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    ui.hstack(
        LayoutStyle::fill_width()
            .with_align(Align::Center)
            .with_justify(Justify::SpaceBetween),
        |ui| {
            ui.text(
                &tr("bookmark"),
                TextStyle::new(t.heading_size, t.palette.ink).with_bold(true),
            );
            icon_button(ui, IconId::Close, false, Action::CloseReaderPanel);
        },
    );
    let bookmarks = session.unified.bookmarks();
    if bookmarks.is_empty() {
        empty_state(
            ui,
            IconId::Bookmark,
            "暂无书签",
            Some("点击顶栏书签图标保存当前页面"),
            Some(("添加书签", Action::Reader(ReaderAction::ToggleBookmark))),
        );
        return;
    }
    let max_rows = if t.scribe { 6 } else { 4 };
    for (idx, bm) in bookmarks.iter().take(max_rows).enumerate() {
        ui.hstack(
            LayoutStyle::fill_width()
                .with_height(Size::Fixed(t.touch))
                .with_align(Align::Center)
                .with_gap(t.gap_sm),
            |ui| {
                let row = ui.panel(
                    LayoutStyle::fill()
                        .with_padding(Edges::vh(0, t.gap_md))
                        .with_align(Align::Start)
                        .with_justify(Justify::Center),
                    BoxStyle::bordered(Some(t.palette.paper), t.palette.weak_line, t.rule_width),
                    |ui| {
                        ui.text(
                            &bm.label,
                            TextStyle::new(t.body_size, t.palette.ink).with_max_lines(1),
                        );
                    },
                );
                ui.on_touch(
                    row,
                    Action::Reader(ReaderAction::JumpToBookmark(idx)),
                    PressStyle::InvertBinary,
                );
                icon_button(
                    ui,
                    IconId::Trash,
                    false,
                    Action::Reader(ReaderAction::RemoveBookmark(idx)),
                );
            },
        );
    }
}

fn render_unified_display_tab(
    app: &AidokuEinkApp,
    session: &super::state::ReaderSession,
    ui: &mut Ui<'_, Action>,
) {
    let t = *ui.theme();
    let d = session.unified.panel.display;
    ui.hstack(
        LayoutStyle::fill_width()
            .with_align(Align::Center)
            .with_justify(Justify::SpaceBetween),
        |ui| {
            ui.text(
                &tr("frontlight_warmth"),
                TextStyle::new(t.heading_size, t.palette.ink).with_bold(true),
            );
            icon_button(ui, IconId::Close, false, Action::CloseReaderPanel);
        },
    );

    toggle_row(
        ui,
        &tr("night_mode"),
        None,
        d.dark_mode,
        Action::Reader(ReaderAction::ToggleDarkMode),
    );

    slider(
        ui,
        &tr("brightness"),
        i32::from(d.frontlight_brightness),
        0,
        i32::from(FRONTLIGHT_MAX_LEVEL),
        2,
        Some(&format!("{}/{}", d.frontlight_brightness, FRONTLIGHT_MAX_LEVEL)),
        |val| {
            Action::Reader(ReaderAction::SetFrontlightBrightness(
                val.clamp(0, i32::from(FRONTLIGHT_MAX_LEVEL)) as u8,
            ))
        },
    );

    if app.device.has_warmth() && t.scribe {
        slider(
            ui,
            &tr("warmth"),
            i32::from(d.frontlight_warmth),
            0,
            i32::from(FRONTLIGHT_MAX_LEVEL),
            2,
            Some(&format!("{}/{}", d.frontlight_warmth, FRONTLIGHT_MAX_LEVEL)),
            |val| {
                Action::Reader(ReaderAction::SetFrontlightWarmth(
                    val.clamp(0, i32::from(FRONTLIGHT_MAX_LEVEL)) as u8,
                ))
            },
        );
    }

    let refresh_idx = match d.refresh_preset {
        RefreshPreset::HighQuality => 0,
        RefreshPreset::Normal | RefreshPreset::KindleSwipe => 1,
        RefreshPreset::Fast => 2,
    };
    segmented_control(
        ui,
        &[
            (
                "高清",
                Action::Reader(ReaderAction::SetRefreshPreset(RefreshPreset::HighQuality)),
            ),
            (
                "均衡",
                Action::Reader(ReaderAction::SetRefreshPreset(RefreshPreset::Normal)),
            ),
            (
                "极速",
                Action::Reader(ReaderAction::SetRefreshPreset(RefreshPreset::Fast)),
            ),
        ],
        refresh_idx,
    );

    ui.hstack(
        LayoutStyle::fill_width()
            .with_align(Align::Center)
            .with_justify(Justify::SpaceBetween)
            .with_gap(t.gap_sm),
        |ui| {
            action_button(
                ui,
                "全屏刷新",
                Some(IconId::Refresh),
                false,
                true,
                Some(Action::Reader(ReaderAction::TriggerFullRefresh)),
            );
            action_button(
                ui,
                "缩放视图",
                None,
                false,
                true,
                Some(Action::Reader(ReaderAction::OpenLightbox)),
            );
        },
    );
}

fn render_unified_comic_settings_tab(comic: &ComicControlState, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    ui.hstack(
        LayoutStyle::fill_width()
            .with_align(Align::Center)
            .with_justify(Justify::SpaceBetween),
        |ui| {
            ui.text(
                &tr("setting_reading_display"),
                TextStyle::new(t.heading_size, t.palette.ink).with_bold(true),
            );
            icon_button(ui, IconId::Close, false, Action::CloseReaderPanel);
        },
    );

    let layout_idx = match comic.layout_mode {
        ComicLayoutMode::Single => 0,
        ComicLayoutMode::DoubleSpread => 1,
        ComicLayoutMode::VerticalStrip => 2,
        ComicLayoutMode::PanelSplit => 3,
    };
    segmented_control(
        ui,
        &[
            ("单页", Action::Reader(ReaderAction::SetComicLayout(ComicLayoutMode::Single))),
            ("双页", Action::Reader(ReaderAction::SetComicLayout(ComicLayoutMode::DoubleSpread))),
            ("条漫", Action::Reader(ReaderAction::SetComicLayout(ComicLayoutMode::VerticalStrip))),
            ("分镜", Action::Reader(ReaderAction::SetComicLayout(ComicLayoutMode::PanelSplit))),
        ],
        layout_idx,
    );

    let dir_idx = match comic.direction {
        ComicDirection::Rtl => 0,
        ComicDirection::Ltr => 1,
        ComicDirection::Vertical => 2,
    };
    segmented_control(
        ui,
        &[
            ("右→左", Action::Reader(ReaderAction::SetComicDirection(ComicDirection::Rtl))),
            ("左→右", Action::Reader(ReaderAction::SetComicDirection(ComicDirection::Ltr))),
            ("竖向", Action::Reader(ReaderAction::SetComicDirection(ComicDirection::Vertical))),
        ],
        dir_idx,
    );

    let dither_idx = match comic.dither {
        SpatialDither::Off => 0,
        SpatialDither::Bayer8 => 1,
        SpatialDither::BlueNoise => 2,
        SpatialDither::FloydSteinberg => 3,
    };
    segmented_control(
        ui,
        &[
            ("关闭", Action::Reader(ReaderAction::SetComicDither(SpatialDither::Off))),
            ("Bayer8", Action::Reader(ReaderAction::SetComicDither(SpatialDither::Bayer8))),
            ("蓝噪", Action::Reader(ReaderAction::SetComicDither(SpatialDither::BlueNoise))),
            ("Floyd", Action::Reader(ReaderAction::SetComicDither(SpatialDither::FloydSteinberg))),
        ],
        dither_idx,
    );

    slider(
        ui,
        "对比度",
        comic.contrast,
        -60,
        60,
        10,
        Some(&format!("{:+}", comic.contrast)),
        |val| Action::Reader(ReaderAction::SetComicContrast(val)),
    );

    ui.hstack(
        LayoutStyle::fill_width()
            .with_align(Align::Center)
            .with_justify(Justify::SpaceBetween)
            .with_gap(t.gap_sm),
        |ui| {
            filter_chip(
                ui,
                "智能切边",
                comic.smart_crop,
                Action::Reader(ReaderAction::ToggleSmartCrop),
            );
            filter_chip(
                ui,
                &format!("锐化 {:.1}", comic.sharpen),
                comic.sharpen > 0.05,
                Action::Reader(ReaderAction::SetComicSharpenPercent(
                    if comic.sharpen > 0.05 { 0 } else { 80 },
                )),
            );
            action_button(
                ui,
                "缩放 1:1",
                None,
                false,
                true,
                Some(Action::Reader(ReaderAction::ResetComicZoom)),
            );
        },
    );
}

fn render_unified_extensions_tab(
    app: &AidokuEinkApp,
    session: &super::state::ReaderSession,
    ui: &mut Ui<'_, Action>,
) {
    let t = *ui.theme();
    let q = app.download_queue_status();
    ui.hstack(
        LayoutStyle::fill_width()
            .with_align(Align::Center)
            .with_justify(Justify::SpaceBetween),
        |ui| {
            ui.text(
                "扩展操作",
                TextStyle::new(t.heading_size, t.palette.ink).with_bold(true),
            );
            icon_button(ui, IconId::Close, false, Action::CloseReaderPanel);
        },
    );
    for slot in &session.unified.panel.extensions {
        let subtitle = match slot.id.as_str() {
            "download" => Some(format!(
                "进行中 {} · 排队 {} · 已完成 {}",
                q.active, q.queued, q.completed
            )),
            "source_settings" => Some(session.book.source_id.clone()),
            "tracking" => Some(if app.prefs.tracking_auto_sync {
                "自动同步已开启".to_owned()
            } else {
                "手动/暂停".to_owned()
            }),
            _ => None,
        };
        toggle_row(
            ui,
            &slot.label,
            subtitle.as_deref(),
            slot.active,
            Action::Reader(ReaderAction::Extension(slot.id.clone())),
        );
    }
}

/// History screen: reading progress timeline with quick resume and clear action.
pub fn view_history(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let nav = NavLabels::load();
    let per_page = if t.scribe { 10 } else { 7 };
    let total_pages = app.history_entries.len().div_ceil(per_page).max(1);
    let current_page = app.history_page.min(total_pages.saturating_sub(1));
    let start = current_page * per_page;
    let slice = &app.history_entries[start..(start + per_page).min(app.history_entries.len())];

    let title_history = tr("reading_history");
    let page_unit = tr("pages_unit");
    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            page_header(
                ui,
                &title_history,
                None,
                (!app.history_entries.is_empty()).then_some((IconId::Trash, Action::ClearHistory)),
            );

            ui.vstack(LayoutStyle::fill(), |ui| {
                if slice.is_empty() {
                    let empty_t = tr("empty_history");
                    let back_lbl = tr("return_library");
                    empty_state(
                        ui,
                        IconId::List,
                        &empty_t,
                        None,
                        Some((&back_lbl, Action::Navigate(Screen::Library))),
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
                            .unwrap_or("-");
                        let meta = format!(
                            "{ch_title} · {} / {} {page_unit}",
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
            bottom_nav(ui, &nav.items(), 2);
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

    let title_dl = tr("downloads");
    let page_unit = tr("pages_unit");
    let lbl_pause = tr("pause_download");
    let lbl_resume = tr("resume_download");
    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            page_header(
                ui,
                &title_dl,
                Some((IconId::Back, Action::Navigate(Screen::Settings))),
                None,
            );
            ui.vstack(LayoutStyle::fill(), |ui| {
                if slice.is_empty() {
                    let empty_t = tr("no_downloads");
                    let back_lbl = tr("return_library");
                    empty_state(
                        ui,
                        IconId::Download,
                        &empty_t,
                        None,
                        Some((&back_lbl, Action::Navigate(Screen::Library))),
                    );
                } else {
                    let row_h = (t.row_height + 10).max(t.touch);
                    for job in slice {
                        let status = format!(
                            "{} · {} / {} {page_unit}",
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
                                                &lbl_resume
                                            } else {
                                                &lbl_pause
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
/// policy, dark mode, shared font store, and Kindle device diagnostics.
pub fn view_settings(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let nav = NavLabels::load();
    let title_settings = tr("settings");
    let lbl_dl = tr("downloads");
    let lbl_import = tr("import_local");
    let lbl_light = tr("frontlight_warmth");
    let lbl_refresh = tr("screen_refresh");
    let lbl_crop = tr("crop_borders");
    let lbl_night = tr("night_mode");
    let lbl_device = tr("device");

    ui.zstack(LayoutStyle::fill(), |ui| {
        ui.panel(LayoutStyle::fill(), BoxStyle::solid(t.palette.paper), |ui| {
            page_header(
                ui,
                &title_settings,
                None,
                Some((IconId::Power, Action::Quit)),
            );

            ui.vstack(
                LayoutStyle::fill()
                    .with_padding(Edges::vh(t.gap_md, t.margin))
                    .with_gap(t.gap_sm),
                |ui| {
                    let q = app.download_queue_status();
                    settings_action_row(
                        ui,
                        IconId::Download,
                        &lbl_dl,
                        &format!(
                            "进行中 {} · 排队 {} · 已完成 {}",
                            q.active, q.queued, q.completed
                        ),
                        Action::Navigate(Screen::Downloads),
                    );
                    settings_action_row(
                        ui,
                        IconId::Plus,
                        &lbl_import,
                        &tr("local_formats"),
                        Action::ImportLocalDirectory,
                    );
                    settings_action_row(
                        ui,
                        IconId::Light,
                        &lbl_light,
                        &format!(
                            "{} {} / 24 · {} {} / 24",
                            tr("brightness"),
                            app.prefs.brightness,
                            tr("warmth"),
                            app.prefs.warmth
                        ),
                        Action::OpenSettingsFrontlight,
                    );
                    settings_action_row(
                        ui,
                        IconId::Refresh,
                        &lbl_refresh,
                        &format!("{}: {} {}", tr("refresh_interval"), app.full_refresh_every, tr("pages_unit")),
                        Action::OpenSettingsRefresh,
                    );

                    toggle_row(
                        ui,
                        &lbl_crop,
                        None,
                        app.prefs.crop_borders,
                        Action::ToggleCropBorders,
                    );
                    toggle_row(
                        ui,
                        &lbl_night,
                        None,
                        app.prefs.night_mode,
                        Action::ToggleDarkMode,
                    );

                    // Storage & device info panel.
                    let font_summary = if let Some(ref fi) = app.font_info {
                        format!(
                            "共享字体: {} ({} KiB mmap)",
                            fi.store_root.display(),
                            fi.mmap_bytes / 1024
                        )
                    } else {
                        "共享字体: 内置回退字形".to_owned()
                    };
                    let device_summary = format!(
                        "{} · {}×{} 逻辑 / {}×{} 物理",
                        app.device.name(),
                        t.logical_width,
                        t.logical_height,
                        t.physical_width,
                        t.physical_height
                    );
                    let stats_summary = format!(
                        "{}: {} {} · {}: {}",
                        tr("library"),
                        app.library_books.len(),
                        tr("books_unit"),
                        tr("source_list"),
                        app.sources.len()
                    );

                    ui.panel(
                        LayoutStyle::fill_width()
                            .with_padding(Edges::all(t.gap_md))
                            .with_gap(t.gap_sm),
                        BoxStyle::bordered(Some(t.palette.pale), t.palette.line, t.rule_width),
                        |ui| {
                            ui.text(
                                &lbl_device,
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

            bottom_nav(ui, &nav.items(), 3);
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
