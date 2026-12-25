//! The app's one window: its title bar options, its pages, its shortcuts and
//! what may be dropped on it.

use nsh_core::{
    desktop::{
        QuitRequestOptions, TitleBarOptions, TitleBarStyle, WindowAttributes, WindowProgress,
    },
    element::desktop::{
        on_app_quit, on_quit_request, set_quit_request_options, window as app_window,
    },
    prelude::*,
};

use crate::{
    pages,
    store::{CoreEngine, Page, Store, store},
    ui::*,
};

/// Files are being dragged over the window, in context for its pages.
#[derive(Clone, Copy)]
pub struct Dragging(pub Signal<bool>);

/// The application's root component.
#[component]
pub fn App() -> impl IntoElement {
    let store = make_store();
    provide_context(store);
    // Ctrl+Q, and shutting Windows down: files on their way get there first.
    set_quit_request_options(QuitRequestOptions::default().system(true));
    on_quit_request(move || store.quit_when_done());
    on_app_quit(move || store.before_quit());
    app_window()
        .id("main")
        .title("Dupe")
        .default_size(size(px(1440.0), px(1000.0)))
        .restore_bounds(!cfg!(debug_assertions) || std::env::var_os("DUPE_DEMO").is_none())
        .attributes(move || attributes(store))
        .on_close_press(move |_| {
            if !untracked(|| store.may_close()) {
                store.close_when_done();
            }
        })
        .content(shell)
}

#[cfg(debug_assertions)]
fn make_store() -> Store {
    match crate::demo::requested() {
        Some(demo) => {
            let store = Store::new(demo.engine());
            demo.open(store);
            store
        }
        None => core_store(),
    }
}

#[cfg(not(debug_assertions))]
fn make_store() -> Store {
    core_store()
}

fn core_store() -> Store {
    Store::new(std::sync::Arc::new(CoreEngine::new(
        nsh_core::data_dir(),
        nsh_core::cache_dir(),
    )))
}

fn attributes(store: Store) -> WindowAttributes {
    let mut bar = TitleBarOptions::default();
    bar.style = TitleBarStyle::Hidden;
    bar.height = Some(px(HEADER_HEIGHT));
    let mut attributes = WindowAttributes::default();
    attributes.title_bar = Some(bar);
    attributes.min_size = Some(Some(size(px(960.0), px(640.0))));
    attributes.close_on_press = Some(store.may_close());
    attributes.progress = Some(progress(store));
    attributes
}

/// The taskbar button fills while a scan reads or files move.
fn progress(store: Store) -> Option<WindowProgress> {
    let share = match store.moving().or_else(|| store.restoring()) {
        Some(work) => (work.total > 0).then_some(work.done as f32 / work.total as f32),
        None if store.is_scanning() => store.snapshot(|s| (s.total > 0).then_some(s.share)),
        None => return None,
    };
    let mut progress = WindowProgress::default();
    // In whole percents: each change is a call to the system.
    progress.value = share.map(|share| Percentage((share * 100.0).floor() / 100.0));
    Some(progress)
}

/// What the window shows: the page, with the notice and the drop hint over it.
#[component]
fn Shell() -> impl IntoElement {
    let store = store();
    store.in_this_window();
    shortcuts(store);
    let page = computed(move || store.page());
    // The review stays as it was, scrolled where it was, while the user
    // compares one group or looks in the trash folder. Out of sight and not
    // `hidden()`: nsh hands the texts of a view without a layout to Windows
    // empty, which crashes Wine.
    let reviewing = move || page.get() == Page::Review;
    // Going from one group to the next keeps the comparison and changes its group.
    let shown = computed(move || match page.get() {
        Page::Compare(_) => Page::Compare(0),
        page => page,
    });
    let compared = move || match page.get() {
        Page::Compare(group) => group as u32,
        _ => 0,
    };
    let dragging = signal(false);
    provide_context(Dragging(dragging));
    view()
        .flex_1()
        .relative()
        .bg(ground)
        .text_color(ink)
        .type_body()
        .on_file_drag_enter(move |_: &FileDragEvent| dragging.set(true))
        .on_file_drag_leave(move || dragging.set(false))
        .on_file_drop(move |e: &FileDropEvent| {
            dragging.set(false);
            store.dropped(&e.uris);
        })
        .child(when(
            move || store.has_report(),
            move || {
                view()
                    .style_with(move |s| {
                        if reviewing() {
                            s.flex_1()
                        } else {
                            s.absolute().inset_0().invisible()
                        }
                    })
                    .child(pages::review())
            },
        ))
        .child(dynamic(move || match shown.get() {
            Page::Start => Some(pages::start().into_element()),
            Page::Scanning => Some(pages::scanning().into_element()),
            Page::Review => None,
            Page::Compare(_) => Some(pages::compare().group(compared).into_element()),
            Page::Trash => Some(pages::trash().into_element()),
            #[cfg(debug_assertions)]
            Page::Gallery => Some(pages::gallery().into_element()),
            #[cfg(not(debug_assertions))]
            Page::Gallery => None,
        }))
        .child(when(
            move || store.notice().is_some(),
            move || notice(store),
        ))
        // The new scan's page shows it in its folder box.
        .child(when(
            move || dragging.get() && page.get() != Page::Start,
            drop_hint,
        ))
}

/// The main commands' keys. Each does what its button does.
fn shortcuts(store: Store) {
    on_key("mod+o", move |_| store.browse());
    on_key("mod+n", move |_| store.new_scan());
    on_key("mod+t", move |_| store.go(Page::Trash));
    on_key("mod+enter", move |_| match untracked(|| store.page()) {
        Page::Start => store.start_scan(),
        Page::Review => store.move_files(),
        _ => {}
    });
    on_key("mod+z", move |_| {
        if untracked(|| store.page()) == Page::Review {
            store.undo();
        }
    });
    // Escape with nothing open over the page, Alt+Left, the mouse's back button.
    on_back_press(move || store.go_back());
}

fn notice(store: Store) -> impl IntoElement {
    view()
        .absolute()
        .top(px(HEADER_HEIGHT + 12.0))
        .left_0()
        .right_0()
        .items_center()
        .pointer_events(PointerEvents::BoxNone)
        .child(
            view()
                .style_with(overlay_surface)
                .max_w(px(640.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .py(px(8.0))
                .pl(px(16.0))
                .pr(px(8.0))
                .role(AccessibilityRole::Alert)
                .child(icon(IconName::Warning, 18.0))
                .child(text(move || store.notice().unwrap_or_default()).flex_shrink(1.0))
                .child(
                    icon_button()
                        .icon(IconName::Close)
                        .label("Close")
                        .quiet(true)
                        .on_press(move || store.clear_notice()),
                ),
        )
}

fn drop_hint() -> impl IntoElement {
    view()
        .absolute()
        .inset_0()
        .p(px(24.0))
        .bg(scrim)
        .pointer_events(PointerEvents::None)
        .child(
            view()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .rounded(radius_card)
                .border_2()
                .border_dashed()
                .border_color(muted)
                .bg(panel)
                .child(icon(IconName::Folder, 34.0))
                .child(text("Drop a folder to scan it").type_heading()),
        )
}
