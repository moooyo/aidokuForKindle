//! Screen views for `aidoku-eink` built exclusively with `kindle-eink-ui`
//! widgets, localized via `crate::tr` (Simplified Chinese default) and
//! responsive to Kindle Scribe (`930x1240`) and Kindle Paperwhite 6 (`636x848`).

use kindle_app_shell::{
    PopoverOverlayModel, SettingsRow, SettingsSection, ShelfCardItem, ShellNavTab,
    SleepCoverModel, render_cover_grid, render_popover_overlay, render_settings_sections,
    render_shell_bottom_nav, render_sleep_cover,
    render_toast_overlay as render_shell_toast_overlay,
};
use kindle_eink_ui::{
    Align, BoxStyle, Edges, IconId, ImageFit, Justify, LayoutStyle, NodeId, PopoverItem,
    PressStyle, Size, TextAlign, TextStyle, ThemeMetrics, Ui, action_button, cover_card,
    empty_state, filter_chip, frontlight_panel, icon_button, page_bar, page_header,
    refresh_policy_panel, tab_strip, text_input, toggle_row, touch_keyboard,
};
use kindle_reader_kit::{
    PageScene, ReaderAction, render_reader_view, render_reader_view_mapped,
};

use crate::input::bundled_dictionary;
use crate::tr;

use super::state::{Action, AidokuEinkApp, LibrarySort, ReaderSubPanel, Screen};

/// Compute `(sources_per_page, max_repo_rows)` from the active logical viewport
/// so installed source rows and repository rows never overflow `bottom_nav` on
/// KPW6 portrait (`636x848`), KPW6 landscape (`848x636`), or Scribe.
pub(crate) fn browse_sources_per_page(t: &ThemeMetrics, has_repo: bool) -> (usize, usize) {
    let max_repo_rows = if !has_repo {
        0
    } else if t.scribe {
        if t.landscape { 2 } else { 3 }
    } else if t.landscape {
        1
    } else {
        2
    };
    let row_h = (t.row_height + 10).max(t.touch);
    let row_stride = u32::from(row_h + t.gap_sm);
    let reserved = u32::from(t.header_height)
        + u32::from(t.bottom_nav_height)
        + u32::from(t.page_bar_height)
        + u32::from(t.gap_md) * 2
        + if max_repo_rows > 0 {
            u32::from(t.caption_size)
                + u32::from(t.gap_sm) * 2
                + (max_repo_rows as u32) * row_stride
        } else {
            0
        };
    let avail = t.logical_height.saturating_sub(reserved);
    let sources_per_page = ((avail + u32::from(t.gap_sm)) / row_stride.max(1)).clamp(2, 8) as usize;
    (sources_per_page, max_repo_rows)
}

pub(crate) fn search_rows_per_page(t: &ThemeMetrics, ime_open: bool) -> usize {
    if ime_open {
        if t.scribe {
            if t.landscape { 3 } else { 4 }
        } else if t.landscape {
            2
        } else {
            3
        }
    } else if t.scribe {
        if t.landscape { 6 } else { 8 }
    } else if t.landscape {
        4
    } else {
        6
    }
}

pub(crate) fn detail_chapters_per_page(t: &ThemeMetrics) -> usize {
    if t.scribe {
        if t.landscape { 5 } else { 8 }
    } else if t.landscape {
        4
    } else {
        5
    }
}

pub(crate) fn history_rows_per_page(t: &ThemeMetrics) -> usize {
    if t.scribe {
        if t.landscape { 7 } else { 10 }
    } else if t.landscape {
        5
    } else {
        7
    }
}

pub(crate) fn downloads_rows_per_page(t: &ThemeMetrics) -> usize {
    if t.scribe {
        if t.landscape { 7 } else { 10 }
    } else if t.landscape {
        5
    } else {
        7
    }
}

fn truncate_chip_label(label: &str, max_chars: usize) -> String {
    let mut chars = label.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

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

    fn tabs(&self) -> [ShellNavTab<'_, Action>; 4] {
        [
            ShellNavTab {
                icon: IconId::Book,
                label: self.library.as_str(),
                action: Action::Navigate(Screen::Library),
            },
            ShellNavTab {
                icon: IconId::Grid,
                label: self.browse.as_str(),
                action: Action::Navigate(Screen::Browse),
            },
            ShellNavTab {
                icon: IconId::List,
                label: self.history.as_str(),
                action: Action::Navigate(Screen::History),
            },
            ShellNavTab {
                icon: IconId::Settings,
                label: self.settings.as_str(),
                action: Action::Navigate(Screen::Settings),
            },
        ]
    }
}

fn render_toast_overlay(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    render_shell_toast_overlay(ui, app.toast_message.as_deref(), true);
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
                        let badges: Vec<String> = slice
                            .iter()
                            .map(|book| {
                                if book.unread > 0 {
                                    format!("{} {}", book.unread, lbl_unread)
                                } else {
                                    tr("finished_reading")
                                }
                            })
                            .collect();
                        let cards: Vec<ShelfCardItem<'_, Action>> = slice
                            .iter()
                            .zip(badges.iter())
                            .map(|(book, badge)| ShelfCardItem {
                                title: &book.title,
                                subtitle: (!book.author.is_empty()).then_some(book.author.as_str()),
                                meta: Some(badge.as_str()),
                                cover: app.images.get_cached_cover(&book.id),
                                action: Action::OpenBookDetail(book.id.clone()),
                            })
                            .collect();
                        render_cover_grid(ui, cols, &cards);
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
            render_shell_bottom_nav(ui, &nav.tabs(), 0);
        });

        // Sort popover overlay wrapped in modal_barrier so taps never leak to grid beneath.
        if app.sort_popover_open {
            let lbl_recent = tr("sort_recent");
            let lbl_title = tr("sort_title");
            let lbl_sort = tr("sort");
            let items = [
                PopoverItem::new(&lbl_recent, Action::SetLibrarySort(LibrarySort::Recent))
                    .with_checked(app.sort == LibrarySort::Recent),
                PopoverItem::new(&lbl_title, Action::SetLibrarySort(LibrarySort::Title))
                    .with_checked(app.sort == LibrarySort::Title),
                PopoverItem::new(&lbl_unread, Action::SetLibrarySort(LibrarySort::Unread))
                    .with_checked(app.sort == LibrarySort::Unread),
            ];
            render_popover_overlay(
                ui,
                PopoverOverlayModel {
                    title: Some(&lbl_sort),
                    items: &items,
                    on_dismiss: Action::ToggleSortPopover,
                    anchor_top: Some(t.header_height + t.gap_sm),
                    anchor_right: Some(t.margin),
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
                    let max_chips = if t.scribe || t.landscape { 4 } else { 3 };
                    let max_chars = if t.scribe || t.landscape { 12 } else { 8 };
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
                                    for (idx, flt) in app
                                        .active_source_filters
                                        .iter()
                                        .take(max_chips)
                                        .enumerate()
                                    {
                                        let label = truncate_chip_label(&flt.title, max_chars);
                                        filter_chip(
                                            ui,
                                            &label,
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
                let (per_page, max_repo_rows) =
                    browse_sources_per_page(&t, app.repository.is_some());
                let total_pages = app.sources.len().div_ceil(per_page.max(1)).max(1);
                let current_page = app.sources_page.min(total_pages.saturating_sub(1));
                let start = current_page * per_page;
                let source_slice =
                    &app.sources[start..(start + per_page).min(app.sources.len())];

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
                            for src in source_slice {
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
                                                            .with_bold(true)
                                                            .with_max_lines(1),
                                                        );
                                                        ui.text(
                                                            &meta,
                                                            TextStyle::new(
                                                                t.meta_size,
                                                                t.palette.muted,
                                                            )
                                                            .with_max_lines(1),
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
                            if let Some(ref repo) = app.repository
                                && max_repo_rows > 0
                            {
                                ui.text(
                                    &format!("仓库: {} ({} 个可用)", repo.name, repo.sources.len()),
                                    TextStyle::new(t.caption_size, t.palette.secondary)
                                        .with_bold(true)
                                        .with_max_lines(1),
                                );
                                for rsrc in repo.sources.iter().take(max_repo_rows) {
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
                                                        installed_ver
                                                            .is_none_or(|v| v < rsrc.version),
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
                if total_pages > 1 {
                    page_bar(
                        ui,
                        current_page + 1,
                        total_pages,
                        (current_page > 0).then_some(Action::SourcesPrevPage),
                        (current_page + 1 < total_pages).then_some(Action::SourcesNextPage),
                    );
                }
            }
            render_shell_bottom_nav(ui, &nav.tabs(), 1);
        });
        render_toast_overlay(app, ui);
    });
}

/// Search screen: `TextInputState` (with `AdmissionPolicy`), Pinyin `touch_keyboard`,
/// and paged search results.
pub fn view_search(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let nav = NavLabels::load();
    let per_page = search_rows_per_page(&t, app.ime.is_open());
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
                render_shell_bottom_nav(ui, &nav.tabs(), 0);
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
                let cover_w = if t.scribe {
                    if t.landscape { 140 } else { 180 }
                } else if t.landscape {
                    104
                } else {
                    136
                };
                let cover_h = if t.scribe {
                    if t.landscape { 190 } else { 250 }
                } else if t.landscape {
                    144
                } else {
                    188
                };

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
                let per_page = detail_chapters_per_page(&t);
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

/// Unified ZStack Manga Reader powered directly by
/// `kindle_reader_kit::render_reader_view_mapped` (`PageScene::FullBleedRaster`,
/// `ControlProfile::Comic`, shared `ReaderControlPanel`, `ReaderExtensionSlot`s,
/// and 2x-physical `ImageLightboxState`). Calling `render_reader_view_mapped`
/// consistently across hidden and visible chrome states keeps base-layer tile
/// hashes identical so toggling reader chrome keeps dirty ratio `< 25%` on both
/// KSC and KPW6 while retaining the zero-copy `preencoded_spec` raster path.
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

    let fallback_scene;
    let scene = if let Some(ref scene) = session.scene {
        scene
    } else if let Some(ref img) = session.current_image {
        fallback_scene = PageScene::FullBleedRaster(img.clone());
        &fallback_scene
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
        return;
    };

    if app.toast_message.is_some() {
        ui.zstack(LayoutStyle::fill(), |ui| {
            render_reader_view_mapped(
                ui,
                &session.unified,
                scene,
                &session.toc,
                Action::Reader,
            );
            render_toast_overlay(app, ui);
        });
    } else {
        render_reader_view_mapped(
            ui,
            &session.unified,
            scene,
            &session.toc,
            Action::Reader,
        );
    }
}

/// History screen: reading progress timeline with quick resume and clear action.
pub fn view_history(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let nav = NavLabels::load();
    let per_page = history_rows_per_page(&t);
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
            render_shell_bottom_nav(ui, &nav.tabs(), 2);
        });
        render_toast_overlay(app, ui);
    });
}

/// Downloads queue screen.
pub fn view_downloads(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let per_page = downloads_rows_per_page(&t);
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

            let compact_landscape = !t.scribe && t.landscape;
            let gap = if compact_landscape { 6 } else { t.gap_sm };
            let pad_v = if compact_landscape { t.gap_sm } else { t.gap_md };
            ui.vstack(
                LayoutStyle::fill()
                    .with_padding(Edges::vh(pad_v, t.margin))
                    .with_gap(gap),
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
                        &format!(
                            "{}: {} {}",
                            tr("refresh_interval"),
                            app.full_refresh_every,
                            tr("pages_unit")
                        ),
                        Action::OpenSettingsRefresh,
                    );

                    if compact_landscape {
                        ui.hstack(
                            LayoutStyle::fill_width()
                                .with_align(Align::Center)
                                .with_gap(t.gap_sm),
                            |ui| {
                                ui.panel(LayoutStyle::fill_width(), BoxStyle::default(), |ui| {
                                    toggle_row(
                                        ui,
                                        &lbl_crop,
                                        None,
                                        app.prefs.crop_borders,
                                        Action::ToggleCropBorders,
                                    );
                                });
                                ui.panel(LayoutStyle::fill_width(), BoxStyle::default(), |ui| {
                                    toggle_row(
                                        ui,
                                        &lbl_night,
                                        None,
                                        app.prefs.night_mode,
                                        Action::ToggleDarkMode,
                                    );
                                });
                            },
                        );
                    } else {
                        let rows = [
                            SettingsRow::Toggle {
                                label: &lbl_crop,
                                description: None,
                                checked: app.prefs.crop_borders,
                                on_toggle: Action::ToggleCropBorders,
                            },
                            SettingsRow::Toggle {
                                label: &lbl_night,
                                description: None,
                                checked: app.prefs.night_mode,
                                on_toggle: Action::ToggleDarkMode,
                            },
                        ];
                        render_settings_sections(
                            ui,
                            &[SettingsSection {
                                title: None,
                                rows: &rows,
                            }],
                        );
                    }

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
                            .with_padding(Edges::all(if compact_landscape {
                                t.gap_sm
                            } else {
                                t.gap_md
                            }))
                            .with_gap(if compact_landscape { 4 } else { t.gap_sm }),
                        BoxStyle::bordered(Some(t.palette.pale), t.palette.line, t.rule_width),
                        |ui| {
                            if compact_landscape {
                                ui.text(
                                    &format!("{lbl_device} · {device_summary}"),
                                    TextStyle::new(t.caption_size, t.palette.ink)
                                        .with_bold(true)
                                        .with_max_lines(1),
                                );
                                ui.text(
                                    &format!("{stats_summary} · {font_summary}"),
                                    TextStyle::new(t.meta_size, t.palette.secondary)
                                        .with_max_lines(1),
                                );
                            } else {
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
                            }
                        },
                    );
                },
            );

            render_shell_bottom_nav(ui, &nav.tabs(), 3);
        });

        if let Some(sub) = app.settings_sub_panel {
            ui.modal_barrier(
                LayoutStyle::fill().with_justify(Justify::End),
                BoxStyle::default(),
                Some(Action::CloseSettingsSubPanel),
                |ui| match sub {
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
                },
            );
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
    let compact_landscape = !t.scribe && t.landscape;
    let row_h = if compact_landscape {
        t.touch
    } else {
        (t.row_height + 8).max(t.touch)
    };
    let row = ui.panel(
        LayoutStyle::fill_width()
            .with_height(Size::Fixed(row_h))
            .with_padding(Edges::vh(
                if compact_landscape { 4 } else { t.gap_sm },
                t.gap_md,
            )),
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
    render_sleep_cover(
        ui,
        SleepCoverModel {
            title: &title,
            subtitle: Some(&subtitle),
            cover,
        },
    );
}
