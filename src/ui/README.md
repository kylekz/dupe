# Building a screen

Start with `DUPE_DEMO=gallery cargo run`: it shows every control in every state. Then `DUPE_DEMO=review` (or `start`, `scanning`, `moved`, `stuck`, `thousands`, `backup`, `none`, `compare`, `trash`, each with `,dark` or `,200%` for the text size if you like) opens the page you are on, with the design's sample data and no engine. The design's five screens are the reference for sizes and copy.

A page is a component in `src/pages/`. It reads the store, builds from `ui`, and adds layout only. It never names a color, a radius, a font size or an `nsh_base` control. When something is missing, add it to `ui` first, and to the gallery.

## What there is

| For | Use |
|---|---|
| The page's frame | `page(header_bar().child(..), content, Some(footer_bar().child(..).into_element()))`, `wordmark()`, `title(..)`, `footer_total(figure, line, note)` |
| Actions | `button().label(..).variant(..).size(..).icon(..).on_press(..)`, `icon_button().icon(..).label(..)` |
| Choices | `switch()`, `checkbox()` and `radio()` (both take a `.note(..)`), and `option_card()` inside `radio_group("name")`, `segment()` inside `segments("name")` |
| Text | `text_input()`, with `.wrong(..)` while the page says beside it what is wrong |
| Pictures | `sample_picture(width, Framing::WHOLE)` (part of the program), `thumb()`, `keep_ring()`, `badge(BadgeKind::.., ..)`, `icon(IconName::.., size)` |
| Things to press | `row_button()` in a list, `frame_toggle()` inside `frame_group("name")` for pictures of which one is kept |
| Rows that move or go | `movers(name, first, last, step)` for the buttons up and down, `RowFocus` where pressing a control takes its row away |
| Over the page | `popover(open, inside)` with `popover_panel(inside, "name")` as its child, `dialog(open, title, on_close, content)`, `confirm(..).await`, `store.say(..)` for a notice |
| Progress | `progress().value(Some(0.5))`, `None` while the end is unknown |
| Colors, radii | `ground panel raise ink muted line primary inverse strip on_strip strip_muted keep …`, `radius_card …` in `tokens.rs`: pass them by name, `.bg(panel)` |
| Type | `.type_display() .type_large() .type_heading() .type_subheading() .type_body() .type_small() .type_caption()`, `.medium()`, `.semibold()` |
| Numbers, paths, dates | `crate::format`; a file's time goes through `format::local(ms)` first |
| "Where should duplicates go?" | `pages/place.rs`: `place_picker().wide(true)` for the new scan's page, `place_popover(open)` in the review's footer |

Yellow (`keep`) means kept, and nothing else. One `ButtonVariant::Primary` per screen; popovers and dialogs may have their own.

A picture and what lies over it are siblings in a box, and `group()` on the control around them brings a dimmed picture's color back under the pointer:

```rust
view().relative().w(px(188.0)).h(px(125.0))
    .child(thumb()
        .src(move || store.preview(file, 400).src())
        .failed(move || store.preview(file, 400).failed())
        .dimmed(move || fate.get() == Fate::Trash)
        .size_full())
    .child(when(kept, keep_ring))
    .child(badge(BadgeKind::Keep, "Keep").absolute().left(px(7.0)).bottom(px(8.0)))
```

## The store

`let store = store();` in a component's body, then use it in bindings and handlers (it is `Copy`). Every read is tracked. Read a group in a `computed`, so a card follows its own group and not the whole plan:

```rust
let state = computed(move || store.group(id));
```

Ask `store.preview(file, side)` inside a binding: the first read queues it, the newest request is made first. Use few sizes (400 for cards, 1600 or more for the comparison), since each is a file of its own. For files that are not in the report (a running scan's, a trash folder's) use `store.preview_of(path, side)`. The paths are always copies in the app's cache folder. Never give `image()` an original: Windows cannot move a file that is open.

The review stays mounted while the comparison or the trash folder shows, so it keeps its scroll position. Anything it does on its own (keys, timers) must check `store.page()`.

## The mouse and the keyboard

- **People double-click everything.** The next page often has another button at the same spot, and the next row moves up under the pointer. `button()` and `icon_button()` leave out the second press of a double click when what they say has changed since the first (`OnePress` in `press.rs`). Give any other control that can go away or lead elsewhere the same, and make each button's name tell what it is about ("Restore a.jpg to Downloads").
- **The focus goes with the view that has it.** After that Tab begins at the top of the window. Hand it on: `RowFocus` in lists, `element_ref().focus()` elsewhere.
- **A popover does not take the focus by itself**: Tab would go through the whole page first. `popover()` moves it into `popover_panel()`.

## Traps in nsh 0.11

- **A component's body runs once.** `store.page()` read in the body never updates; read it in a closure, a `computed`, `when` or `dynamic`.
- **`dynamic` makes everything in it again** when anything it read changes. Read through a `computed` first, and use `when` or `each` where you can.
- **Do not write a signal in an effect.** nsh warns, and the graph runs twice. Derive with `computed`, or write in the handler.
- **Do not read a signal in a handler or a task and expect tracking**; and in an `effect` wrap reads that should not track in `untracked`.
- **Tuples are not elements.** `.children(..)` takes an array, a `Vec` or an iterator of one type: call `.into_element()` to mix. `when` takes arrays too.
- **Closures for text props return `String`, `&'static str` or `SharedString`**; `.into()` in them does not compile, as the type is open. An `Option` prop takes the bare value (`.note("..")`) but a closure must return the `Option`.
- **`if x { 1.0 } else { 0.5 }` in a style closure** needs one `1.0_f32`.
- **State styles**: views and controls have `.hover`, `.active`, `.focus_visible`, `.disabled_style`; inside a part's style (`track_style`) there is no `.hover`, so use the class (`track_class("hover:bg-accent")`).
- **`role`** has no `Heading`: it is `AccessibilityRole::Header`.
- **`accessibility_live_region`** takes a closure: `|| LiveRegion::Polite`.
- **`flex_1()` on a child of a row lets text push it wider** than its share: add `.min_w(px(0.0))`, and `.flex_shrink(1.0).truncate()` on the text.
- **A text with nothing in it** still takes its gap in a row, and crashes Wine: use `text_if_any(..)`, or `or_blank(..)` where it must stay. nsh makes empty ones by itself of every text in a view that is `hidden()`: take the view out with `when`, or make it `invisible()`.
- **An outline or the keep ring needs room**: 4 points for focus, 6 for the ring. A scroll view or `overflow_hidden()` cuts what goes past it, so put the padding inside.
- **`thumb()` clips itself**, so the ring and the badges must be its siblings.
- **Overlays are windows of their own**: a popover may reach past the window's edge, and its content is made at each opening.
- **Escape and Alt+Left** reach `on_back_press` only in nsh's main surface, and in headless tests' `app.back()`: our window is one of the app's own, so on a real desktop they do nothing by themselves. A page that can be left calls `back_keys(store, free)` (`pages/mod.rs`), `free` being false while a dialog or a popover is open: a bound key beats them.
- **Sizes in the store are bytes**; `format::bytes` counts in 1024, as Explorer does.
- **Long lists**: `each` makes every row. Thousands of groups need `list(count, row)`, whose rows are reused: read the item inside bindings, and keep nothing about it in the row.

## Photographs

```sh
DUPE_DEMO=review xvfb-run -a -s "-screen 0 1600x1100x24" bash -c \
  'target/debug/dupe & sleep 4; import -window root shot.png; kill %1'
```

`xdotool` clicks, types and resizes in it (`xdotool search --name "^Dupe$" windowsize 960 640`: the smallest window). `cargo test --test app` goes through the app headless, as a Windows desktop. nsh's headless default is a phone 390 points wide: set the environment and the viewport as `start()` there does, wait for the first text before pressing, and look for a radio by its label's text, since its name includes its note.
