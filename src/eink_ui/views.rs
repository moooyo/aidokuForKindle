//! Monochrome E-ink screen renderers for `aidoku-eink` aligned with the Kindle
//! Suite Design System (`kindle-app-shell` frame pages + List Kit +
//! `kindle-reader-kit`), strictly localized via `crate::localization` (D1=C) and
//! responsive to Kindle Scribe (`930x1240`) and Kindle Paperwhite 6 (`636x848`).

use kindle_app_shell::{
    AppKind, ConfirmDialogModel, DetailBookmarkItem, DetailCatalogContent, ManagedListItem,
    QrActionButton, SearchBodyState, SearchPageModel, SearchResultItem, SettingRow, SettingsGroup,
    SettingsPageModel, SharedSettingsState, ShelfCardItem, ShelfMoreMenuModel, ShelfPageModel,
    ShellHeader, ShellNavTab, SleepCoverModel, SnippetJumpItem, TransferQueueItem, ValueKind,
    WorkDetailModel, build_shared_settings_groups, clamp_chip_label,
    detail_chapters_per_page as shell_detail_chapters_per_page,
    detail_episodes_per_page as shell_detail_episodes_per_page, render_confirm_dialog,
    render_cover_grid, render_managed_list, render_search_page, render_setting_rows,
    render_settings_page, render_shelf_page, render_shell_frame, render_sleep_cover,
    render_snippet_list, render_tap_zone_dialog, render_transfer_queue, render_work_detail_page,
    search_results_per_page, shelf_grid_dims, shelf_items_per_page,
};
use kindle_comic_kit::ReadingMode;
use kindle_eink_ui::{
    Align, BoxStyle, Edges, EpisodeCellModel, HeaderAction, HeaderPager, IconId, JumpPageEntry,
    Justify, LayoutStyle, NodeId, PopoverItem, Size, TextStyle, ThemeMetrics, Ui, action_button,
    empty_state, tab_strip_styled, touch_keyboard,
};
use kindle_hw::gestures::TapZonePreset;
use kindle_reader_kit::{
    PageScene, ReaderAction, ReaderContentStatus, ReaderRenderExtras, render_reader_view,
    render_reader_view_mapped,
};

use crate::domain::Chapter;
use crate::input::bundled_dictionary;
use crate::localization;
use crate::{tr, tr_ref};

use super::state::{Action, AidokuEinkApp, DetailFilter, Screen};

/// Compute `(sources_per_page, max_repo_rows)` from the active logical viewport
/// so managed source rows and repository rows never overflow `bottom_nav` on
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
    let reserved = u32::from(t.status_height)
        + u32::from(t.header_height)
        + u32::from(t.bottom_nav_height)
        + u32::from(t.touch)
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
    search_results_per_page(t, ime_open)
}

pub(crate) fn detail_chapters_per_page(t: &ThemeMetrics) -> usize {
    shell_detail_episodes_per_page(t)
}

pub(crate) fn history_rows_per_page(t: &ThemeMetrics) -> usize {
    if t.scribe {
        if t.landscape { 6 } else { 9 }
    } else if t.landscape {
        4
    } else {
        6
    }
}

pub(crate) fn downloads_rows_per_page(t: &ThemeMetrics) -> usize {
    if t.scribe {
        if t.landscape { 5 } else { 8 }
    } else if t.landscape {
        3
    } else {
        5
    }
}

/// Zero-allocation 5-tab bottom navigation (`书架 · 发现 · 图源 · 历史 · 设置`).
fn build_nav_tabs<'a>() -> [ShellNavTab<'a, Action>; 5] {
    let s = localization::shell_strings();
    [
        ShellNavTab {
            icon: IconId::Book,
            label: s.nav.shelf.as_str(),
            action: Action::Navigate(Screen::Library),
        },
        ShellNavTab {
            icon: IconId::Search,
            label: tr_ref("discover"),
            action: Action::Navigate(Screen::Browse),
        },
        ShellNavTab {
            icon: IconId::Source,
            label: tr_ref("source"),
            action: Action::Navigate(Screen::Sources),
        },
        ShellNavTab {
            icon: IconId::List,
            label: tr_ref("history"),
            action: Action::Navigate(Screen::History),
        },
        ShellNavTab {
            icon: IconId::Settings,
            label: s.nav.settings.as_str(),
            action: Action::Navigate(Screen::Settings),
        },
    ]
}

fn build_jump_labels(total_pages: usize) -> Vec<String> {
    (0..total_pages).map(|i| format!("{}", i + 1)).collect()
}

fn format_cache_bytes(bytes: u64) -> Option<String> {
    let kib = bytes / 1024;
    (kib > 0).then(|| {
        if kib >= 1024 {
            format!("{:.1} MB", (kib as f64) / 1024.0)
        } else {
            format!("{kib} KB")
        }
    })
}

fn tap_zone_label_for(preset: TapZonePreset, strings: &kindle_app_shell::ShellStrings) -> String {
    let tz = &strings.tap_zone;
    match preset {
        TapZonePreset::StandardThreeZone => tz.std_three.clone(),
        TapZonePreset::AsymmetricRightHanded => tz.right_asym.clone(),
        TapZonePreset::FullScreenAdvance => tz.full_next.clone(),
        TapZonePreset::LShaped => tz.l_shaped.clone(),
        TapZonePreset::SwipeOnly => tz.swipe_only.clone(),
    }
}

/// 1. Bookshelf screen (`KS1-P1-Shelf` 5x3 / `KPW6-P1-Shelf` 3x2, `AppKind::Comic`).
/// Tap cover -> open reader directly; long-press cover -> open manga detail (D3=A).
pub fn view_library(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let strings = localization::shell_strings();
    let nav_tabs = build_nav_tabs();
    let page_size = shelf_items_per_page(&t).max(1);
    let filtered = app.filtered_library_books();
    let total_pages = filtered.len().div_ceil(page_size).max(1);
    let current_page = app.library_page.min(total_pages.saturating_sub(1));
    let start = current_page * page_size;
    let slice = &filtered[start..(start + page_size).min(filtered.len())];

    let filters: Vec<(&str, Action)> = app
        .categories
        .iter()
        .enumerate()
        .map(|(idx, name)| {
            let label = match name.as_str() {
                "reading" | "planned" | "completed" => tr_ref(name.as_str()),
                other => other,
            };
            (label, Action::SelectCategory(idx))
        })
        .collect();

    let finished_lbl = tr_ref("finished_reading");
    let badge_labels: Vec<Option<String>> = slice
        .iter()
        .map(|book| {
            if book.unread > 0 {
                Some(localization::format(
                    "unread_count_fmt",
                    &[("count", book.unread.to_string())],
                ))
            } else {
                None
            }
        })
        .collect();
    let subs_with_prog: Vec<String> = slice
        .iter()
        .enumerate()
        .map(|(i, book)| {
            let status_txt = badge_labels[i]
                .as_deref()
                .unwrap_or(finished_lbl);
            if book.author.is_empty() {
                status_txt.to_owned()
            } else {
                format!("{} · {status_txt}", book.author)
            }
        })
        .collect();

    let cards: Vec<ShelfCardItem<'_, Action>> = slice
        .iter()
        .enumerate()
        .map(|(i, book)| {
            let (on_tap, on_long_press) = if app.prefs.tap_cover_open_reader {
                (
                    Action::OpenReader {
                        book_id: book.id.clone(),
                        chapter_id: None,
                        page: None,
                    },
                    Some(Action::OpenBookDetail(book.id.clone())),
                )
            } else {
                (
                    Action::OpenBookDetail(book.id.clone()),
                    Some(Action::OpenReader {
                        book_id: book.id.clone(),
                        chapter_id: None,
                        page: None,
                    }),
                )
            };
            ShelfCardItem {
                title: &book.title,
                subtitle_with_progress: Some(subs_with_prog[i].as_str()),
                subtitle_plain: (!book.author.is_empty()).then_some(book.author.as_str()),
                badge: badge_labels[i].as_deref(),
                cover: app.images.get_cached_cover(&book.id),
                on_tap,
                on_long_press,
            }
        })
        .collect();

    // Defer `⋯` menu & jump-list allocations off Frame #1 unless open.
    let manage_actions = if app.sort_popover_open {
        vec![
            PopoverItem::new(tr_ref("unread_only"), Action::ToggleUnreadFilter)
                .with_selected(app.filter_unread)
                .with_trailing_value(tr_ref(if app.filter_unread { "on" } else { "off" })),
            PopoverItem::new(tr_ref("downloaded_only"), Action::ToggleDownloadedFilter)
                .with_selected(app.filter_downloaded)
                .with_trailing_value(tr_ref(if app.filter_downloaded { "on" } else { "off" })),
            PopoverItem::new(tr_ref("import_local"), Action::ImportLocalDirectory),
            PopoverItem::new(tr_ref("downloads"), Action::Navigate(Screen::Downloads)),
            PopoverItem::new(tr_ref("sleep"), Action::EnterSleepCover),
        ]
    } else {
        Vec::new()
    };

    let more_menu = app.sort_popover_open.then(|| ShelfMoreMenuModel {
        active_sort: app.sort,
        on_select_sort: Action::SetLibrarySort,
        show_progress: app.shelf_show_progress,
        on_toggle_progress: Action::ToggleShelfShowProgress,
        show_badge: app.shelf_show_badge,
        on_toggle_badge: Action::ToggleShelfShowBadge,
        manage_actions: &manage_actions,
        on_dismiss: Action::ToggleSortPopover,
    });

    let jump_lbls = if app.shelf_jump_open {
        build_jump_labels(total_pages)
    } else {
        Vec::new()
    };
    let jump_entries: Vec<JumpPageEntry<'_, Action>> = jump_lbls
        .iter()
        .enumerate()
        .map(|(idx, lbl)| JumpPageEntry {
            page: idx + 1,
            range_label: lbl.as_str(),
            on_select: Action::SetLibraryPage(idx),
        })
        .collect();

    let model = ShelfPageModel {
        kind: AppKind::Comic,
        status: &app.status_snapshot,
        nav_tabs: &nav_tabs,
        on_open_search: Action::Navigate(Screen::Search),
        on_toggle_more_menu: Action::ToggleSortPopover,
        filters: &filters,
        active_filter: app.selected_category_idx,
        filter_overflow_open: app.shelf_filter_overflow_open,
        on_toggle_filter_overflow: Some(Action::ToggleShelfFilterOverflow),
        cards: &cards,
        show_progress: app.shelf_show_progress,
        show_badge: app.shelf_show_badge,
        current_page: current_page + 1,
        total_pages,
        on_prev_page: (current_page > 0).then_some(Action::LibraryPrevPage),
        on_next_page: (current_page + 1 < total_pages).then_some(Action::LibraryNextPage),
        jump_open: app.shelf_jump_open,
        on_toggle_jump: (total_pages > 1).then_some(Action::ToggleShelfJump),
        jump_entries: &jump_entries,
        jump_group_page: app.shelf_jump_group,
        on_jump_prev_group: (app.shelf_jump_group > 0)
            .then(|| Action::SetShelfJumpGroup(app.shelf_jump_group - 1)),
        on_jump_next_group: ((app.shelf_jump_group + 1) * 10 < total_pages)
            .then(|| Action::SetShelfJumpGroup(app.shelf_jump_group + 1)),
        on_empty_cta: Some(Action::Navigate(Screen::Browse)),
        more_menu,
        toast_msg: app.toast_message.as_deref(),
    };
    render_shelf_page(ui, &model, strings);
}

/// 2. Discover / Browse screen (`发现` nav tab 1): source discovery list or active
/// source comic catalog grid with B1 status bar, List Kit, and borderless pager.
pub fn view_browse(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let nav_tabs = build_nav_tabs();

    if let Some(ref source_id) = app.active_source_id {
        let source_name = app
            .sources
            .iter()
            .find(|s| &s.id == source_id)
            .map(|s| s.name.as_str())
            .unwrap_or(source_id.as_str());
        let (cols, _) = shelf_grid_dims(&t);
        let page_size = shelf_items_per_page(&t).max(1);
        let total_pages = app.browse_books.len().div_ceil(page_size).max(1);
        let current_page = app.browse_page.min(total_pages.saturating_sub(1));
        let start = current_page * page_size;
        let slice = &app.browse_books[start..(start + page_size).min(app.browse_books.len())];

        let mut browse_hdr = ShellHeader::simple(
            source_name,
            Some((IconId::Back, Action::BackFromSourceCatalog)),
            Some((IconId::Search, Action::Navigate(Screen::Search))),
        );
        if !slice.is_empty() && total_pages > 1 {
            browse_hdr = browse_hdr.with_pager(HeaderPager {
                current_page: current_page + 1,
                total_pages,
                jump_open: false,
                on_prev: (current_page > 0).then_some(Action::BrowsePrevPage),
                on_open_jump: None,
                on_next: (current_page + 1 < total_pages).then_some(Action::BrowseNextPage),
            });
        }

        render_shell_frame(
            ui,
            Some(&app.status_snapshot),
            Some(browse_hdr),
            Some((&nav_tabs, 1)),
            app.toast_message.as_deref(),
            |ui| {
                if !app.active_source_filters.is_empty() {
                    let max_chips = if t.scribe || t.landscape { 5 } else { 3 };
                    let max_chars = if t.scribe || t.landscape { 10 } else { 7 };
                    let labels: Vec<String> = app
                        .active_source_filters
                        .iter()
                        .take(max_chips)
                        .map(|f| clamp_chip_label(&f.title, max_chars))
                        .collect();
                    let tabs: Vec<(&str, Action)> = labels
                        .iter()
                        .enumerate()
                        .map(|(idx, lbl)| (lbl.as_str(), Action::SelectSourceFilter(idx)))
                        .collect();
                    tab_strip_styled(
                        ui,
                        &tabs,
                        app.selected_filter_idx.unwrap_or(usize::MAX),
                        true,
                        None,
                    );
                }

                let in_lib_lbl = tr_ref("in_library");
                ui.vstack(
                    LayoutStyle::fill().with_padding(Edges::vh(t.gap_md, t.margin)),
                    |ui| {
                        if slice.is_empty() {
                            let empty_t = if app.browse_loading {
                                tr_ref("loading")
                            } else {
                                tr_ref("empty_catalog")
                            };
                            empty_state(
                                ui,
                                IconId::Grid,
                                empty_t,
                                Some(tr_ref("offline_help")),
                                Some((tr_ref("source_list"), Action::BackFromSourceCatalog)),
                            );
                        } else {
                            let cards: Vec<ShelfCardItem<'_, Action>> = slice
                                .iter()
                                .map(|book| {
                                    let (on_tap, on_long_press) =
                                        if app.prefs.tap_cover_open_reader {
                                            (
                                                Action::OpenReader {
                                                    book_id: book.id.clone(),
                                                    chapter_id: None,
                                                    page: None,
                                                },
                                                Some(Action::OpenBookDetail(book.id.clone())),
                                            )
                                        } else {
                                            (
                                                Action::OpenBookDetail(book.id.clone()),
                                                Some(Action::OpenReader {
                                                    book_id: book.id.clone(),
                                                    chapter_id: None,
                                                    page: None,
                                                }),
                                            )
                                        };
                                    ShelfCardItem {
                                        title: &book.title,
                                        subtitle_with_progress: (!book.author.is_empty())
                                            .then_some(book.author.as_str()),
                                        subtitle_plain: (!book.author.is_empty())
                                            .then_some(book.author.as_str()),
                                        badge: book.in_library.then_some(in_lib_lbl),
                                        cover: app.images.get_cached_cover(&book.id),
                                        on_tap,
                                        on_long_press,
                                    }
                                })
                                .collect();
                            render_cover_grid(ui, cols, &cards, true, true);
                        }
                    },
                );
            },
        );
        return;
    }

    // Source discovery list: tap any source to browse its catalog.
    let (per_page, _) = browse_sources_per_page(&t, false);
    let total_pages = app.sources.len().div_ceil(per_page.max(1)).max(1);
    let current_page = app.sources_page.min(total_pages.saturating_sub(1));
    let start = current_page * per_page;
    let source_slice = &app.sources[start..(start + per_page).min(app.sources.len())];

    let mut discover_hdr = ShellHeader::simple(
        tr_ref("discover"),
        None,
        Some((IconId::Search, Action::Navigate(Screen::Search))),
    );
    if !source_slice.is_empty() && total_pages > 1 {
        discover_hdr = discover_hdr.with_pager(HeaderPager {
            current_page: current_page + 1,
            total_pages,
            jump_open: false,
            on_prev: (current_page > 0).then_some(Action::SourcesPrevPage),
            on_open_jump: None,
            on_next: (current_page + 1 < total_pages).then_some(Action::SourcesNextPage),
        });
    }

    render_shell_frame(
        ui,
        Some(&app.status_snapshot),
        Some(discover_hdr),
        Some((&nav_tabs, 1)),
        app.toast_message.as_deref(),
        |ui| {
            ui.vstack(
                LayoutStyle::fill().with_padding(Edges::vh(t.gap_md, t.margin)),
                |ui| {
                    if app.sources.is_empty() {
                        empty_state(
                            ui,
                            IconId::Source,
                            tr_ref("empty_catalog"),
                            Some(tr_ref("empty_library_help")),
                            Some((tr_ref("source_management"), Action::Navigate(Screen::Sources))),
                        );
                    } else {
                        let enabled_lbl = tr_ref("setting_enabled");
                        let disabled_lbl = tr_ref("offline");
                        let metas: Vec<String> = source_slice
                            .iter()
                            .map(|src| format!("{} · v{}", src.kind.to_uppercase(), src.version))
                            .collect();
                        let snippets: Vec<SnippetJumpItem<'_, Action>> = source_slice
                            .iter()
                            .enumerate()
                            .map(|(i, src)| SnippetJumpItem {
                                heading: &src.name,
                                meta: Some(if src.enabled { enabled_lbl } else { disabled_lbl }),
                                excerpt: metas[i].as_str(),
                                on_tap: Action::OpenSourceCatalog(src.id.clone()),
                            })
                            .collect();
                        render_snippet_list(ui, &snippets);
                    }
                },
            );
        },
    );
}

/// 3. Sources management screen (`图源` nav tab 2): `render_managed_list` toggleable
/// installed sources + optional third-party repository list + borderless pager.
pub fn view_sources(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let nav_tabs = build_nav_tabs();
    let (per_page, max_repo_rows) = browse_sources_per_page(&t, app.repository.is_some());
    let total_pages = app.sources.len().div_ceil(per_page.max(1)).max(1);
    let current_page = app.sources_page.min(total_pages.saturating_sub(1));
    let start = current_page * per_page;
    let source_slice = &app.sources[start..(start + per_page).min(app.sources.len())];

    let mut src_hdr = ShellHeader::simple(
        tr_ref("source_management"),
        None,
        Some((IconId::Search, Action::Navigate(Screen::Search))),
    );
    if total_pages > 1 {
        src_hdr = src_hdr.with_pager(HeaderPager {
            current_page: current_page + 1,
            total_pages,
            jump_open: false,
            on_prev: (current_page > 0).then_some(Action::SourcesPrevPage),
            on_open_jump: None,
            on_next: (current_page + 1 < total_pages).then_some(Action::SourcesNextPage),
        });
    }

    render_shell_frame(
        ui,
        Some(&app.status_snapshot),
        Some(src_hdr),
        Some((&nav_tabs, 2)),
        app.toast_message.as_deref(),
        |ui| {
            ui.vstack(
                LayoutStyle::fill()
                    .with_padding(Edges::vh(t.gap_md, t.margin))
                    .with_gap(t.gap_sm),
                |ui| {
                    if app.sources.is_empty() && app.repository.is_none() {
                        empty_state(
                            ui,
                            IconId::Source,
                            tr_ref("source_lists_empty"),
                            Some(tr_ref("source_help")),
                            Some((tr_ref("settings"), Action::Navigate(Screen::Settings))),
                        );
                    } else {
                        let subtitles: Vec<String> = source_slice
                            .iter()
                            .map(|src| format!("{} · v{}", src.kind.to_uppercase(), src.version))
                            .collect();
                        let managed_items: Vec<ManagedListItem<'_, Action>> = source_slice
                            .iter()
                            .enumerate()
                            .map(|(i, src)| ManagedListItem {
                                title: &src.name,
                                subtitle: Some(subtitles[i].as_str()),
                                enabled: src.enabled,
                                on_toggle: Action::ToggleSourceEnabled(src.id.clone()),
                            })
                            .collect();
                        render_managed_list(ui, &managed_items);

                        if let Some(ref repo) = app.repository
                            && max_repo_rows > 0
                        {
                            let row_h = (t.row_height + 8).max(t.touch);
                            let repo_header = localization::format(
                                "repo_header_fmt",
                                &[
                                    ("name", repo.name.clone()),
                                    ("count", repo.sources.len().to_string()),
                                ],
                            );
                            ui.text(
                                &repo_header,
                                TextStyle::new(t.caption_size, t.palette.secondary)
                                    .with_bold(true)
                                    .with_max_lines(1),
                            );
                            let lbl_installed = tr_ref("installed");
                            let lbl_update = tr_ref("update");
                            let lbl_install = tr_ref("install");
                            for rsrc in repo.sources.iter().take(max_repo_rows) {
                                let installed_ver = app
                                    .sources
                                    .iter()
                                    .find(|s| s.id == rsrc.id)
                                    .map(|s| s.version);
                                let btn_lbl = match installed_ver {
                                    Some(v) if v >= rsrc.version => lbl_installed,
                                    Some(_) => lbl_update,
                                    None => lbl_install,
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
        },
    );
}

/// 4. Search screen (`KS1-I1-Search` / `KPW6-I1-Search`).
pub fn view_search(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let strings = localization::shell_strings();
    let keyboard_open = app.ime.is_open();
    let per_page = search_results_per_page(&t, keyboard_open).max(1);
    let query_empty = app.search_input.text().trim().is_empty();
    let total_pages = app.search_results.len().div_ceil(per_page).max(1);
    let current_page = app.search_page.min(total_pages.saturating_sub(1));
    let start = current_page * per_page;
    let slice = &app.search_results[start..(start + per_page).min(app.search_results.len())];

    let recent_tags: Vec<(&str, Action)> = app
        .recent_queries
        .iter()
        .take(6)
        .map(|q| (q.as_str(), Action::ApplyRecentQuery(q.clone())))
        .collect();
    let hot_tags: Vec<(&str, Action)> = app
        .library_books
        .iter()
        .take(6)
        .map(|b| (b.title.as_str(), Action::ApplyRecentQuery(b.title.clone())))
        .collect();

    let chapter_metas: Vec<String> = slice
        .iter()
        .map(|b| {
            localization::format(
                "chapters_count_fmt",
                &[("count", b.chapter_count.to_string())],
            )
        })
        .collect();
    let items: Vec<SearchResultItem<'_, Action>> = slice
        .iter()
        .enumerate()
        .map(|(i, book)| {
            let src_name = app
                .sources
                .iter()
                .find(|s| s.id == book.source_id)
                .map(|s| s.name.as_str());
            SearchResultItem {
                title: &book.title,
                author: if book.author.is_empty() {
                    "-"
                } else {
                    book.author.as_str()
                },
                latest_chapter: Some(chapter_metas[i].as_str()),
                source_meta: src_name,
                cover: app.images.get_cached_cover(&book.id),
                on_tap: Action::OpenBookDetail(book.id.clone()),
            }
        })
        .collect();

    let jump_lbls = if app.search_jump_open {
        build_jump_labels(total_pages)
    } else {
        Vec::new()
    };
    let jump_entries: Vec<JumpPageEntry<'_, Action>> = jump_lbls
        .iter()
        .enumerate()
        .map(|(idx, lbl)| JumpPageEntry {
            page: idx + 1,
            range_label: lbl.as_str(),
            on_select: Action::SetSearchPage(idx),
        })
        .collect();

    let body = if app.search_loading && app.search_results.is_empty() {
        SearchBodyState::Searching {
            detail: None,
            on_cancel: Some(Action::ClearSearchInput),
        }
    } else if query_empty && app.search_results.is_empty() {
        SearchBodyState::Idle {
            recent: &recent_tags,
            on_clear_recent: (!recent_tags.is_empty()).then_some(Action::ClearRecentQueries),
            hot: &hot_tags,
        }
    } else if app.search_results.is_empty() {
        SearchBodyState::Empty {
            query: app.search_input.text(),
        }
    } else {
        SearchBodyState::Results {
            summary: None,
            items: &items,
            current_page: current_page + 1,
            total_pages,
            on_prev_page: (current_page > 0).then_some(Action::SearchPrevPage),
            on_next_page: (current_page + 1 < total_pages).then_some(Action::SearchNextPage),
            jump_open: app.search_jump_open,
            on_toggle_jump: (total_pages > 1).then_some(Action::ToggleSearchJump),
            jump_entries: &jump_entries,
            jump_group_page: app.search_jump_group,
            on_jump_prev_group: (app.search_jump_group > 0)
                .then(|| Action::SetSearchJumpGroup(app.search_jump_group - 1)),
            on_jump_next_group: ((app.search_jump_group + 1) * 10 < total_pages)
                .then(|| Action::SetSearchJumpGroup(app.search_jump_group + 1)),
        }
    };

    let comp = (keyboard_open && !app.ime.input.composition.is_empty())
        .then_some(app.ime.input.composition.as_str());
    let model = SearchPageModel {
        status: &app.status_snapshot,
        on_back: Action::NavigateBack,
        input: &app.search_input,
        composition: comp,
        on_focus_input: Action::FocusSearchInput,
        on_clear_input: Action::ClearSearchInput,
        keyboard_open,
        body,
        toast_msg: app.toast_message.as_deref(),
    };
    let action_lbl = tr_ref("suite.kb.action_search");
    render_search_page(ui, &model, strings, |ui| {
        touch_keyboard(
            ui,
            &app.ime,
            bundled_dictionary(),
            &strings.ui.keyboard,
            action_lbl,
            Action::SearchKeyboard,
        );
    });
}

/// 5. Manga Detail screen (`KS1-I4-ComicDetail` / `KPW6-I4-ComicDetail`, `AppKind::Comic`).
pub fn view_detail(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let strings = localization::shell_strings();

    let Some(ref book) = app.detail_book else {
        render_shell_frame(
            ui,
            Some(&app.status_snapshot),
            Some(ShellHeader::simple(
                &strings.detail.comic_title,
                Some((IconId::Back, Action::NavigateBack)),
                None,
            )),
            None,
            app.toast_message.as_deref(),
            |ui| {
                empty_state(
                    ui,
                    IconId::Book,
                    tr_ref("chapters_empty"),
                    None,
                    Some((tr_ref("return_library"), Action::Navigate(Screen::Library))),
                );
            },
        );
        return;
    };

    let is_bookmarks = app.detail_filter == DetailFilter::Bookmarks;
    let per_page = if is_bookmarks {
        shell_detail_chapters_per_page(&t)
    } else {
        shell_detail_episodes_per_page(&t)
    }
    .max(1);
    let total_ch = app.detail_chapters.len();
    let read_ch = app.detail_chapters.iter().filter(|c| c.read).count();
    let pct = if total_ch > 0 {
        ((read_ch * 100) / total_ch).min(100)
    } else {
        0
    };
    let pct_str = format!("{pct}%");
    // Only accept `current_ch_id` if it actually exists in `app.detail_chapters`,
    // falling back cleanly to the first unread chapter so `pos_label` and
    // `is_current` highlighting stay 100% in sync (`I4-ComicDetail`).
    let current_ch_id: Option<&str> = app
        .detail_current_chapter_id
        .as_deref()
        .filter(|cid| app.detail_chapters.iter().any(|c| c.id == *cid))
        .or_else(|| {
            app.reader
                .as_ref()
                .filter(|s| s.book.id == book.id)
                .and_then(|s| s.chapters.get(s.chapter_idx))
                .map(|c| c.id.as_str())
                .filter(|cid| app.detail_chapters.iter().any(|c| c.id == *cid))
        })
        .or_else(|| {
            if read_ch > 0 {
                app.detail_chapters
                    .iter()
                    .find(|c| !c.read)
                    .or_else(|| app.detail_chapters.last())
                    .map(|c| c.id.as_str())
            } else {
                None
            }
        });
    let primary_label = if read_ch > 0 || current_ch_id.is_some() {
        strings.detail.continue_reading.as_str()
    } else {
        strings.detail.start_reading.as_str()
    };
    let pos_label = current_ch_id
        .and_then(|cid| app.detail_chapters.iter().find(|c| c.id == cid))
        .or_else(|| {
            app.detail_chapters
                .iter()
                .find(|c| !c.read)
                .or_else(|| app.detail_chapters.last())
        })
        .map(|c| {
            localization::format(
                "detail_reading_pos_fmt",
                &[("chapter", c.title.clone())],
            )
        });

    let status_val = if book.status.is_empty() {
        tr("ongoing")
    } else {
        book.status.clone()
    };
    let ch_count_val = localization::format(
        "chapters_count_fmt",
        &[("count", total_ch.to_string())],
    );
    let source_val = app
        .sources
        .iter()
        .find(|s| s.id == book.source_id)
        .map(|s| s.name.as_str())
        .unwrap_or(book.source_id.as_str());
    let meta_rows = [
        (tr_ref("status"), status_val.as_str()),
        (tr_ref("chapters"), ch_count_val.as_str()),
        (tr_ref("source"), source_val),
    ];

    let filters = [
        (
            strings.detail.filter_all.as_str(),
            Action::SetDetailFilter(DetailFilter::All),
        ),
        (
            strings.detail.filter_unread.as_str(),
            Action::SetDetailFilter(DetailFilter::Unread),
        ),
        (
            strings.detail.filter_downloaded.as_str(),
            Action::SetDetailFilter(DetailFilter::Cached),
        ),
        (
            strings.detail.filter_bookmarks.as_str(),
            Action::SetDetailFilter(DetailFilter::Bookmarks),
        ),
    ];
    let active_filter = match app.detail_filter {
        DetailFilter::All => 0,
        DetailFilter::Unread => 1,
        DetailFilter::Cached => 2,
        DetailFilter::Bookmarks => 3,
    };

    let mut filtered_chapters: Vec<(usize, &Chapter)> = app
        .detail_chapters
        .iter()
        .enumerate()
        .filter(|(_, ch)| match app.detail_filter {
            DetailFilter::All | DetailFilter::Bookmarks => true,
            DetailFilter::Unread => !ch.read,
            DetailFilter::Cached => ch.downloaded,
        })
        .collect();
    if !app.detail_sort_asc {
        filtered_chapters.reverse();
    }

    let total_items = if is_bookmarks {
        app.detail_bookmarks.len()
    } else {
        filtered_chapters.len()
    };
    let total_pages = total_items.div_ceil(per_page).max(1);
    let current_page = app.detail_chapter_page.min(total_pages.saturating_sub(1));
    let start = current_page * per_page;
    let end = (start + per_page).min(total_items);

    let ep_labels: Vec<String> = if is_bookmarks {
        Vec::new()
    } else {
        filtered_chapters[start..end]
            .iter()
            .map(|(orig_idx, ch)| {
                let num = if ch.number >= 1.0 {
                    ch.number.round() as usize
                } else {
                    orig_idx + 1
                };
                strings.ui.list.episode_num(num)
            })
            .collect()
    };
    let ep_cells: Vec<EpisodeCellModel<'_, Action>> = if is_bookmarks {
        Vec::new()
    } else {
        filtered_chapters[start..end]
            .iter()
            .enumerate()
            .map(|(i, (_, ch))| {
                let has_bm = app
                    .detail_bookmarks
                    .iter()
                    .any(|bm| bm.chapter_id == ch.id);
                EpisodeCellModel {
                    label: ep_labels[i].as_str(),
                    is_current: current_ch_id == Some(ch.id.as_str()),
                    is_read: ch.read,
                    is_locked: false,
                    has_bookmark: has_bm,
                    is_downloaded: ch.downloaded,
                    download_progress: None,
                    batch_selected: false,
                    enabled: true,
                    on_tap: Some(Action::OpenReader {
                        book_id: book.id.clone(),
                        chapter_id: Some(ch.id.clone()),
                        page: Some(0),
                    }),
                }
            })
            .collect()
    };

    let bm_rows_data: Vec<(&str, String)> = if is_bookmarks {
        app.detail_bookmarks[start..end]
            .iter()
            .map(|bm| {
                let ch = app.detail_chapters.iter().find(|c| c.id == bm.chapter_id);
                let ch_title = ch
                    .map(|c| c.title.as_str())
                    .unwrap_or(bm.chapter_id.as_str());
                let display_page = match ch {
                    Some(c) if c.page_count > 0 => (bm.page + 1).min(c.page_count),
                    _ => bm.page + 1,
                };
                let page_meta = localization::format(
                    "suite.list.jump_page_fmt",
                    &[("page", display_page.to_string())],
                );
                (ch_title, page_meta)
            })
            .collect()
    } else {
        Vec::new()
    };
    let bm_rows: Vec<DetailBookmarkItem<'_, Action>> = if is_bookmarks {
        app.detail_bookmarks[start..end]
            .iter()
            .enumerate()
            .map(|(i, bm)| DetailBookmarkItem {
                excerpt: bm_rows_data[i].0,
                location_meta: bm_rows_data[i].1.as_str(),
                deleted: false,
                on_jump: Some(Action::OpenReader {
                    book_id: book.id.clone(),
                    chapter_id: Some(bm.chapter_id.clone()),
                    page: Some(bm.page as usize),
                }),
                on_delete: Some(Action::DeleteDetailBookmark {
                    book_id: bm.book_id.clone(),
                    chapter_id: bm.chapter_id.clone(),
                    page: bm.page,
                }),
                on_restore: None,
            })
            .collect()
    } else {
        Vec::new()
    };

    let catalog = if is_bookmarks {
        DetailCatalogContent::Bookmarks(&bm_rows)
    } else {
        DetailCatalogContent::Episodes(&ep_cells)
    };

    let jump_lbls = if app.detail_jump_open {
        build_jump_labels(total_pages)
    } else {
        Vec::new()
    };
    let jump_entries: Vec<JumpPageEntry<'_, Action>> = jump_lbls
        .iter()
        .enumerate()
        .map(|(idx, lbl)| JumpPageEntry {
            page: idx + 1,
            range_label: lbl.as_str(),
            on_select: Action::SetDetailPage(idx),
        })
        .collect();

    let intro = if book.description.trim().is_empty() {
        tr_ref("no_description")
    } else {
        book.description.as_str()
    };

    let model = WorkDetailModel {
        kind: AppKind::Comic,
        status: &app.status_snapshot,
        on_back: Action::NavigateBack,
        on_open_more: None,
        more_open: false,
        cover: app.images.get_cached_cover(&book.id),
        title: &book.title,
        author: if book.author.is_empty() {
            "-"
        } else {
            book.author.as_str()
        },
        position_label: pos_label.as_deref(),
        position_pct: Some(pct_str.as_str()),
        position_progress: Some(pct as u8),
        primary_label,
        on_primary: Action::OpenReader {
            book_id: book.id.clone(),
            chapter_id: None,
            page: None,
        },
        in_shelf: book.in_library,
        on_toggle_shelf: Action::ToggleLibrary(book.id.clone()),
        on_enter_cache: Some(Action::DownloadBookChapters(book.id.clone())),
        synopsis_preview: intro,
        on_open_synopsis: Action::ToggleDetailSynopsisModal,
        synopsis_modal_text: app.detail_synopsis_open.then_some(intro),
        on_close_synopsis: Some(Action::ToggleDetailSynopsisModal),
        meta_rows: &meta_rows,
        filters: &filters,
        active_filter,
        sort: (!is_bookmarks).then_some((app.detail_sort_asc, Action::ToggleDetailSort)),
        batch_bar: None,
        catalog,
        current_page: current_page + 1,
        total_pages,
        on_prev_page: (current_page > 0).then_some(Action::DetailPrevChapterPage),
        on_next_page: (current_page + 1 < total_pages).then_some(Action::DetailNextChapterPage),
        jump_open: app.detail_jump_open,
        on_toggle_jump: (total_pages > 1).then_some(Action::ToggleDetailJump),
        jump_entries: &jump_entries,
        jump_group_page: app.detail_jump_group,
        on_jump_prev_group: (app.detail_jump_group > 0)
            .then(|| Action::SetDetailJumpGroup(app.detail_jump_group - 1)),
        on_jump_next_group: ((app.detail_jump_group + 1) * 10 < total_pages)
            .then(|| Action::SetDetailJumpGroup(app.detail_jump_group + 1)),
        toast_msg: app.toast_message.as_deref(),
    };
    render_work_detail_page(ui, &model, strings);
}

/// Direct `kindle-reader-kit::render_reader_view` bridge rendering the active
/// `AidokuEinkApp` comic session into a `Ui<'_, ReaderAction>`.
pub fn render_unified_comic_reader(
    app: &AidokuEinkApp,
    ui: &mut Ui<'_, ReaderAction>,
) -> Option<NodeId> {
    let session = app.reader.as_ref()?;
    let scene = session.scene.as_ref()?;
    let extras = ReaderRenderExtras {
        status: &app.status_snapshot,
        author: (!session.book.author.is_empty()).then_some(session.book.author.as_str()),
        discovered_fonts: &[],
        toast_msg: app.toast_message.as_deref(),
        content_status: ReaderContentStatus::Ready,
        search_highlight: None,
    };
    Some(render_reader_view(
        ui,
        &session.unified,
        scene,
        &session.toc,
        &extras,
        localization::reader_strings(),
    ))
}

/// 6. Unified ZStack Comic Reader powered by `kindle_reader_kit::render_reader_view_mapped`
/// (`PageScene::FullBleedRaster`, `ControlProfile::Comic`, 3-tab bottom bar
/// `目录 · 显示 · 漫画`, comic chapter strip with jump->return, and 2x-physical
/// `ImageLightboxState`).
pub fn view_reader(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let Some(ref session) = app.reader else {
        empty_state(
            ui,
            IconId::Book,
            tr_ref("chapters_empty"),
            None,
            Some((tr_ref("return_library"), Action::Navigate(Screen::Library))),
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
        empty_state(
            ui,
            IconId::Book,
            tr_ref("chapters_empty"),
            None,
            Some((tr_ref("return_library"), Action::Navigate(Screen::Library))),
        );
        return;
    };

    let extras = ReaderRenderExtras {
        status: &app.status_snapshot,
        author: (!session.book.author.is_empty()).then_some(session.book.author.as_str()),
        discovered_fonts: &[],
        toast_msg: app.toast_message.as_deref(),
        content_status: ReaderContentStatus::Ready,
        search_highlight: None,
    };
    render_reader_view_mapped(
        ui,
        &session.unified,
        scene,
        &session.toc,
        &extras,
        localization::reader_strings(),
        Action::Reader,
    );
}

/// 7. History screen (`历史` nav tab 3): `render_snippet_list` timeline + borderless pager.
pub fn view_history(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let nav_tabs = build_nav_tabs();
    let per_page = history_rows_per_page(&t).max(1);
    let total_pages = app.history_entries.len().div_ceil(per_page).max(1);
    let current_page = app.history_page.min(total_pages.saturating_sub(1));
    let start = current_page * per_page;
    let slice = &app.history_entries[start..(start + per_page).min(app.history_entries.len())];

    let right = if app.history_entries.is_empty() {
        Vec::new()
    } else {
        vec![HeaderAction::Icon {
            icon: IconId::Trash,
            active: false,
            inverted: false,
            action: Action::ClearHistory,
        }]
    };

    render_shell_frame(
        ui,
        Some(&app.status_snapshot),
        Some(ShellHeader {
            title: tr_ref("reading_history"),
            left: None,
            pager: (!slice.is_empty() && total_pages > 1).then(|| HeaderPager {
                current_page: current_page + 1,
                total_pages,
                jump_open: false,
                on_prev: (current_page > 0).then_some(Action::HistoryPrevPage),
                on_open_jump: None,
                on_next: (current_page + 1 < total_pages).then_some(Action::HistoryNextPage),
            }),
            right,
        }),
        Some((&nav_tabs, 3)),
        app.toast_message.as_deref(),
        |ui| {
            ui.vstack(
                LayoutStyle::fill().with_padding(Edges::vh(t.gap_md, t.margin)),
                |ui| {
                    if slice.is_empty() {
                        empty_state(
                            ui,
                            IconId::List,
                            tr_ref("empty_history"),
                            None,
                            Some((tr_ref("return_library"), Action::Navigate(Screen::Library))),
                        );
                    } else {
                        let page_labels: Vec<String> = slice
                            .iter()
                            .map(|(prog, _, _)| {
                                let total = prog.total.max(1);
                                let page = (prog.page + 1).clamp(1, total);
                                localization::format(
                                    "page_progress_fmt",
                                    &[
                                        ("page", page.to_string()),
                                        ("total", total.to_string()),
                                    ],
                                )
                            })
                            .collect();
                        let snippets: Vec<SnippetJumpItem<'_, Action>> = slice
                            .iter()
                            .enumerate()
                            .map(|(i, (prog, book_opt, ch_opt))| {
                                let title = book_opt
                                    .as_ref()
                                    .map(|b| b.title.as_str())
                                    .unwrap_or(prog.book_id.as_str());
                                let ch_title = ch_opt
                                    .as_ref()
                                    .map(|c| c.title.as_str())
                                    .unwrap_or("-");
                                SnippetJumpItem {
                                    heading: title,
                                    meta: Some(page_labels[i].as_str()),
                                    excerpt: ch_title,
                                    on_tap: Action::ResumeHistory {
                                        book_id: prog.book_id.clone(),
                                        chapter_id: prog.chapter_id.clone(),
                                        page: prog.page as usize,
                                    },
                                }
                            })
                            .collect();
                        render_snippet_list(ui, &snippets);
                    }
                },
            );
        },
    );
}

/// 8. Downloads queue screen (`render_transfer_queue` + B1 status bar + head-row pager).
pub fn view_downloads(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let per_page = downloads_rows_per_page(&t).max(1);
    let total_pages = app.downloads.len().div_ceil(per_page).max(1);
    let current_page = app.downloads_page.min(total_pages.saturating_sub(1));
    let start = current_page * per_page;
    let slice = &app.downloads[start..(start + per_page).min(app.downloads.len())];

    let mut dl_hdr = ShellHeader::simple(
        tr_ref("downloads"),
        Some((IconId::Back, Action::NavigateBack)),
        None,
    );
    if !slice.is_empty() && total_pages > 1 {
        dl_hdr = dl_hdr.with_pager(HeaderPager {
            current_page: current_page + 1,
            total_pages,
            jump_open: false,
            on_prev: (current_page > 0).then_some(Action::DownloadsPrevPage),
            on_open_jump: None,
            on_next: (current_page + 1 < total_pages).then_some(Action::DownloadsNextPage),
        });
    }

    render_shell_frame(
        ui,
        Some(&app.status_snapshot),
        Some(dl_hdr),
        None,
        app.toast_message.as_deref(),
        |ui| {
            ui.vstack(LayoutStyle::fill(), |ui| {
                if slice.is_empty() {
                    empty_state(
                        ui,
                        IconId::Download,
                        tr_ref("no_downloads"),
                        None,
                        Some((tr_ref("return_library"), Action::Navigate(Screen::Library))),
                    );
                } else {
                    let lbl_pause = tr_ref("pause_download");
                    let lbl_resume = tr_ref("resume_download");
                    let details: Vec<String> = slice
                        .iter()
                        .map(|job| {
                            let prog = localization::format(
                                "page_progress_fmt",
                                &[
                                    ("page", job.completed.to_string()),
                                    ("total", job.total.max(1).to_string()),
                                ],
                            );
                            format!("{} · {prog}", job.state)
                        })
                        .collect();
                    let items: Vec<TransferQueueItem<'_, Action>> = slice
                        .iter()
                        .enumerate()
                        .map(|(i, job)| {
                            let pct = ((u64::from(job.completed) * 100)
                                / u64::from(job.total.max(1)))
                            .min(100) as u8;
                            TransferQueueItem {
                                title: &job.chapter_id,
                                detail: details[i].as_str(),
                                progress_pct: Some(pct),
                                primary_btn: Some(QrActionButton {
                                    label: if job.state == "paused" {
                                        lbl_resume
                                    } else {
                                        lbl_pause
                                    },
                                    icon: None,
                                    primary: false,
                                    enabled: true,
                                    action: Some(Action::ToggleDownloadPause(
                                        job.chapter_id.clone(),
                                    )),
                                }),
                                trailing_icon: Some((
                                    IconId::Trash,
                                    Action::DeleteDownload(job.chapter_id.clone()),
                                )),
                            }
                        })
                        .collect();
                    render_transfer_queue(ui, &items);
                }
            });
        },
    );
}

/// 9. Reading Progress Tracking sub-page mounted under Settings -> `图源` (D2=C).
pub fn view_tracking(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    render_shell_frame(
        ui,
        Some(&app.status_snapshot),
        Some(ShellHeader::simple(
            tr_ref("tracking_title"),
            Some((IconId::Back, Action::NavigateBack)),
            None,
        )),
        None,
        app.toast_message.as_deref(),
        |ui| {
            let rows = [
                SettingRow::Switch {
                    title: tr_ref("auto_sync_chapter"),
                    sub: Some(tr_ref("tracking_sub")),
                    on: app.prefs.tracking_auto_sync,
                    disabled: false,
                    on_toggle: Action::ToggleTrackingAutoSync,
                },
                SettingRow::Switch {
                    title: tr_ref("queue_offline_tracking"),
                    sub: None,
                    on: app.prefs.tracking_queue_offline,
                    disabled: false,
                    on_toggle: Action::ToggleTrackingQueueOffline,
                },
            ];
            ui.vstack(
                LayoutStyle::fill()
                    .with_padding(Edges::vh(t.gap_md, t.margin))
                    .with_gap(t.gap_md),
                |ui| {
                    render_setting_rows(ui, &rows, 0);
                    ui.panel(
                        LayoutStyle::fill_width()
                            .with_padding(Edges::all(t.gap_md))
                            .with_gap(t.gap_sm),
                        BoxStyle::bordered(
                            Some(t.palette.paper),
                            t.palette.weak_line,
                            t.rule_width,
                        ),
                        |ui| {
                            ui.text(
                                tr_ref("no_tracking"),
                                TextStyle::new(t.body_size, t.palette.ink).with_bold(true),
                            );
                            ui.text_with_layout(
                                tr_ref("tracking_help"),
                                TextStyle::new(t.caption_size, t.palette.secondary),
                                LayoutStyle::fill_width(),
                            );
                        },
                    );
                },
            );
        },
    );
}

/// 10. Canonical Settings screen (`KS1-P2-Settings` two panes / `KPW6-P2-Settings`
/// two levels, `AppKind::Comic`, nav tab 4).
pub fn view_settings(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let t = *ui.theme();
    let strings = localization::shell_strings();
    let nav_tabs = build_nav_tabs();

    // App Group #0: `图源` (Tracking per D2=C, Repositories, Download Queue).
    let q = app.download_queue_status();
    let tracking_val = if app.prefs.tracking_auto_sync {
        tr("on")
    } else {
        tr("off")
    };
    let sources_val = localization::format(
        "sources_installed_fmt",
        &[("count", app.sources.len().to_string())],
    );
    let downloads_val = localization::format(
        "downloads_summary_fmt",
        &[
            ("active", q.active.to_string()),
            ("queued", q.queued.to_string()),
            ("completed", q.completed.to_string()),
        ],
    );
    let source_rows = vec![
        SettingRow::Value {
            title: tr_ref("tracking_title"),
            sub: Some(tr_ref("tracking_sub")),
            value: tracking_val,
            kind: ValueKind::Open(Action::Navigate(Screen::Tracking)),
        },
        SettingRow::Value {
            title: tr_ref("repo_manage"),
            sub: Some(tr_ref("repo_manage_sub")),
            value: sources_val,
            kind: ValueKind::Open(Action::Navigate(Screen::Sources)),
        },
        SettingRow::Value {
            title: tr_ref("download_queue"),
            sub: None,
            value: downloads_val,
            kind: ValueKind::Open(Action::Navigate(Screen::Downloads)),
        },
    ];

    let cache_label_owned = format_cache_bytes(app.cache_unpinned_bytes);
    let shared_fonts_label = if let Some(ref fi) = app.font_info {
        localization::format(
            "shared_fonts_mmap_fmt",
            &[
                ("path", fi.store_root.display().to_string()),
                ("kib", (fi.mmap_bytes / 1024).to_string()),
            ],
        )
    } else {
        tr("shared_fonts_fallback")
    };
    let device_label = format!(
        "{} ({}×{})",
        app.device.name(),
        t.logical_width,
        t.logical_height
    );

    let shared_state = SharedSettingsState {
        kind: AppKind::Comic,
        is_scribe: t.scribe,
        supports_frontlight: app.device.has_frontlight(),
        supports_warmth: app.device.has_warmth(),
        use_tap_zones: true,
        dark_mode: app.prefs.night_mode,
        on_toggle_dark: Action::ToggleDarkMode,
        brightness: app.prefs.brightness,
        on_set_brightness: Action::SetBrightness,
        warmth: app.prefs.warmth,
        on_set_warmth: Action::SetWarmth,
        refresh_preset: app.refresh_preset,
        on_select_refresh: Action::SelectRefreshPresetIndex,
        full_refresh_every: app.full_refresh_every,
        on_select_full_refresh: Action::SelectFullRefreshIndex,
        nav_full_refresh: app.nav_full_refresh,
        on_toggle_nav_full_refresh: Action::ToggleNavFullRefresh,
        rotated_180: app.portrait_rotated_180,
        on_toggle_rotate_180: Action::TogglePortrait180,
        tap_zone_label: tap_zone_label_for(app.tap_zone_preset, strings),
        on_open_tap_zones: Action::OpenTapZonesDialog,
        tap_cover_open_reader: app.prefs.tap_cover_open_reader,
        on_toggle_tap_cover_open_reader: Action::ToggleTapCoverOpenReader,
        font_dir_summary: None,
        comic_smart_crop: app.prefs.crop_borders,
        on_toggle_comic_smart_crop: Action::ToggleCropBorders,
        comic_split_spread: app.prefs.split_wide,
        comic_split_spread_disabled: app.reading_mode() == ReadingMode::VerticalStrip,
        on_toggle_comic_split_spread: Action::ToggleSplitWide,
        sleep_cover: app.prefs.sleep_cover,
        on_toggle_sleep_cover: Action::ToggleSleepCover,
        keep_awake: app.prefs.keep_awake,
        on_toggle_keep_awake: Action::ToggleKeepAwake,
        local_import_summary: tr("local_formats"),
        on_import_local: Action::ImportLocalDirectory,
        cache_size_label: cache_label_owned.as_deref(),
        on_open_clear_cache: Action::OpenClearCacheDialog,
        device_label,
        shared_fonts_label,
        app_version: format!("v{}", env!("CARGO_PKG_VERSION")),
    };

    let mut groups = Vec::with_capacity(6);
    groups.push(SettingsGroup {
        title: tr_ref("settings_group_sources"),
        summary: None,
        rows: source_rows,
    });
    groups.extend(build_shared_settings_groups(&shared_state, strings));

    let model = SettingsPageModel {
        status: &app.status_snapshot,
        nav_tabs: &nav_tabs,
        settings_nav_idx: 4,
        groups: &groups,
        active_group: app.settings_active_group,
        on_select_group: Action::SelectSettingsGroup,
        on_back_to_index: Action::CloseSettingsGroup,
        on_request_exit: Action::OpenExitDialog,
        toast_msg: app.toast_message.as_deref(),
    };

    let any_dialog =
        app.show_tap_zones_dialog || app.show_clear_cache_dialog || app.show_exit_dialog;
    if !any_dialog {
        render_settings_page(ui, &model, strings);
        return;
    }

    ui.zstack(LayoutStyle::fill(), |ui| {
        render_settings_page(ui, &model, strings);
        if app.show_tap_zones_dialog {
            render_tap_zone_dialog(
                ui,
                app.tap_zone_preset,
                Action::SelectTapZonePreset,
                Action::CloseSettingsDialogs,
                strings,
            );
        } else if app.show_clear_cache_dialog {
            let body = strings
                .settings
                .clear_cache_body(true, cache_label_owned.as_deref().unwrap_or("0 KB"));
            render_confirm_dialog(
                ui,
                ConfirmDialogModel {
                    title: &strings.settings.clear_cache_title,
                    body: &body,
                    cancel_label: Some(&strings.common.cancel),
                    confirm_label: &strings.settings.clear_cache,
                    on_cancel: Some(Action::CloseSettingsDialogs),
                    on_confirm: Action::ConfirmClearCache,
                    on_backdrop: Action::CloseSettingsDialogs,
                },
            );
        } else if app.show_exit_dialog {
            render_confirm_dialog(
                ui,
                ConfirmDialogModel {
                    title: &strings.settings.exit_title,
                    body: &strings.settings.exit_body,
                    cancel_label: Some(&strings.common.cancel),
                    confirm_label: &strings.common.exit,
                    on_cancel: Some(Action::CloseSettingsDialogs),
                    on_confirm: Action::Quit,
                    on_backdrop: Action::CloseSettingsDialogs,
                },
            );
        }
    });
}

/// 11. Sleep cover screen rendered on `SupervisorSockEndpoint` `SleepReq`.
pub fn view_sleep_cover(app: &AidokuEinkApp, ui: &mut Ui<'_, Action>) {
    let (title, subtitle, cover) = app.sleep_cover_content();
    render_sleep_cover(
        ui,
        SleepCoverModel {
            title: &title,
            subtitle: Some(&subtitle),
            cover,
        },
        localization::shell_strings(),
    );
}
