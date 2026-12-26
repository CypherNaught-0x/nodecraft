# UI design

> The tokens live in [`crates/ui-egui/src/theme.rs`](../crates/ui-egui/src/theme.rs). Change the
> code and this page together.

## The look

A dark, quiet canvas that lets media carry the colour. One warm near-white tone (near-black in the
light theme) is the only accent, and it marks where making starts: the run button of the selected
card, the main button of a dialog, focus and selection. Every other colour means a data type, a state
or a person, never decoration. Surfaces step up from the canvas: fields, cards, then what floats
(bars, menus, panels, dialogs), which has a hairline outline and a shadow. See-through is kept for
bypassed cards. The light theme has the same structure. Why it looks this way:
[decision](decisions/2026-12-22-one-warm-accent-and-filled-buttons.md).

## Tokens

| Token | Dark | Light | Use |
|---|---|---|---|
| `canvas_bg` | `#0b0b0d` | `#ececee` | infinite canvas |
| `grid_dot` | `#2a2a30` | `#cacad0` | grid dots (contrast with the canvas held between 1.2 and 3 by a test) |
| `card_fill` / `card_head` | `#202024` / `#19191c` | `#ffffff` / `#f7f7f8` | node card body and its title row |
| `card_edge` | white 6 % | black 8 % | the fine line that gives a card its edge: along the top in the dark theme, all the way round in the light one (`card_edge_round`) |
| `card_stroke` / `_hover` / `_selected` | `#2d2d31` / `#7e7e89` / `#f4f0e7` | `#d9d9de` / `#82828c` / `#1d1c1a` | a card's border while it is too small on screen for a shadow / under the pointer / the ring of a selected card |
| `bypass_row` | `#33333a` | `#cacad0` | the rows and controls of a bypassed card, which are outlines |
| `prompt_fill` | `#161619` | `#f2f2f4` | fields: text boxes, a generation card's prompt, checkboxes |
| `panel_fill` / `panel_stroke` | `#26262b` / `#3e3e46` | `#ffffff` / `#d9d9de` | what floats over the canvas: bars, menus, panels, dialogs |
| `hairline` | `#33333a` | `#e2e2e6` | dividers and groups inside a surface |
| `scrim` | black 52 % | `#1a1a1d` 28 % | the canvas behind a dialog, and only there |
| `chip_fill` / `chip_text` | `#0c0c0e` 76 % / white | the same | a chip on a picture |
| `control_fill` / `_hover` / `_pressed` | `#2d2d33` / `#393940` / `#45454d` | `#ededf0` / `#e2e2e6` / `#d5d5da` | a button, and the chosen one of several (`_pressed`) |
| `button_stroke` | `#3e3e46` | `#d9d9de` | the soft edge of a button |
| `control_stroke` | `#7e7e89` | `#82828c` | the outline of what takes a value: at least 3:1 on every surface |
| `text` / `text_muted` | `#ededf0` / `#a5a5b0` | `#1a1a1d` / `#5b5b65` | text / labels and hints. Never `text_muted` on `control_fill_pressed`, where it is 3.9:1 in the dark theme |
| `text_off` | `#6e6e78` | `#9a9aa3` | a control that is switched off, nothing else |
| `accent` / `accent_ink` | `#f4f0e7` / `#1a1917` | `#1d1c1a` / `#fbf8f1` | the main button and what is written on it; focus; selection; box-select outline |
| `accent_hover` / `accent_pressed` | `#ffffff` / `#d8d4cb` | `#38362f` / `#000000` | the main button under the pointer and held down |
| `accent_text`, `selection_text` | as `text` | as `text` | status words, links, a highlighted row's text |
| `selection_fill` | `#393940` | `#e2e2e6` | a highlighted row of the palette |
| `done` | `#72cf8e` | `#15733c` | finished and in order: a success notice, a key the provider accepted |
| `stale` | `#f5b34c` | `#8d5406` | needs attention: warnings, the icon of a card whose result no longer matches its inputs, can't be checked or waits for you |
| `danger` | `#fd827b` | `#be2323` | errors and failed states |
| `danger_fill` / `_hover` / `_pressed` | `#cf3631` / `#d1403b` / `#b6302b` | `#be2323` / `#c12e2e` / `#a71f1f` | the last step of something that can't be undone; its text is `danger_ink`, white |
| `current` | `#fffdf6` | `#0b3f63` | the light along a wire while its job runs |
| `handle_fill` | canvas | canvas | the Layer Editor's handles |
| `marquee_fill` | `accent` at 10 % | `accent` at 10 % | box-select rectangle fill |
| `mask_overlay` | `#4cc38a` at 60 % | `#1f9d63` at 60 % | the painted area in the mask editor, scaled by mask strength: a tool's colour over pictures, so it stays green |
| `mention_fill` | `#2d2d33` | `#e2e2e6` | behind an `@` mention chip in a prompt being edited (text ≥ 7:1 against it) |
| `wire_text` / `_image` / `_video` | `#d6bf7c` / `#5eb6f8` / `#c097f5` | `#7c6a2b` / `#1476b2` / `#8059b0` | data types, on wires, ports and icons: one lightness per theme |
| `wire_audio` / `_mesh` / `_document` / `_style` | `#f68e69` / `#56c6a0` / `#aaadbd` / `#f087b4` | `#af4f2c` / `#007f60` / `#6a6c7a` / `#aa4a75` | |
| `tile_tint` / `wire_rest` | 0.16 / 0.72 | 0.12 / 0.86 | how much of its type's colour an icon tile takes / a wire keeps beside a selection it doesn't touch |
| `waveform` | `#7b4c3d` | `#cd9886` | a sound card's waveform still to play: `wire_audio`, fainter (≥ 2:1 against its ground); what has played is `wire_audio` |
| `shadow_card` / `shadow_float` | 40 % and 45 % black | 10 % and 12 % black | two shadows each, a tight one and a wide one: (0,2) blur 3 and (0,10) blur 28 / (0,2) blur 6 and (0,16) blur 40 |
| `duplicate_offset` | 40 world points | 40 world points | duplicate displacement on both axes, independent of zoom |

A state's colour goes on its icon; the word beside it stays `text`. Colour is never the only sign.
`the_contrast_table_holds_in_both_themes` in `theme.rs` checks every pair: text at least 7:1 on every
surface, muted text and state colours 4.5:1, controls, wires and focus 3:1.

**Shape and space.** Radii: 4 key caps and thumbnails (`key_radius`), 6 icon tiles and segments
(`tile_radius`), 8 controls and pictures (`control_radius`), 12 floating surfaces (`panel_radius`), 16
cards (`card_radius`); a shape inside another takes the outer radius less the margin. Spaces: 4, 8, 12,
16, 24 (`space_xs` … `space_xl`), 20 inside a dialog. Heights: 24 for an icon button on a card, 28 for a
card's rows, 32 for controls in panels and dialogs, 36 for toolbars, 44 for bars and panel headers.
Lines: `stroke_hairline` (1), `stroke_medium` (1.5), `stroke_strong` (2). `inset` (2) lies between a
thumbnail and its outline, `dim` (0.6) draws a shape behind what is being edited, `badge_text_ratio`
(1.2) sizes the number in an input-order badge. A `theme.rs` test fails on any literal
`Stroke::new(<number>, …)` outside the theme and tests.

**Type.** Geist, with Geist Mono for section heads and code and Inter for the letters and key signs
Geist lacks. Every size and weight comes from one of six roles in
[`crates/ui-egui/src/type_roles.rs`](../crates/ui-egui/src/type_roles.rs), as in
`Role::Name.text("Clear finished", t.text)`:

| Role | Size / line | Weight | Use |
|---|---|---|---|
| `Title` | 15 / 20 | 600 | titles of panels, dialogs and their parts (`ui.title`) |
| `Name` | 13 / 18 | 500 | buttons, names in lists, values |
| `Body` | 13 / 18 | 400 | prompts, sentences |
| `Label` | 12 / 16 | 500 | field labels, port names, words for a state: muted, `text` when active |
| `Hint` | 12 / 16 | 400 | second lines, units, times: always muted |
| `Caps` | mono 10.5 / 14, spaced 0.6 | 500 | heads of sections in a list, sample numbers; never a button or a card's title |

A weight is a variation of the font (`Role::Name.weight(600.0)` for the few names that stand out),
never a font family of its own: egui panics on a family nobody bound, and a test refuses one. Digits
are equally wide, so a price or a time doesn't jump as it counts. Text a stock egui widget lays out
itself (`ui.label("…")`) has the size and the plain weight. The fonts and why:
[decision](decisions/2026-12-22-geist-for-the-interface.md).

**Waiting is not disabled.** A menu, a question, a drag or typing elsewhere can stop the canvas and its
bars from taking input for a moment. They keep their full strength then: `stock::inert` and
`stock::waiting` turn input off without egui's fade. Only what is off for a reason of its own looks off:
the shell's controls have colours for that (`enabled(why_not)`), where `ui.add_enabled` dims nothing on a surface that already waits.

**Motion.** `motion_press` (90 ms) for hover and press colours, `motion_open` (160 ms) for menus and
panels, `motion_settle` (260 ms) for a new result, `current_speed` (160 points a second) for the light
along a wire. A control asks for the first with `theme::press_time`: egui's own `animation_time` is
`motion_open`, as what egui fades by itself is a menu or a panel. Nothing moves in a window at rest:
`an_idle_window_asks_for_no_repaint` proves that a still window asks for no frame, and whatever moves by
itself gets a test next to it in `app/motion_tests.rs`. What moves, when, and what it is instead with
less motion is under [Theme and motion](#theme-and-motion).

**Floating surfaces** have one recipe: `theme::panel_frame(t)`, or `theme::paint_panel` for one that
lays out its own content. One row of controls over the canvas, and a notice, is `theme::bar_frame(t)`
or `theme::paint_bar`, with the tight shadow only: the wide one is broader than such a bar is high,
and `theme::wide_shadow` limits its blur to what fits. What lies over panels (the bars, the rail,
the map, Search) paints the wide one on the canvas with `theme::lift`, below every panel, so that it
never darkens a panel's header. Menus have the wide shadow, tooltips (one line high) the tight one, a radius of 8 and 10 × 6 of padding. A group inside a panel is `theme::group_frame(t)`, which has no shadow.

**egui's own widgets** are styled in full by `theme::apply`, which the app's frame calls: colours,
corners, the shadow of menus, text sizes (small 12, body and buttons 13, headings 15), 8 points
between things, 12 beside a button's text, rows 32 high, thin scroll handles without a trough. What a
style can't say is in [`crates/ui-egui/src/stock.rs`](../crates/ui-egui/src/stock.rs): egui draws
buttons and fields with one outline and a menu's rows with a panel's spacing, so use `StockUi` for
anything that takes a value (`add_field`, `check`, `field`, `ComboBox::show_choice`), for menus (`menu`,
`stock::context_menu`, `stock::menu_popup`) and for links (`text_link`, underlined since a link has the
text's colour). A test fails on a bare one.

Keyboard focus on painted canvas widgets (cards and Note cards and their titles, field headers,
the marks in a card's title row, the minimap) shows a ring (#1108): `accent`, `focus_ring_width` (2) wide,
`focus_ring_gap` (2) outside the widget (inside the minimap, whose edge clips), in screen points at
any zoom, clear of the selected border inside and a point short of the presence ring further out.
It shows when focus arrived any way but a pointer press (Tab, the arrow keys, a screen reader),
stays when Enter or Space activates the widget, and goes when a click elsewhere takes focus away. `focus::ring_if_focused`
is the one call a painted widget makes; a `theme.rs` test holds the ring at 3:1 against the canvas
and card fill in both themes.

A disabled control keeps its explanation (#1113): egui hides `on_hover_text` once a widget is
disabled, so every `add_enabled(..)` that sets hover text also sets `on_disabled_hover_text`, written
as what to do ("Select at least one row to run"); a shared control takes it as `enabled(why_not)` or
`why_not`. A test in `ui_ext.rs` fails on a new call site that drops it.

Labels and names (#1118): menus and buttons use sentence case ("Add note"). An ellipsis marks an
item that opens a dialog or asks for more before acting ("Export…", "Save project as…"), never a
submenu ("Export", "Save as", "Save to folder"). A glyph-only control ("…", "‹", "›") goes through
`controls::icon_button`, `controls::small_tool` or `Icon::icon_button` so a screen reader hears its name ("More for fox", "Previous
result, row 2"), and a tag marker carries its tag's name ("Tag: Hero shots") rather than its colour alone.
`a11y_check::unnamed_controls` finds any clickable AccessKit node whose name is empty or only
punctuation; kittests run it on the element library, a sheet and a tagged card.

Sizes (points at 100% zoom): grid spacing 20, dot radius 1 (fixed on screen), card padding 16,
label gap 6, a card's title 13 pt in weight 600 beside a 22-point type tile (`card_tile`), labels and hints 12 pt (`label_size`), body 13 pt, port dot radius 5 in a recess of 9 (`socket_radius`), the `+` of an output 10 (`handle_radius`). Noodles are 2 points wide (3.5 selected, over a `card_stroke_selected` halo), at any zoom. Cards are 320 points wide. How tall one is follows from what it shows ([How tall a card is](#how-tall-a-card-is)); `card_min_height`, `composer_body_height` and `card_preview_height` are what it used to be made of, and count only for the most a card on an older canvas may have. Renderer, payload admission, navigation, formatting and creation geometry share the admitted composer roles; descriptor-only callers retain conservative bounds. Count ownership follows the contract meaning, independent of provider parameter names, current count or composer visibility. Control gaps are 6 points; `control_vertical_padding` is 2 points so native button rows agree with the logical metrics. The title row is 36 high (`card_head_height`) and each row of ports 24 (`noodle::ROW`); a port takes the pointer on the whole height of its row, so adjacent ones stay apart at any zoom. Sliders use the full content width, with an exact numeric input below; text inputs and choice buttons also fill that width. The composer's submit button is 28
points across; the toolbar of a selected card is 36 high, 10 above it; the image viewer opens 720 wide. A sheet's rows are 56 high (`sheet_row_height`), and
its columns are laid out from `sheet_index_width` and `sheet_column_width` ([A sheet](#a-sheet)); its
review grid's result thumbnails are 160 across (`sheet_thumbnail`), each with its status badge in
the top-left corner (`panel_fill` behind the status colour) and an `accent` outline when its row is
selected; the Canvases panel is described [below](#canvases-panel). In the editors that take the whole window
a list is at most 250 wide and the settings 280 ([their frame](#layers-slides-the-timeline-and-a-mask)); a dragged layer snaps within 6 points of a guide, and its rotate
handle sits 24 points above it. App mode's form is 640 wide, its media and older results are tiles
120 across, and the pieces of one result tiles of 60 ([App mode](#app-mode)). The timeline's lanes
are 84 high under a 22-high time ruler, and a clip's edge trims within 6 points.
The batch items review (#92) opens `batch_review_width` (520) wide; its Cross grid draws each
result `batch_review_cell` (96) across, with the first batch's items as rows and the second's as
columns.
A text card's answer scrolls where it is longer than its place, and can be selected and copied. Media wired into a text
card (images, a PDF's first page, clips and sounds) show along the top of that answer area as
`connected_thumb` (40) squares, in port then wire order, `control_gap` apart; pictures fill the
square from their middle, other media show their kind's name, and when they don't all fit the last
square counts the rest (`+3`; past 256 assets it says "or more"). Each wire shows what a run would
read from it: a source's (or an Element's) current value, else the upstream card's usable active
result; a batch's items, which exist only once a run plans them, aren't shown. Only the squares
drawn ask for a preview. The row takes room from the answer, so wiring media never changes
the card's size. While a wire feeds a
card's prompt the block shows the connected text itself, as a run would read it now, and can't be typed
in; a line above it says where it comes from (the card keeps its size). Several texts stand below each
other and a list says how many it holds. A card that has made no text yet is named (**No text from “Mood”
yet**), and where the connected text is empty the line says so and the typed prompt is shown, since that is
what is used then. On hover the line also gives the typed prompt, which is kept and comes back when the
wire is removed. A
generation kind other than images is offered only when the catalog has a model for it. A media
card's overlay — its prompt with the row under it and the run button — can be hidden for a
clean board with `H`; that is view state, so the document, the card's size and its other
parameters are untouched, and a text card's prompt is never hidden because there it is the editor.

**Our own controls** (#1112). Use [`crates/ui-egui/src/controls.rs`](../crates/ui-egui/src/controls.rs)
for anything new, and a stock egui widget only where none of these fits. Every one says its role, name,
value and state to a screen reader, works with Tab, Space and Enter, shows the focus ring, and keeps its
size in every state ([decision](decisions/2026-12-22-own-controls-and-questions.md)):

| Control | For | Sizes |
|---|---|---|
| `button(text)` with a `Look` and a `Size` | actions. `.icon`, `.detail` (a quieter word after the text, such as a price), `.enabled(Some(why_not))` | 28 on cards, 32 in panels and dialogs, 36 in toolbars |
| `icon_button` | an action that is only an icon; its name and keys are the tooltip | 24, 28, 36 |
| `segmented` | one of two to four short choices; each is a stop for Tab, and the arrow keys move between them | 32 |
| `switch` / `checkbox` | a setting that acts at once / a choice that is sent or saved later | 32 × 20 / 18 |
| `tick` / `tick_all` | the box alone, where a table says beside it what it picks / the one over a column of them, with a dash when some are picked. Both are named for a screen reader | the place they are given |
| `small_tool` | an icon button in the row of a table, which says why it is off | 24 |
| `stepper` | a small count between two buttons | 24 |
| `key_cap` | keys, in Geist Mono | 18 |
| `search_field` | what a list is searched by: the icon, the words, and a hint until something is typed | 32 |
| `Field` with `.text` or `.choice` | a value, with its label above, its unit inside, and a hint or an error below | 32 |
| `setting_row` | a setting on one line: its label left, its value right, or, muted, what having none means | 28 |
| `slider_row` / `count_row` | a slider's row that leaves typing its number to the caller / a setting that is counted | 28 |
| `number_row` / `text_row` / `text_block` | a number that is dragged or typed, a line of words (with a swatch where it is a colour), and several lines of them: the row is the field. A press beside the words writes on at their end | 28; `text_block` its lines |
| `PartRow` with `part_head` | a layer, slide, clip or caption in the list of what something is put together from: a box that uses it, what it is, a second line about it. The head has small tools for the one that is picked | 32, or 44 with a second line |
| `small_choice` | one of several where there is no room for a label: the value and an arrow | 24 |
| `price_key` | the run button: the price and an arrow, or a square that stops the run | 32 |
| `MenuRow` / `ChoiceRow` / `ObjectRow` | a line of a menu / something to choose, with what it does, what sort of thing it is and its key / something made or found, with a picture and two facts at the right, and an outline and a word when it is the one in use | 32 / 44 / 56, or 52 (`low`) in a long list |
| `Entry` / `entry_row` | a line about something that is kept or set up here, with buttons of its own: a key, a plugin, a server, a template | its content |
| `pick` | a checkbox whose words are the name of the thing beside it, in a list several things are taken from | 24 |
| `section_head` | the head of a part of a list, with a word about it at the right | 30 |
| `loading` / `empty` / `cant_load` | a list that is being read / has nothing in it / couldn't be read | the rows to come / any |
| `tile` | the icon square that says what kind of thing a row is | any |
| `chip` | one of a strip of small buttons on a card, such as its results | as high as its row |
| `name_link` | the name of a thing in a row, which goes to it | 24 |
| `scrubber` | where something that plays is: a line that fills up to a mark. Press or drag it, or use the arrow keys | 24 |
| `progress` / `meter` | how far something is / how full it is, as a thin line below words that say the same | 2 |
| `note` / `standing` | a quiet sentence about what is above or below it / how something stands now, with its icon | wraps |
| `fold` | what few people need, closed until asked for | 28 |

| `Look` | Rest | Use |
|---|---|---|
| `Primary` | `accent` with `accent_ink` | the main action: at most one on a surface |
| `Secondary` | `control_fill`, a soft `button_stroke` edge | an ordinary action |
| `Quiet` | no fill, `text_muted` | Cancel, and an action beside a stronger one |
| `Danger` | no fill, `danger` | takes something away, but asks first or can be undone |
| `DangerFinal` | `danger_fill` with `danger_ink` | the last step of something that can't be undone |

Every test that draws a bar, panel, menu or question also checks that it has at most one `Primary`
button: painting a second one on the same surface fails the test.

**Rows.** The whole row is the button: nothing else in it can be pressed, and it has one name for a
screen reader, with its other words as its value. `lit` is the row the keyboard is on. A row that
can't be chosen now stays in its place with `why_not` where its second line was. Words that don't fit
end in an ellipsis and are said in full on hover; a row that shows them all has no tooltip.

A thing that needs buttons of its own is an `Entry` instead, and the row itself can't be pressed
([decision](decisions/2026-12-22-side-panels-and-rows-with-buttons.md)): its icon square, its name, what
it is below the name, and at most two buttons at the right, or a line of small ones below (`entry_buttons`)
when there are more. What it says never hides behind a tooltip. A question about one row (**Remove**,
then **Confirm remove**) is answered where the button was; one that needs a sentence takes the row's
place as a `floating::facts` box.

A `MenuRow` can stand for a colour (`dot`), be one of several (`chosen`, a check in the icon's place) or
be a checkbox (`ticked`). A menu's groups have a head (`StockUi::menu_head`) and a line between them, and
a row that is off says why on hover. A card's menu lists, in this order: save its result, what only this
kind of card can do, what every card can do, select, lay the selection out, and, under **Canvas**, what is about every card.

**A list with nothing to show** says which of three it is. `loading` draws grey bars as high as the
rows that will come, so that nothing jumps, and does not move. `empty` names what isn't there, says
what to do, and offers at most one button for it. `cant_load` says what couldn't be read and why,
with **Try again** where that can help and **Copy details** for the cause.

**egui's own buttons only get fewer.** `controls/bare_widgets.txt` holds how many bare buttons,
selectable labels and radio buttons each file of the shell still has, and a test fails when a file has
more, or has fewer than the list says ([decision](decisions/2026-12-22-rows-and-the-bare-widget-count.md)).
The list is empty now: the shell draws every button, row and choice itself, and `stock.rs` only gives egui's
text fields, numbers, checkboxes, choices and menus the shell's look.

Buttons that lie on a 3D model stand on a strip of `panel_fill` (`mesh_view.rs`): how the model is drawn at the bottom left, what makes a card
of the view at the bottom right. The list a parameter's fetched options open and the list of cards after `@` are menus:
`MenuRow`s in a menu's margins, as many as the window has the height for.

`pictures_of_the_controls` (an ignored test) draws all of them in every state in both themes:
`NODECRAFT_SHOTS=/tmp/pics cargo test -p nodecraft-ui-egui pictures_of -- --ignored`.

Control states:

| State | Buttons | Fields, checkboxes, choices | Painted controls (badges, thumbnails, noodles) |
|---|---|---|---|
| Rest | as its `Look` | `prompt_fill`, a 1-point `control_stroke` outline (≥ 3:1) | their own colour |
| Hovered | `control_fill_hover`; `accent_hover`; `danger_fill_hover` | the same outline | `theme::State::Hovered.tint`: lifted toward the text colour; thumbnails take `card_stroke_hover`; a noodle is drawn `wire_width_hover` (3) wide and brighter, with a pointing cursor, within its hit band |
| Pressed, or the chosen one | `control_fill_pressed`; `accent_pressed`; `danger_fill_pressed` | the same outline | lifted further |
| With the keyboard | the 2-point focus ring, 2 points outside | a 2-point `accent` outline | the focus ring |
| Off | the same shape, `text_off` words, and why on hover | the same | |
| Wrong | | a `danger` outline and the reason below, announced with the field | |

A resting button is told by its fill, so it never reads as a label; #1112's 3:1 outline stays on
everything that takes a value, where an empty box has nothing else to show it. egui's own quiet buttons
(selectable rows) stay frameless at rest by asking for it (`frame_when_inactive(false)`).

## Canvas interaction

| Input | Effect |
|---|---|
| Drag empty canvas (primary) or drag anywhere (middle or right button) | pan |
| Two-finger scroll / mouse wheel | pan the canvas (zoom about the pointer with *Scroll = Zoom*), over cards too. Scroll chains: the innermost region under the pointer that can still scroll that way takes what it can before reaching its limit, and the canvas takes the remainder. The chained regions are a multiline text field, a card's parameter body (outside the text field), a text card's answer and a text action's input/output preview rows; distances are in screen points, so content moves exactly with the finger at any zoom; a card with nothing to scroll, a body at its limit, and horizontal scroll over a vertical body all pan the canvas. A swipe belongs to where it started: one begun on the canvas keeps panning when the pointer crosses a card, until the gesture ends, and one begun on a panel stays off the canvas and the cards until it ends. Over anything that lies on top of the canvas (a docked or floating panel, a bar, a list, a notice) the wheel, a swipe and a pinch are that thing's alone: the canvas stays where it is, also when the panel is at its end or has nothing to scroll. A selected card's toolbar moves with its card and leaves them to the canvas |
| Pinch, or ⌘/Ctrl + scroll | zoom about the pointer (10%–400%), over the canvas and its cards |
| ⌘/Ctrl + `=` / `-` | zoom about the centre by 1.25× |
| ⌘/Ctrl + `0`, or click the zoom badge | 100%, centred on the cards |
| ⌘/Ctrl+F outside unrelated editors, popups and gestures | open/focus canvas search |
| Enter / Shift+Enter in search | next / previous result, wrapping after the scan completes |
| Escape in search | close search and retain selection |
| Shift+1 / Shift+2 outside editors and gestures | fit all / selected nodes |
| Shift+M, or **Show map** / **Hide map** in the zoom pill | open or close the map; it is closed at first and remembered |
| `H` outside text fields, popups, menus and gestures, and not a held-key repeat | hide or show the prompt overlays on media cards, for a clean board. Shift is allowed because that is how a capital is typed; any other modifier means another key. View state: the document, the revision and the undo history do not move, the card keeps its size, a text card's prompt stays because there it is the editor, and the letter stays with the field, menu or gesture that owns the keyboard |
| Click or primary-drag the minimap | center the canvas on that world point |
| Drag a card background | move through `node.move`, one undo step per gesture; click selects it |
| Click a card / Shift-click | select only it / add or remove it from the selection |
| Shift-drag empty canvas | box select: cards the box touches join the selection (live while dragging); Escape cancels the box |
| Click empty canvas, or Escape outside text fields | clear the selection (Escape closes an open menu or cancels a box select first) |
| ⌘/Ctrl+A outside text fields | select every node on the canvas |
| Drag from a card's `+` output | draw a noodle; compatible inputs get rings, and the card that would take it gets the outline of a selected one. The wire goes over the cards and under every bar and panel (`app/wiring_paint.rs`). Precise port hits keep priority. On the row of a free compatible input it goes to that one. Elsewhere inside a card, drop onto its first free compatible input (a list may append), or the nearest compatible occupied input if all are taken. Connect with `edge.connect`, or replace the old noodle atomically with `edge.rewire`. One undo restores the graph; one output can fan out to many inputs. Refused card/overlay drops preserve a picked-up wire; only empty canvas disconnects it. See the [slot rule](decisions/2026-10-27-body-drop-wiring.md) |
| Drag from a connected input | pick up its (last) noodle: drop it on another input to reroute (`edge.rewire`), or on empty canvas to disconnect |
| Drag from an unconnected input | compatible outputs get a ring. Drop on an output to connect, or on empty canvas to choose a compatible upstream node. Its output side lands at the drop point; creation and connection are one `node.create_connected` undo step. Escape cancels without editing |
| Escape while dragging a noodle | drop it without changing anything |
| Tab to a port, then Enter or Space | connect from the keyboard (#1109). Ports are focusable buttons named for screen readers, such as **Image output of Generate 1** or **Prompt input of Text 2, connected to Text 1**, with an `accent` focus ring. Enter or Space starts a pending connection and moves focus to the first port on screen that would accept it, drawn as a noodle with rings on every accepting port. Tab / Shift+Tab or the arrow keys cycle those ports, left to right then top to bottom, using the drag's rules: same modality, list into list, no loops, no duplicates. Enter or Space connects with `edge.connect`, or `edge.rewire` when it replaces a single input's noodle, one undo step each, and focus goes back to the starting port. An output starts a new noodle, a connected input picks up its last one to reroute it (the choice starts where it lands now), and an unconnected input chooses an upstream output. Escape cancels without editing and is consumed, so it clears no selection and reaches no other handler; a pointer press, a text field or menu taking the keyboard, or undo removing an end also cancels it. Like a drag, it reaches cards drawn on screen |
| Shift+Delete or Shift+Backspace on a focused port | remove its connection with `edge.disconnect`: an input's last noodle, or an output's only one (an output feeding several says to focus the input instead) |
| Click a noodle / Shift-click | select it / add or remove it; box select also takes noodles it crosses. Every noodle is also an AccessKit node named **Image from A to B · reference** (its media, cards and the input it lands on) and marked when selected, so screen readers can list connections (#1109) |
| Delete or Backspace outside text fields | delete the selected nodes, noodles and field in one undo step (`canvas.delete`; a deleted field's cards stay) |
| `T` / `I` / `V` / `A` / `R` (no modifier, outside text fields) | quick-add a Text / Image / Video / Audio / Router node centred under the pointer and select it (`node.create`, one undo step; a quick-added router carries text, since `node.create` sets no config). Keys come from each kind's `quick_add`, so new kinds bring their own |
| Double-click empty canvas | the quick-add palette (#1121): with nothing typed it lists Recent (the last five chosen; view state, gone on restart), node kinds by the media they make (Text, Image, Video, Audio, 3D, Document, Other), Actions, then Commands, under section heads. Typing ranks every entry together, best first, naming its section on the right. Each entry is a `ChoiceRow`: a tile with its sign in its modality's `wire_*` colour, its label, its shortcut at the right, and below the label a one-line summary from the kind's or command's `summary()`. It is `palette_width` wide. A command that can't run now is listed greyed after those that can, its `enabled` reason in place of the summary; ↵ or a click on it does nothing. ↑↓ move and keep the highlighted row in view, ↵ chooses, Escape or a click elsewhere closes; scrolling keeps the canvas fixed while this or the Turn into menu is open. It opens at the double-click, or upward from it when there's no room below, inside the window less `navigation_margin`. A kind is created where you double-clicked. **+ Add card** and ⌘/Ctrl+K (`view.palette`, outside text fields) open it centred, a fifth down the canvas, instead, and what is chosen goes to the free spot nearest there. See the [decision](decisions/2026-11-08-palette-sections-and-summaries.md) |
| ⌘/Ctrl+C, X, V outside text fields | copy / cut / paste the selected nodes and the noodles between them through the OS clipboard (versioned JSON, so another project or window can paste them); paste lands centred on the pointer with fresh ids and selects the result, one undo step (`canvas.paste`). Generation results are not copied. Plain text pastes as a Text node; recognized ComfyUI workflow JSON pastes as a workflow card after the server's nodes have been read, with the same validation as a file drop; a copied image pastes as an Image node at the pointer, with one undo step. Desktop pixels are read off the UI thread and encoded as PNG; browser PNG reads require clipboard permission. Copied native file references use the bounded file importer. Text editors keep ordinary paste; on the canvas typed native file references take precedence over their plain-text names (#319, #633) |
| ⌘/Ctrl+D outside text fields | duplicate the selection, offset 40 points |
| `F` (no modifier, outside text fields) | make a field: around the selected cards, which become its members, or an empty 320×240 zone at the pointer (`field.create`, one undo step). The zone takes in every selected card, including one added this frame. The new field is selected |
| Drag a field's header / its lower-right corner | move the field and every member (`field.move`) / resize the zone alone (`field.update`); one undo step on release, Escape cancels. Double-click the header to collapse or expand it. Shift-drag from a header or corner draws a box select, as anywhere else on the canvas |
| Right-click a field's header | rename, collapse or expand, fit to members, colour, or remove the field (its nodes stay) |
| Right-click a card → **Field** | move the selected nodes into a field, or take them out (`node.field_set`) |
| Right-click (or long-press) a card | menu: select the upstream / downstream chain of the selection, or all nodes of the card's kind; an unselected card becomes the selection first |
| Double-click the title | rename; Enter or blur commits, Escape cancels; empty restores the automatic title |
| **Reuse identical results** in a generation card's **Run settings** (the sliders icon under its prompt) | turns result reuse on or off for that card (`node.cache_set`, one undo step, saved with the project, #1059): on, a run whose inputs and settings match a result already made takes that result free instead of asking the model again; model cards start off. While it is on, the card says **Reuses identical results** above that row |
| Enter on a focused generation card, ⌘/Ctrl+Enter in its prompt, or its run button with the price | quote a run of that card (`run.quote`) and show its price, anything blocking it and any unknown part (a by-usage step whose provider can quote it is asked first, `run.estimate`, and the price shown again with its answer); **Generate for …** starts priced work (`run.start` with the quote's token and totals). When part of the price isn't known, **Stop at** takes the most the run may cost altogether (`stop_at`), filled in with what such jobs usually cost when the model was charged here before; the checkbox that accepts the unknown part stays. The confirmation counts cached reuse as **N reused, free**; with only cached results, it says results are used where needed, already-active results stay in place, and nothing generates. Its button is **Continue without generating**: `run.start` applies any needed cached results but does nothing when they are already active. Cancel or Escape starts nothing. An edit after the quote makes it stale: nothing starts until it is quoted again. If the start fails, the dialog offers only Close, since the host may have taken the run. F2 or double-click still renames a generation card |
| ⌘/Ctrl+Enter outside text fields, or **Run changed** in the palette | quote a run of every card that changed or hasn't run (`run.changed`, mode `pending`): each generation, action and technique card whose result is stale, part-made or missing, with the upstream it needs, in dependency order (notes, decks, routers, batches and sources have nothing to run). The confirmation, titled **Run changed**, names the cards that run (**Runs N cards: …**), the total, anything blocking it and any unknown part, as a card's own run does; **Run changed for …** starts exactly the quoted cards (`run.start`, mode `pending`), and Cancel or Escape starts nothing. A card with work between two cards of the run runs too, in order. Cards after a batch the run feeds wait for its results; the dialog says so, and the next ⌘/Ctrl+Enter runs them. A card still running from an earlier run keeps the start button off until it finishes, so nothing is charged twice. When everything is up to date it says **Nothing to run** and opens no dialog. A focused field keeps its own ⌘/Ctrl+Enter (a prompt quotes its card; multiline text commits), and the key yields to drags, open menus, the palette, panels, dialogs and the recovery question. Free actions still recompute on their own when their inputs change, without a quote (#965) |
| ⌘/Ctrl+Shift+Enter outside text fields or in a prompt, or **Run from here** in a card's menu, its **Run settings** or the palette | quote a run of the selected cards and everything after them that has to be made again (`run.from_here`, mode `from_here`), and confirm it as above. Nothing before them runs: the dialog names each result it reads that is out of date (**“Writer” is out of date. Its result is used as it is.**), and one that is missing blocks the start and is named, as every card with something else in the way is in this dialog, whichever run it is for ([decision](decisions/2026-12-24-bypassed-cards-and-run-from-here.md)) |
| ⌘/Ctrl+B outside text fields, **Bypass** / **Switch bypass off** in a card's menu or on its toolbar, or the palette | leave the selected cards out of runs, or put them back when all of them are bypassed (`node.bypass_set`, one undo step). What is wired into a bypassed card goes on past it, and it costs nothing. Offered on cards that make or change something ([decision](decisions/2026-12-24-bypassed-cards-and-run-from-here.md)) |
| **Run workflow** in the palette | the same, for the whole workflow (`run.workflow`, mode `workflow`): every generation and technique card, fresh or not, plus everything **Run changed** would run; a fresh action keeps its result. Never starts without the confirmation |
| Click a card's **Out of date** (shown when its result no longer matches its inputs) | quote a refresh of that card with whatever upstream is stale or missing (`run.quote`, mode `with_upstream`) and confirm it as above, in a dialog titled **Refresh** |
| Hover a card's **Can't check** (shown on the first checked card `canvas.stale` could not hash) | the tooltip says its inputs can't be checked, names the failing upstream card by its title (or the card itself), the error kind and the engine's reason, bounded to 512 bytes with control and bidirectional characters blanked, and how many more results can't be checked. It offers no refresh, since a run would fail the same way; **List stale results** gives the full report |
| Click **Queue** in the run bar (or **2 running**, **1 needs you**, which is the same button) | open the queue panel in the dock: every running and recent job with its card, provider and model, status, and price. **Cancel** stops a live job; **Retry** quotes a failed or cancelled card again like Generate; a card its run left out at the amount to stop at has **Continue with a higher limit** instead (on the card too), which quotes only what is missing, the items or variations its card lacks (a technique's card is quoted in full, and uses what was paid for; a row whose card is finished by now, and a card of which it isn't known what is missing have **Retry**, on the card **Try again**). Several such jobs of one card stand next to each other, and the last of them has the button for all. Both, and **Run again** after a stop, make only the variations a card lacks where that is known, and the price says how many and what stays; where a paid result of the card is still held, the price says that the run doesn't use it and may be charged again; a job held back by another run's jobs at the same provider says **Waiting for another run**; **Clear finished** forgets ended jobs. With two or more live, or one that something waits behind, **Cancel all** (`run.cancel_all`) stops them and what waits; the line under it says how many of them are already running and how many more are already stopping, which may still be billed, and how many waiting cards won't be sent. A running card's run button is a square that stops that card the same way; where the button takes no clicks (55 to 84 % zoom, or a hidden prompt block) the square is in the title row and the price stands alone: for that run nothing more of it is sent, nor any card that waits on it. Those cards read **Stopped** (why on the card), and in the queue **Stopped before it was sent**, **Not charged**. Jobs are listed under **Now**, **Needs you** (failed, held, to be continued, or perhaps billed) and **Finished** (also a failed one whose result was worked out live since, and that sent nothing), each row with a small picture of what that job made (not of what its card shows now) or its kind's icon. While a job can be stopped every row keeps room at its right for that button, so prices and statuses end at one edge, and the footer says what the session has spent. In a small window the panel keeps inside it: the line wraps and a long status takes its own line. A job's title shows its card. When a failure or a stop left cards after it waiting, **Retry and continue** quotes that card together with them. So is every card between two of those, also one that has its result again by now: it runs when what it is made from does or its result is out of date, and otherwise keeps what it has and costs nothing. A card bypassed since is left out; where the one that failed is bypassed itself, the button goes on with the others past it. Cards after a batch that this run feeds wait for the next one, and the price says how many ([decision](decisions/2026-12-24-cards-between-go-on-too.md)). It isn't offered while a result of theirs is held, once that result was kept, or when it would send another card again that may have been charged. A cancelled job never sent shows **Not charged**; one that may have reached the provider shows its estimate as its price and, below it, **cost unresolved**, and stands under **Needs you** until the charge is settled. Once a job ended, its price is what the spending log has: **0.35 USD charged** where the provider said so or a person confirmed it, with the estimate beside its status when it differs (**Done (est. 0.50 USD)**), and otherwise still **0.35 USD est.** A job its provider asks nothing for is **Free**. A row says each thing once: the price column how much, the status whether anybody knows that it was billed. Where the list holds others too, **All**, **Running**, **Failed** and **Unresolved** list some of the jobs; with more than one job, **Total** above them adds up the listed ones, each currency on its own and charged, estimated, running and unresolved amounts apart. The filter is view state, forgotten when the panel closes. Under the same head **N charges may have been billed** counts every open charge of the spending log, also of jobs that were cleared or ran before a restart, and **Review charges** opens the panel that settles them (`usage.unresolved`). A price that is the most the job can cost shows as **Up to 0.08 USD**, open or not. Cancel asks the provider to stop; if it refuses or doesn't answer, the job shows **Cancel refused** and is followed to its end, since it may still be billed. A paid result that couldn't be kept on its card (it didn't fit its ports, couldn't be converted, couldn't be recorded, or its provider cut it short) is **held** (#369): **Queue (N, M held)** counts them and the panel lists each with why, and **Keep result** (records it on its card; not called Retry, which on a failed job runs the card again), **Put on canvas** and **Discard**; none calls the provider again. With several, **Place all** (`run.held_place_all`) puts those of the open project on the canvas. What a card inside a technique made for a batch item that wasn't finished, or before its technique failed, is held too, with the items it is for: the technique's next run uses it where it asks for exactly the same (the price says so, the job reads **Paid before**, **Done with a held result**), and while one does it can't be kept, placed or discarded ([decision](decisions/2026-12-22-techniques-use-what-was-paid-for.md)). While 16 are held, new jobs that cost something are refused unsent. What a batch finished around a restart isn't held: it goes into a partial result of its card, unless that changed ([decision](decisions/2026-12-22-batch-items-return-after-restart.md)). The desktop app saves held results so they survive a restart (#614). A card says its own state in its title row, an icon and a word (**Waiting**, **42 %**, **Failed**), with the time left or why it failed and what can be done where its result goes ([decision](decisions/2026-12-22-a-cards-state-is-on-the-card.md)). Once earlier runs show how long a model usually takes, a running card says about how much is left. A failed job in the queue has **Show details**, which writes out its error and what the provider or tool said; a press on **Failed** in the card's title row, or on **Details** below it, opens the queue there. Below 55% zoom the state is an icon in the card's corner, with the same press |
| Click **Plugins** in the project menu | open the plugins panel (#172); in the browser it says packages last only for the session and can't run there (#823): every installed package with its version, state, licence, signer and grant. Type or **Choose…** a `.ncraft-plugin` file and **Check** it: a dry run shows who signed it (or that nobody did), its licence and the text of its licence and notice files, the IDs it adds and the capabilities and addresses it asks for (and, for an update, what is new), with nothing installed; **Install** or **Update** then imports it disabled. **Grant…** shows what a grant would allow, required capabilities ticked and fixed, optional ones to tick, before **Grant**; a data package says it needs none. **Enable**, **Disable**, **Revoke**, **Roll back to …** (a kept version, while disabled), **Uninstall** (asks to confirm) and **Remove unused versions** each dispatch one `plugins.*` command |
| `−` / `+` under a generation card's prompt | one variation fewer or more. How many images one request makes (the parameter tagged `generated_image_count`) and **Variations as cards** are in **Run settings** |
| Select one card | a toolbar above it with what acts on the card: **Expand** (it has an image), **Save result**, **Duplicate** (⌘/Ctrl+D), **Improve prompt** (a generation card), **Open as app** (a Technique card) and the card's menu. With several results **Save result** is a menu. A model that is switched off or about to be has a warning there that opens the model picker or its replacement |
| `⋯` in a card's title row or its toolbar | the menu a right-click on the card opens |
| **Tidy up all cards** in a card's menu or the palette | make every card as tall as what it shows and arrange them all for it, along their wires where there are any (`canvas.auto_format` with `card_layout: roomy`, one undo step). Each field keeps its cards: they are arranged inside it, its frame is fitted to them and it is placed as one. A card that can't be shown here goes along at the size of what stands in for it |
| Edit a parameter | schema-typed value through `node.param_set`; Enter or blur commits, ⌘/Ctrl+Enter for multiline text |
| ⌘/Ctrl+Z / ⌘/Ctrl+Shift+Z outside text fields | undo / redo document edits |

Shortcuts are spelled one way everywhere a person reads them (the palette, the Turn into menu,
tooltips, menus, notices and accessible names): `shortcut::format_shortcut` turns the engine's
`Command+Shift+Z` into `Shift+⌘Z` on macOS (Ctrl, Option, Shift, then ⌘; only ⌘ is a symbol,
the others are easier to read as words) and `Ctrl+Shift+Z` on Windows, Linux and other
browsers, in that fixed order. This page writes `⌘/Ctrl` for short; the UI never
shows that spelling (#1117).

egui's own keyboard UI zoom is turned off so these keys zoom the canvas only. Canvas keyboard
shortcuts yield to focused text fields. Invalid drops (different modality, a list into a single input, a node into itself, a loop, or a
second copy of an existing connection)
change nothing and say why in the notice. Selection is shell view state: it never changes the document
or the undo history, and ids of removed nodes drop out of it. Grabbing or right-clicking a card
that is already selected keeps the rest of the selection; dragging still moves only the grabbed card
(moving a group is a separate change). Invalid parameter drafts stay visible until corrected or
cancelled; changing another field does not discard them. Slider drags preview locally and commit
once on release. Titles default to the first nonempty prompt/text line, or the kind label, and are
clipped to 64 Unicode characters. Unknown node kinds retain their title and show an unavailable
message. Asset controls display/remove existing references; OS file drop and desktop clipboard image import create source nodes (#197, #63).

Fetched option pickers open at the current choice. Their filter matches labels and stored
values without editing the document, and shows progress while scanning a large list. Popup
width stays fixed and long rows truncate. Use default clears the stored override through the
same undoable parameter edit, including when the old value is no longer listed. Unknown lists
keep the editable text control and Refresh guidance. Reset is disabled without a stored override.

A generation card's first setting is its model. With none yet the row says **No model chosen**; only a
saved model the catalog no longer has is called unavailable. The row opens the model picker, and is
**Choose model…** or, once there is one, **Change model…** to a screen reader and on hover.

The model picker lists catalog models
under the names of their providers. It opens `model_picker_width` × `model_picker_height`, above the
map where the window has room for that, then at the size it was left, and its list takes the window's
height. A model is one `ObjectRow`: its name and what it is for, its rate and usual time at the right,
an outline and **In use** on the card's own. A click anywhere on the row chooses it. A rate that is
only the start of a price says "From", one that is a limit "Up to", and the unit is below the figure;
the words the provider's rate has in full are in the details. A LiteLLM model has its server's list price there,
with **listed** before the unit ("listed per 1M image tokens"), and the details give every rate after **Your LiteLLM
server's list price, not a quote**; without one it is **Usage based**. Under its provider's head a row doesn't
say the provider again, and its second line leaves out the model's name and ends where a phrase does; a
screen reader and the hover have all of it.

The **Model details** button in the header opens a pane under the list about the highlighted row: the
provider and the model's ID, the whole rate and the day it was checked, the description, limits and
what it takes. The highlight follows the pointer when it moves, and the keyboard.

Beside a provider's name stands **Ready**, or what is missing: **No key yet**, **No server yet**, **Not set up yet**. That
goes by the settings; no provider is asked.

**Ready | Fits | All** beside the search is on **Fits** each time the picker opens, unless **Ready** was chosen last in this window: that lists what
fits and belongs to a provider that is set up. **Fits** hides what can't be
chosen for the card: catalog models, server entries and imported workflows alike. A line below the
list says how many that are, and **Show why** there, or **All**, lists them switched off with the
reason in their second line. The other line says that rates are not a quote. In a window too low for
a footer both are the end of the list. The highlighted row, which Enter chooses, is scrolled into view
when the picker opens and after an arrow key, a search or a change of the filter.

After the catalog's ComfyUI cards it shows a section headed **From ComfyUI server "name"**
(#970). That section lists what the default server's last read reports, by type: checkpoints,
LoRAs, VAEs, text encoders, diffusion models and upscalers. Only Generate image cards show it.
The heading says the list comes from the server, not the catalog, and **Refresh** beside it
reads the server again. The open picker rebuilds the section, keeping the search text, the filter,
the details and the highlighted choice, when a read lands or the default server
changes; a list that can't be read says why under the heading, after an error sign. With
**All**, entries the app can't run are listed, switched off, with the reason on the
row. A runnable entry whose fit is a guess shows its warning instead of the workflow it runs
through. The arrow keys and Enter reach server rows as well as catalog models. A checkpoint on
the card that the server doesn't list shows as **Missing on the server**, in the `stale` token
colour, whatever the filter, and is never swapped for another. Choosing a checkpoint goes
through the usual review step, and the review names the checkpoint. **Imported ComfyUI
workflows** lists the document's image workflow cards by title. Choosing one places a copy
beside the card, `card_width + layout_gap` to its right, and leaves the card itself unchanged.

Router connection menus keep their upstream output shape: a list stays a list through a chain
of Routers, and several incoming values offer only consumers that accept a collection. A Router
without a resolved source explains what to connect before offering downstream node kinds. Model
choices and wired-mode controls follow the resolved sources too; inserting a Router does not
make an incompatible model available. These menus do not fetch additional parameter options.

Pointer targets are at least 24 × 24 screen points (#1114, WCAG 2.5.8): a noodle's hit band is
`noodle_hit` (12) either side of its line in screen points, whatever its painted width, and a card
under the pointer wins over a noodle; the words and icons for a card's state and presence avatars hit
in a `min_target` (24) square around their painted shape (`theme::at_least`), at any zoom. Ports already reach 26 points. A card's controls (a row is `body_size +
control_gap`, 19 world points) take clicks only while a row is at least `control_min_screen` (16)
points on screen, that is at or above `card::edit_min_zoom` (about 84%). Zoomed out further, down
to where the body hides (55%), they keep their look but are disabled: a click or drag on one goes
to the card, so it selects or moves it, the wheel pans the canvas, and hovering the body says
"Zoom in to edit, or use the inspector". The inspector edits the same parameters at full size at
any zoom. See [the decision](decisions/2026-12-18-card-controls-editing-zoom.md).

## Level of detail and performance

- **Frame budget (#65).** `cargo test -p nodecraft-ui-egui --release perf -- --ignored --nocapture`
  times frames over generated 200- and 1,000-node graphs (text sources and relays with a toggle,
  slider, choice and note, wired in rows, in a square grid) while panning at fixed zooms, sweeping
  zoom from 10% to 100% and back, and on the frame after an edit — a move, and (#556) a parameter
  change on a node that is not an action — with the pointer moving. It
  measures the egui pass (with AccessKit) plus tessellation at 1 and 2 pixels per point, not
  windowing, texture upload or GPU work. Selection, palette and clipboard interactions are not
  benchmark workloads. Historical observations on an Apple M3 Pro, 2026-10-17: 200 nodes stayed under
  2 ms mean (worst frame 6.8 ms, in the 2× zoom sweep); 1,000 nodes with 736 cards on screen panned
  at 4.3 ms mean and the worst sweep frame was 10.6 ms. These are historical CPU-side samples,
  not current frame-time or native 60 fps guarantees; rerun the command for current edit timings.
  The run found one hotspot, fixed: every edit made the schema cache
  rescan all entries per visible card (O(visible²), 10.2 ms after an edit at 1,000 nodes); it
  now keeps a running byte total and a shared-descriptor index. Live recompute (#88) later made
  every edit plan each action node alone, rebuilding the planner graph per node (O(nodes²), 284 ms
  after an edit at 1,000 nodes); one walk now decides for all of them, the project is copied only
  when a cached result applies, and a settled canvas skips the look entirely for moves and
  grouping (#549). In PR #551's pre-merge measurement (landed as `9867f144`), Apple M3 Pro,
  2026-10-21, load average about 18: 2.3 ms after `node.move` at 200 nodes and 7.8 ms at
  1,000, against 1.7 and 5.4 ms panning. These are CPU egui preparation plus tessellation,
  **not** presented frames; the move takes the settled-layout fast path and this busy-machine
  result is not a quiet remeasurement of full parameter-edit planning. The independent desktop
  presented-frame measurement used to close #65 is in [performance.md](performance.md#the-60-fps-criterion).
  Title font sizes still change with every zoom step (a new glyph size per frame in a sweep);
  snapping them to a few sizes is the next lever if sweeps get heavier.
- **The frame after a parameter edit (#556).** A parameter edit changes what an action reads, so
  nothing skips it, and #556 adds it to that command: `node.param_set` on the text source at the
  head of a row of the same generated graphs, at the same 10% zoom and in the same span (the egui
  pass with AccessKit plus tessellation; the edit itself is untimed, dispatched just before the
  frame it is measured in), with a move loop from the same process printed beside it. These are
  load-condition numbers, not quiet-machine measurements: five runs on an Apple M3 Pro, 12 CPUs,
  2026-10-21, at load average 12-15. The least-contended of them, at 1 pixel per point: 2.27 ms after a move and 4.95 ms after a parameter edit at 200 nodes, 7.97 and
  22.93 ms at 1,000; the median of the five is the same 2.27 against 5.14, and 9.31 against 27.03
  ms. At 2 pixels that same run reads 2.18 against 4.97 and 8.02 against 22.30 ms. The moves took
  no live look at all and the edits one per frame, which is the difference the pair is measuring:
  the edit costs about 2× a move at 200 nodes and about 3× at 1,000. The gap grows with node count
  because the edit runs the O(nodes) `live_actions::pending` path that a move skips. The move half
  also lands on the #549 line above, 2.3 and 7.8 ms, within 0.2 ms, which is what makes the two
  worth reading together. #203's first 1-pixel-per-point replay run, 1.85 ms (200 nodes) and 6.21 ms
  (1,000 nodes), is a set of **release-mode move frames**, not `node.param_set` frames: its 60-frame
  "after an edit" loop dispatched `node.move` on successive nodes. Its grid shape, 10% zoom,
  moving pointer, egui-plus-tessellation span and pixels-per-point settings match the present
  move control, but the parameter-edit command and live-recompute work are different. Neither
  a quiet parameter-edit result nor these loaded runs can be interpreted as a before/after
  regression against #203's *parameter-edit* baseline, because #203 has no parameter-edit run. The #203
  report also did not record its macOS version or 1/5/15-minute load averages, preventing a
  load-matched historical comparison. A quiet re-measure is tracked in #743. The spread matters
  as much as the figures: runs taken earlier the same day, while other builds held the load
  average at 40-55, came out up to 3× worse
  (a 1,000-node pan read 9.4 ms in one and 27.7 ms in the other). Pass `--test-threads=1` when
  rerunning, or the ignored cases share the machine with each other on top of everything else.
- Grid dots keep a fixed screen size. When zooming out would put them closer than 12 points, the
  grid skips every other dot (`canvas::grid_step`), so it never turns into a haze; at most 120,000
  dots are drawn per frame, and they are tiny squares (4 vertices) rather than circles.
- Card text is laid out at whole-point sizes so continuous zooming doesn't rasterise a new glyph
  size every frame. Below 55% zoom a card is a poster (`card/poster.rs`): its picture over all of it, or
  else its sign and whether it has a result, with its name in 11-point letters at its foot. Below 22% there
  are no letters, only the picture or the colour of what the card makes.
- Icons on the canvas are rasterised at steps of √2, not at every zoom (`Icon::paint`), so that zooming doesn't
  make a texture per frame.
- Cards outside the viewport are not painted.

## A card as an object

From 55 % zoom up a card is one solid object: its title row, `card_head` over a hairline, then its ports and
what it holds on `card_fill`, with two shadows under all of it. `card::world_rect` is the whole card. It
begins `card_lift` (18) above the node's saved position, so go through `card::place` and `card::position`.
Further out it is a poster. See the decisions on
[the object](decisions/2026-12-22-a-card-is-one-object.md) and
[its ports](decisions/2026-12-22-ports-sit-in-rows.md).

- **Title row.** A tile with the icon of what the card makes, in that type's colour (actions show sliders;
  Elements, Techniques, exports, folders and decks have an icon of their own), then the title as it is
  written. Its accessible name is **Rename** and that title. The row is a part of the card: click it to
  select, drag it to move, right-click it for the menu, double-click it to rename.
- **Ports.** Under the title a row for each, 24 high: inputs on the left, outputs on the right of the same
  rows (`card/ports.rs`). A row has the port's name, `text` when it is wired and `text_muted` when it isn't,
  and beside an input what is wired to it: up to three 20-point pictures and "+2" for the rest, or the name
  of the card it comes from. The dot sits on the card's edge in a half-round recess in the canvas's colour,
  filled when wired and a ring when not, 4 points longer where a port takes several. An output opens to a
  `+` under the pointer, with the focus, while it is dragged and while its card is selected. Nothing but the
  order of the ports decides where they are (`noodle::anchor`). A card without ports, such as a note, has no
  row for them: what it holds begins under its title.
- **How a wire bends.** It leaves and arrives sideways, by half the sideways distance between its ends and at
  least 60 canvas points, but never by more than half the way between them (`noodle::bezier`). So a wire just
  pulled out, or between cards side by side, is as short as the way it goes and has no hook. A wire being
  dragged, a finished one and what a click hits all go by that one curve.
- **Wires beside a selection.** While something is selected, the wires that touch it keep their colour and the
  others stand back to `wire_rest` of it. With nothing selected all are alike.
- **The current.** While a card's job runs, a short light runs along the wires into it: three lines of 46, 30
  and 14 points that end together, at 30, 55 and 100 % of `current`, as wide as a wire under the pointer. It
  moves on screen at the same speed at any zoom, and on a short wire it pauses rather than flickers. Below 55 % zoom
  a card is a poster, which says how far it is by itself.
- **The order of a list** is a number on each of its wires, near the input or in the middle of a short one.
  Between cards too close for it the number is there under the pointer and while another is dragged, so that it
  never covers a port.
- **State.** What is said about a card stands at the right end of the title row, an icon in the state's
  colour and a word, and its detail where the result goes; nothing stands under a card
  ([decision](decisions/2026-12-22-a-cards-state-is-on-the-card.md)). `app/card_states.rs` works it out
  and `card/states.rs` draws it:

  | State | Title row | Where the result goes |
  |---|---|---|
  | Waiting | clock, **Waiting** | why |
  | Running | a ring that fills, **42 %** or **Running** | the picture the job sends, how long it still takes, a 4-point bar |
  | Done | check, **Done in 14 s**, for three seconds | the result |
  | Out of date | arrow, **Out of date**; click it to refresh | the old result, undimmed, and what changed |
  | Mask image changed | warning, or an error where nothing runs until it is settled; click it for the mask editor | the old result |
  | Can't check | warning, **Can't check**, the reason on hover | the old result |
  | Failed | error, **Failed**; click it for the details | the cause, what it cost, **Try again**, **Details** |
  | Stopped | square, **Stopped** | what it cost as far as known, **Run again** |
  | A paid result waits | wallet, **Needs you**; click it for the queue | **Keep result**, **Details** |
  | What a technique's next run uses waits, after a restart | wallet, **Needs you**; click it for the queue | **Run again**, **Details** |

  The first that holds has its word, the others are icons. **Not saved** and **Bypassed** stand there too
  (`title::state`) and are part of the accessible name. While a card runs its run button is the stop button,
  with what the run was admitted at; a card without one, or too far out to press it, has a square in the
  title row.
- **Several results** are a chip on the result, "2 of 3" with an arrow either side (`card/results.rs`). Press
  the number for all of them, in one row under the picture and as wide as it, with **Details**
  ([Result details](#result-details)), **Choose** ([going on with several](#going-on-with-several-results)) and
  **Clear**; ← and → step through them while the card has the focus. **One result** has an icon there instead (`Icon::History`), which
  opens what can be done with it. The chip never makes a card taller: it stands on the picture, beside the time
  of a sound, or, where a card has neither, on its first row of ports without an output (`layout::Chips`).
- **A sound** says how long it is beside its waveform, and how far it has played while it plays.
- **On a picture** a chip is `chip_fill` with `chip_text`, 24 high, and stands on the picture itself; without
  one it looks like the card's controls.
- **Far out** (below 55 %) the state is its icon on a 20-point disc in the corner and 3 points of progress
  along the top; below 22 % a 2-point outline for what failed or needs attention. The disc covers nothing
  that is written: on a poster too low for both, the sign or the words under it are left out. A bypassed card has
  the bypass icon there.
- **Selected.** An `accent` ring 2 screen points wide (`selection_ring`), outside the card and touching it, so
  it covers nothing. The keyboard's focus ring stands off, outside that one. Ports are painted over both.
- **Under the pointer** the edge fades to `card_stroke_hover`, and stays while the pointer is over anything
  the card holds.
- **On top.** Selecting a card brings it to the front, once. It stays there when it is let go, until another
  one is selected. Clicks, wire drops and running pictures all go by that same order.
- **What it holds**, under its ports, 8 points from the edge, or down to 4 on a card so low that a setting would be cut off (`card/layout.rs` shares out the height a card has;
  what is left over goes to the picture or the prompt, and room too small for a picture is left out):
  - **The slot:** the picture, clip, sound, answer or 3D view on `prompt_fill`, whole and never cropped; beside
    a picture of another shape that ground has a third of the picture's average colour in it, and a hairline
    (`card_edge`) ends a white or black one; while
    there is none, the icon of its type and a few words. What is missing is said there too, such as a file
    that isn't found. An empty Folder card has its **Import folder…** button there; a filled one names the folder
    in a row with **Import again…**.
    A Deck card's place is as tall as its first three slides side by side with how many there are under them.
  - **Settings,** a row each: the model first, then the kind's parameters from its schema. Where they scroll,
    the bar stands in the card's margin and the rows stay as wide as they are. A slider's whole
    row is the slider, and where its mark meets the name or the number only its two ends are drawn; double-click it, or press Enter on it, to type the number. What is typed stays in the
    row until it is a value the setting takes, with what is wrong below the rows.
  - **The prompt,** and in the same block a row with what changes a run: the aspect ratio, the variations,
    **Run settings** (which mode the wiring chooses, how many images each request makes, reuse, and what had no
    room here), and the run button. All of them have room beside every usual price, **Price not known** too.
    Beside a longer one the variations go into **Run settings** first and the aspect ratio next; the price is
    never cut. **Run settings** opens over that row, else under it, else beside the card, and scrolls where
    it must, so that it stays inside the canvas and the price in sight (`card/popover.rs`).
    What a run does that isn't seen
    there is said above the row: that no mode takes what is wired in, the variations where their counter had no room, several images for each request, reused results, one seed for all variations,
    Elements and mentions. Where the price isn't known, so is what there is to go by: **Last run cost 0.0412 USD**
    ("at least" where not every job said), and **List price 30.00 USD per 1M image tokens** from a LiteLLM server.
    The button still says **Price not known**. A card whose price is known never says them, not even while it is
    worked out again after an edit: its height stays.
- **The price** on the run button is the one the confirmation will ask for, and says how
  sure it is: **0.04 USD est.**, **up to 0.08 USD**, **0.04 USD so far**, **Free**, or **Price not known**.
  **Free** is said wherever a price is, in **Run changed**, the question and the queue as well, and only where the whole price is known to be nothing.
  While the card runs it is what that whole run was admitted at, in the same words. It comes from the local quote behind
  `run.quote`, for what the button would run and as if its provider were set up already, never from
  `run.estimate`, which sends inputs to a provider. Nothing stands there
  until it is known. Only cards in sight at 55 % and more are priced, the selected one first, one a frame,
  once the project has been left alone for 250 ms. Pressing the button still quotes again and asks, unless
  [Start without asking](#settings) covers it. See [the decision](decisions/2026-12-22-the-price-on-a-card.md).
- **Bypassed.** The only card that is see-through: a dashed outline (`bypass_dash`), no fill and no shadow, an
  outlined tile, muted words but for **Bypassed** itself, a picture at 40 % (`bypass_picture`), and dots (`bypass_dots`) in the type's
  colour from each wired input to the output it is passed to, along the margin. Ports and controls keep
  their full strength and still work, but for the run button: the card has **Not run** where its price was. Where it
  has nothing to pass on it says **Nothing to pass on**, what is missing and **Switch bypass off**, and the card that
  waits for it says **No input**. The minimap draws it as an outline. See
  [the decision](decisions/2026-12-24-bypassed-cards-and-run-from-here.md).

## Review corrections for graph cards

Unfocused text fields show a preview of at most 256 characters. The complete graph Value is
retained, and the full editor/draft is created only when the user focuses a field. Cancelled or
pristine blurred editors return to previews. Validated instance descriptors and visibility are
cached lazily for visible nodes per session revision; idle frames borrow supplied/default values.
Static descriptors share one Arc, and dynamic descriptors plus visibility entries share a 16 MiB
aggregate view-cache budget with least-recently-used eviction. Culled nodes allocate no schema cache. Four near-1MiB prompts
have a warm-idle regression and manual release benchmark. A separate exact-1MiB case proves that
focus/cancel never truncates the unseen tail. Card motion previews in view state and dispatches
one node.move on release, avoiding full-document work for each pointer sample.

Cards have accessible names and focusable Rename actions; F2 or Enter on a focused card/title
opens its title editor. Titles use the first nonblank line, trim whitespace and display an
ellipsis. A whitespace-only explicit title restores the automatic title. Overview labels use a
9-point minimum screen size, and below 55% zoom a poster, on which only the name and the state take clicks, replaces the body. AccessKit control rectangles are
tested at 2x; LOD/culling tests assert that hidden controls expose no input nodes.

Sliders defer typed changes until Enter/blur and commit pointer drafts on release. Optional
numeric bounds use text editors instead of invented slider ranges; signed/unsigned integers and
seeds stay exact decimal values and obey schema steps/maxima. Parameter descriptions become
label tooltips. Validation uses byte limits; over-limit multibyte drafts show an explicit byte
limit error and remain editable rather than truncating persisted content.

Undo/redo uses command shortcut metadata (including Ctrl+Y), and does not erase invalid or dirty
drafts. Escape belongs to the active editor even when egui drops focus first. A dirty field or
title hidden by zoom/culling remains a draft, with a visible **Not saved** beside the title and explicit discard
action. Hidden conditional fields keep their draft and suppress unresolvable field errors; the
same notice offers a way to discard. These drafts are not silently committed during rendering.

New sizing tokens cover preview length, editor rows, title minimum size and handle hit/stroke
sizes. The home bounds are computed only for startup/reset.

## Discussion markers

Discussion bubbles stay 30 screen points at every zoom, with a 6-point tail, 3-point active ring
inset, 6-point corner radius and 12-point gap from node decorations. Open bubbles use primary text
as fill with canvas-colour count text; resolved bubbles use panel fill, a primary-text outline and
checkmark. The active bubble adds a second outline. The local Show resolved checkbox explicitly
uses the primary-text stroke for both its unchecked boundary and checked glyph in both themes.
Comments is in the rail, below Search. Its discussion panel stands in the [dock](#the-frame), like any other, and never lies over the map or the tag panel, which is at the left. Node-attached markers overlapping a card or its output handle are displayed to the card's right with the bubble's ring and gap outside the actual bounds. At viewport edges, projected markers try the left, above or below the card while keeping their full ring reachable and clear of both port-hit strips. A viewport-filling card can use a safe interior position; if no safe position fits, protecting wire interaction takes priority over pin visibility. New node-attached anchors use zoom-independent world offsets, and markers follow live field-drag previews. Existing safe off-card offsets and free-canvas pins stay where placed. These display adjustments never rewrite stored anchors. Minimap admission uses the discussion panel's actual painted bounds, so unused space below a short panel remains interactive. A selected marker behind the Comments panel moves beside it with a leader; its stored anchor stays fixed. Pin dragging retains that display offset through the gesture, so release publishes only the actual world-space drag delta.

## Minimap and fit navigation

**The zoom pill** (`shell::zoom_pill`) is at the lower right of the canvas, left of a dock beside it: Show
map or Hide map, Fit all, Fit selected, and the zoom, which goes back to 100 % and is named "100%". It
is 36 high (`zoom_pill_height`) and 160 wide (`zoom_pill_width`), 12 points from the edges, 8 in a
short window.

**The map** is closed until it is opened, with the pill, Shift+M or the palette. It opens above the pill,
200 × 120 (`minimap_width`, `minimap_height`), and shows the actual card bodies in the colour of what
each gives, the selected ones with an edge in `accent`, and the part of the canvas in the window. Whether it is
open is a setting of this installation (`[canvas] minimap` in `config.toml`, `nodecraft.minimap` in the
browser's `localStorage`) and stays when another project is opened. Pan and zoom are view state of this
session. None of it is project data or an undo entry.

A canvas under `minimap_hide_height` (480) high or 424 wide has no room for the map: the pill leaves out
its button, and Shift+M still records the choice for when the window grows. In the smallest windows
(`Room::Tiny`) there is no pill either, and Fit all, Fit selected and Zoom to 100 % are in the project
menu. Pill and map go while an open panel reaches into their room, because it fills the window or a person moved it
there: they are drawn over panels and would take the clicks meant for its last button. The
shortcuts for zoom and Fit work meanwhile.

Fit resolves actual instance geometry for every node, including offscreen nodes, and includes titles,
unsaved labels and handles. Every instance hook and node payload is checked; identical borrowed descriptors share successful
validation within a refresh, while owned dynamic descriptors validate individually. Startup/reset
uses the same geometry path. Only lightweight rectangles survive between document revisions.
Fit all frames what the map draws: a collapsed field counts as its header, not its hidden
cards (#739), and with only collapsed fields on the canvas it fits their headers.
Unknown kinds and failed instance/schema admission use the complete painted placeholder, which
remains navigable. Invalid payloads or unavailable/nonfinite geometry disable Fit all; Fit selected
requires valid geometry for every selected node. This navigation fallback does not provide
authoritative layout geometry. Empty sets and invalid/tiny viewports cannot fit.
Fit reserves the space of the bars at the top, the rail at the left, a dock beside the canvas and the strip of the pill and the map
(`usable_canvas`), so fitted cards are never under floating chrome; a window too short for that
gives back the bars' space first. A canvas opens at 100% with its cards in the middle, moved down
when the topmost one would sit under the bars and there is room below. Placing from the Techniques,
Elements and library panels, and pasting without a pointer, use the same uncovered middle. Cards
added without pointing at a place (**+ Add card**, ⌘/Ctrl+K, Import folder, the panels) go to the
free spot nearest it, `layout_gap` from every card, to the right and below first, and the view moves
only if that is outside it (`app::free_spot`, [decision](decisions/2026-12-22-free-spot-placement.md)). Fit
clamps zoom to 10%–400%. When widely spread nodes cannot
all fit at 10%, it centers them at minimum zoom and reports that limitation.

Minimap gestures own the pointer through release even outside the map, with a frozen transform
(so the target cannot chase the changing viewport), and suppress Delete, Backspace, Undo and Redo
until the release frame has finished. A fresh press still admits ordinary undo/deletion before
deciding minimap ownership. Clipboard copy/cut/paste/duplicate and quick-add
yield from the initial map press through release, including keys in the same input frame and a
pointer outside the map. Rejected shortcuts remain unconsumed. The initial primary-press position
decides ownership even when later motion crosses the map boundary in that frame. If a frame batches
several primary presses, its first press decides; a later visibility shortcut cannot retrospectively
acquire that press. Map input cannot start a canvas gesture beneath it, interrupt a card, box, pan
or discussion-pin gesture, or act through a popup or active text editor. A cancelled discussion-pin
gesture keeps ownership until release. Admission refused before a same-frame cancellation stays
refused until a fresh press.

The `canvas.fit_all`, `canvas.fit_selection`, `canvas.minimap_toggle`,
`canvas.prompt_overlays_toggle` and `canvas.pan_to` commands use the engine service path. Live hosts use `NodeCraftApp::dispatch_navigation(ctx, id,
params)` (and `navigation_enabled`) to compute current geometry, selection and focus, temporarily
install the capability, dispatch, restore prior resources and apply the intent immediately. A raw
headless Session has no live capability and returns Unsupported. Existing services/resources are
preserved. The older 100% reset button and shortcut retain their existing view-only path.

The quick-add palette also offers enabled navigation commands that need no parameters, including
Fit all cards, Fit selected cards, Toggle minimap and Toggle prompt overlays. Its search field lends focus only to these palette
choices; other editors, popups and active gestures still prevent navigation. Choosing a row
releases the palette query and uses the same live command bridge, without editing the project or
its undo history. **Search canvas**, **Open tag filter** and **Show discussions** are offered and run the same way. Commands requiring coordinates, such as Pan to world point, remain absent. One
that can't run now, such as Fit selected cards with nothing selected, is listed greyed with its
reason (#1121).

## Canvas search

Search opens from the rail's Search button or ⌘/Ctrl+F. It matches complete stored node titles,
Text values throughout parameter/configuration lists, and the linked tag title. Automatic prompt
labels match through their full stored prompt/text, including tails beyond the card preview.
When the card uses a kind-label fallback, search uses the same checked instance label. Unavailable
kinds still match their stored title/text; their automatic fallback is “Unknown card.” Model
matching currently means persisted textual identifiers/configuration. Catalog display labels and
unstored schema defaults are not indexed; catalog integration can add verified labels later.

Matching is literal and case insensitive through Rust Unicode scalar lowercase expansion, including
İ→i plus combining dot and final sigma ς→σ. It is not regex, locale-dependent matching, Unicode normalization or full
case folding (ß does not become ss). Each field is independent. Leading/trailing Unicode whitespace
in the query is ignored; an empty query returns no matches and leaves selection alone. Queries
above 1024 UTF-8 bytes are rejected with an error; a bounded editor draft permits displaying and
correcting that error instead of accepting a silently truncated query.

Scanning borrows text, keeps a UTF-8 cursor plus small KMP state, and charges at most 512 KiB of source
text and 16384 structural/path work units per frame. Empty/nested values count too. A chunk boundary
never loses a partial match. Results retain at most one NodeId per actual validated canvas node,
ordered by NodeId, without a truncated result list or full-prompt lowercase copies. Revisions,
canvas changes and queries restart the scan; unchanged idle frames do not scan. The existing
geometry refresh also retains one fallback label per node (at most 256 bytes each, at most 2.56 MB
of label bytes under today's graph node cap, plus map overhead); descriptor validation precedes
copying, borrowed validation is shared and owned descriptors are not retained. Queries do no
instance resolution. Startup/reset shares this cache.

The box stands beside the rail, below the bars: one field with a search sign (its accessible name is
"Search canvas"), then **Previous**, **Next** and **Close search** as icons, and below the field how far
the search is and how many cards match. Its status is a polite
AccessKit live region; unchanged frames retain unchanged accessibility data. Typing is accepted before
Enter in the same frame. While incomplete, one generation-tagged next/previous request waits for
the complete list; another request replaces it, so wrapping cannot use partial or old results.
Query changes select/frame the first result after completion; document edits keep the current ID
when it still matches and clear it otherwise, without moving the camera or replacing selection.
A document revision cancels pending navigation from the interrupted scan. Next/previous wrap deterministically. Closing cancels deferred framing and
retains the query and document selection. No matches leave the previous selection unchanged.

Framing preserves zoom when the complete card fits, panning only as needed; otherwise it zooms out.
It uses actual instance card/title/handle bounds, reserves both overlays, selects the result
in view state and reports minimum-zoom or unavailable-geometry limitations. The search input alone
has a focus exemption for framing. Opening yields to unrelated node editors so ⌘/Ctrl+F cannot
blur-commit a dirty title/parameter. Popups and existing gestures retain ownership. Search Escape
is consumed before canvas selection Escape, including egui's early focus-loss transition.

`canvas.search_open`, `canvas.search_query`, `canvas.search_next`, `canvas.search_previous` and
`canvas.search_close` share the engine service path. Live callers use
`NodeCraftApp::dispatch_search(ctx,id,params)` / `search_enabled`; state changes apply immediately,
scans progress on rendered frames, and queued framing waits for completion and input availability.
Scoped capabilities restore prior resources on errors/success and preserve unrelated services.
Raw headless Session calls are Unsupported. Search creates no document revisions, undo entries or
events, with one exception: stepping to a card inside a collapsed field expands that field first, as
one `field.update` undo step (which, like any edit, clears redo). If the field can't be expanded,
its header is selected and framed and a notice says the match is inside. Search width 420, expanded height 128 and collapsed width 130 points are theme tokens.

### How tall a card is

`card/layout.rs` works out a card's height from the document alone: its ports, its settings, its prompt and
the *stored* size of its picture. A picture that hasn't loaded, the zoom or a draft never changes it, so
everything that asks (drawing, the map, arranging, dropping a wire) gets one answer. What a card shows for a
moment, such as an error or what a run says, may make it up to 56 points taller, downwards.

| It holds | Its place (**slot**) |
|---|---|
| a picture or clip | its own shape across the card, 72 to 380 high; beyond that it has bars beside it |
| nothing yet, on a card that makes a picture | the shape its ratio or size setting asks for, so the first result changes nothing |
| nothing yet, on an action | the shape of the picture wired into it |
| a sound | 56 |
| text | what it has, 3 to 14 lines; longer text scrolls |
| a 3D model, a PDF page | 3:2, the page |

A canvas says how much of that its cards may take (`Canvas::card_layout`):

- **Roomy**, for every new canvas. All of it; more than 12 settings scroll.
- **Compact**, for a canvas saved before there was a choice. No card reaches lower than it did when the
  canvas was arranged, and one with nothing to show has no place for it. The slot gives way first, down to 120, then the prompt, then the settings scroll.
  A starter template saved that way is arranged for roomy cards as it is added.

`canvas.set_card_layout` changes it, and **Tidy up all cards** changes it and moves the cards apart. Commands
that stack cards without knowing how tall they are use the distances in `engine::card_layout_cmds`.

### Format selection

The selection bar (beside the project bar, or below it where there is no room) and the selected-card
context menu, which is the only place in the smallest windows, offer **Grid** and **Dependency order**.
Both dispatch `canvas.auto_format` and move selected nodes in one undo step; unselected nodes
and edges stay fixed. Fit selected remains a separate view command. No layout shortcut is
reserved. Finish an editor or gesture before opening Format; dirty hidden drafts remain drafts.

Actual resolved instance sizes include the clipped title/UNSAVED line and output handle stroke
at reference zoom 1.0. Unavailable instances retain navigation placeholders, but lack the checked
logical sizes required for layout; formatting rejects the whole selection atomically.
Persistent positions are independent of camera zoom. Auto-format uses `layout_gap` (64 world points). Outer cell origins and spans deliberately align to an **8-world-point lattice**;
this is the layout policy for stable repeated formatting, not coordinate clamping. Positive
left/top insets are added to each cell origin to position the body. Body positions outside the
canvas coordinate domain reject the entire action. Grid defaults to ceil(sqrt(selection count));
programmatic callers can supply columns. Dependency order ranks the whole DAG, including paths
through unselected nodes, then places selected ranks in left-to-right columns. When every node of the
canvas is arranged, a field and its nodes are placed as one block; a smaller selection leaves fields where
they are. It does not move
unselected obstacles or promise optimal edge crossings. Reapplication with unchanged selection,
logical extents and topology is a no-op, including after camera zoom changes and at large legal coordinates.
Grid ordering groups connected positive vertical-overlap intervals, then orders each group by
left edge and stable node ID. A tall card can bridge an overlap chain; touching boundaries start
a separate row. The output lattice does not define input row membership.
Enabled checks perform bounded structural admission without arranging, ranking the DAG or cloning
the project. A final output-coordinate or transaction error can still reject dispatch atomically.
Unavailable toolbar primary clicks are consumed by a one-pass, exact-focus and topmost-layer
capability before widgets render; keyboard, scroll, other buttons and popup owners remain active.

### Shared parameters

With two or more cards of one kind selected, **Shared parameters** (a sheet calls it **Row settings**) shows what
they have in common in the rows the cards themselves use (`card::shared`), the model by its name. At the right of
each row a button puts the default back for all of them; it is off while none of them has set anything. In a low
window how many are selected stands beside the title, and the panel scrolls as a whole.
Where they differ the row says **Mixed**: a choice offers its list, a switch **On for all** and **Off for all**, and
anything typed **Edit for all…**, which starts empty and goes back to Mixed with Escape.

### Colour tags

Colour tags use `Tokens::tag_colors` (eight named palette entries), `tag_marker_width`, `tag_panel_width`, `tag_panel_height` and `tag_row_height`. Dark and light colors are deliberately distinct; unknown/missing palette identifiers use `text_muted`. A marker before the card's tile, in its title row, identifies the tag independently of the selected border; zoomed out it is in the card's corner. Filter matches use the existing accent token plus dashed inset corners, while nonmatches use the quiet panel stroke without fading text. Selected-card borders remain intact. A row of a tag list is a checkbox, the tag's colour and its title; the end of its ID is shown only where another tag has the same title, and its accessible name always has the whole ID. Definition controls are on the row’s context menu, which the row's tooltip says. From top to bottom the tag filter has its title and Close, a `search_field`, the tags with their card counts muted at the right, Untagged between two rules, and a row with the match position, Previous match, Next match and Clear, which stays in sight below a long list (in a very low window all of it scrolls). Behavior, command inventory and persistence compatibility are specified in [color-tags.md](color-tags.md).

### Presence

Other people in a shared project (#120) are drawn in `Tokens::presence_colors` (eight per
palette, picked by their place in the room), above the cards and clipped to the canvas: a pointer
`presence_pointer` tall, outlined `presence_outline` in `presence_ink`, with a pill holding their name in `presence_ink`, and a `presence_ring`
outline round each card they have selected, its title row with it. Their initials sit beside the Share chip, each a
`presence_avatar` circle; hovering one says who and what they may do, and clicking it opens their
canvas centred on their pointer. The Share panel's **People** lists the same circles with each person's role. Nobody is drawn while the connection is being made again, and
nothing is said about where you are while a private canvas is open.

### Fields

Fields (#66) draw on the canvas layer, under the noodles and cards, in their palette colour
(`Tokens::tag_color`) at `field_fill_opacity` (0.10, doubled for the header band). The header is
`field_header_height` (32) tall, or taller at low zoom so its title stays readable: an arrow that says
whether it is open, its name, and how many cards it has, muted; the selected
field's outline uses `accent`. `F` pads the selection by `field_padding` (32) plus the header;
a resize stops at `field_min_width` × `field_min_height` (160 × 96). Membership is explicit:
moving a card over a zone doesn't join it. A collapsed field shows only its header: members
aren't drawn, select-all and box select skip them, and their noodles end at the header. Search
and tag navigation that land on a hidden member expand its field first (one `field.update` undo
step), then select and frame the card. Member counts and the hidden set are worked out once per
document revision, not per frame. The minimap likewise draws the header (in `panel_stroke`) and
not the members.

## Clipboard admission and placement

Copy projects only retained node fields and inner edges; generation history and active results
never enter the clipboard projection. The borrowed projection is checked before constructing
owned nodes: the clipboard envelope is at most 16 MiB encoded JSON, and the eventual command is
at most 1 MiB of logical key/string bytes and 16,384 JSON values under the shared depth rules.
Selections beyond those limits are refused with an instruction to copy fewer cards.

Cut first checks the actual registered paste against a privately staged post-delete document.
The delete commits through ordinary graph/history/recovery admission only after that roundtrip
passes, then the app queues the copied text. This validates the captured post-delete proposal;
a subsequent Paste remaps IDs and placement against its current document and revision. It does
not guarantee acceptance by arbitrary extensions for every future paste proposal. A failed append
can require recovery repair while preserving the live document and history. This cannot acknowledge
delivery by the OS clipboard; undo remains available after a successful Cut. Command/kind extensions keep the existing trusted
pure-description contract; this is not a sandbox for arbitrary native callback side effects.

Media references require actual immutable destination bytes even when project UUIDs match.
Already-present bytes may be used across different UUIDs; the clipboard transfers no assets.
The existing format checks known MIME signatures and declared image width/height. Unknown
signatures remain availability-only; duration/audio/page metadata remains advisory.

Busy editors, Search, palettes, menus, the keys panel and active canvas/minimap gestures yield
before copying Paste text. For an idle canvas, only the final Paste event in one platform input
is copied; an oversized final event cannot fall back to an earlier paste. Fresh minimap primary
press ownership uses the first press position and the same frozen admission as later capture,
including movement outside the map within that input. Ignored events remain unconsumed.

Pastes over the minimap or its toolbar use the unobscured canvas center; ordinary canvas pointers
retain their target. No finite unobscured region means refusal. Both node groups and plain Text
use actual admitted instance body geometry, including renderer placeholder refusal. Duplicate
uses the `duplicate_offset` theme token in world coordinates.

Browser file acquisition expires after ten seconds on the next executing frame. Escape cancels
an active browser drop when another editor or canvas gesture does not own it. Owned FileReaders
are aborted on cancellation, document replacement or timeout; late permission results cannot add
nodes. A still-open clipboard permission request remains the only request until it settles, so
repeated paste does not accumulate prompts. A browser drop retains at most 32 files, 16 MiB per
file and 48 MiB of Rust byte buffers. These bounds exclude browser-owned buffers and synchronous
engine decoding. Clipboard and drop delivery capture session identity, revision, canvas and
placement, then invoke the same engine importer once; one undo removes the batch.

## PDF reader

The PDF reader (#590) is a window over one PDF: thumbnails `reader_thumb_width` (112 screen points)
wide on the left, the page on the right, zoomed from 50% to 400%. The tools are one row of shared controls; where they don't fit with their words, those that make
cards are icons. In a short window (`floating::roomy`) the tools scroll away with the page, and which pages a card reads is chosen from
a menu in their row, so that the page is in sight as soon as the reader opens; in a narrow one the thumbnails
go. A thumbnail has the room its page's shape needs. Pages have a 1-point edge so a white
page shows on a light window; the current thumbnail has an outline in the accent colour that stands off it, and its number under it. Dragging over the page selects a rectangle drawn with `marquee_fill` and
`marquee_stroke`, the canvas's box-select tokens; "New Text card from selection" reads the text inside it.

## Agent sidebar

The agent sidebar (#114, Cmd+/ or the last button of the rail) is a right panel that opens `agent_width` (360 screen points) wide;
the canvas takes the rest of the window. Its left edge drags it between `agent_min_width` (280
points) and `agent_max_fraction` (half) of the window, so a small window keeps half its width for
the canvas (#1115); the sidebar never goes below its minimum. Its header shows the mode (Assist or
Auto, `segmented`) and icons for Settings and Clear, then says what that mode does, the model, and
what auto mode has accepted of its budget; notices are inline errors. Where the model's price isn't known a line
says that what the chat costs isn't in Spending (#1264). What the person asked stands in
a `floating::facts` box, what the agent says doesn't. The message and what waits for a yes stay at the
bottom; in a sidebar lower than `agent_roomy_height` (560) only the message does, one line high, and the
rest scrolls: down to the question, or to the start of the settings while they are open. While steps wait for a yes
the settings fold away and keep what was typed, and the list goes to the first of them, which **Approve next** runs. In a low sidebar
its answers stand right under that step, before the other ones, **Approve all** under the last one, and what is mentioned is left out of the message until they are given. Steps waiting
for approval say in words what they would do, a line each: cards by name, values before and after,
files, what a run runs and its price. Lines that remove or replace something come first, after a red
sign; all parameters are under Details. Several steps are approved together or one at a time
(Approve all, Approve next), or declined; where the three have no room side by side **Decline** goes on a line of its own ([decision](decisions/2026-12-22-agent-approval-words.md)). Esc or
Cancel, beside Send, stops the agent while it works or waits.

## Local text action previews

Join text, Template, Split text, Replace text and other Action descriptors with only Text
outputs show their computed output and connected inputs on the card. The output is called
**Result** (with its port where there are several) and each input **Input 1** and its source, or by its port
where a kind has more than one; routers retain the planner's feed ordering. The preview reads existing
results, and refreshes its cached summaries only after document changes. An older result is
labelled updating while the next live computation runs.

The two sections together reserve twice `card_preview_height` (2 × 180 points), independent of
result content. Each summary is limited to `preview_chars` (256 characters) and three displayed
lines; a virtualized list scrolls longer input collections. Empty text/list placeholders differ
from a missing output. A card with neither a result nor a wire says only what to connect first, in the
middle; otherwise a missing connection is said in its row, muted, and an action's error in the theme's
`danger` colour. When a run fails the last value and the chip for the results stay. Fixing a parameter or input removes its obsolete error.

Each available value has an Expand action. Its modal lays out at most the first 64 KiB of text,
cut at a Unicode character boundary. A notice gives the displayed and retained byte counts;
Copy full text copies the retained value on demand, within the inspector's 8 MiB/16,384-value
limit, without editing the project. Escape or
Close text preview dismisses it; canvas shortcuts wait while it is open. Both themes use the
existing prompt/text/spacing tokens, and local previews follow the ordinary small-zoom body
threshold. Cache admission limits and rationale are in the
[decision](decisions/2026-10-26-local-text-previews.md).

## The frame

Everything around the canvas has one place (#956, [decision](decisions/2026-12-23-one-frame-around-the-canvas.md)).
Bars float over the canvas, 12 points from the window's edge and from each other:

| Piece | Where | Holds |
|---|---|---|
| Project bar | top left, 44 high | the app's mark, the project's name, whether it is saved, **Read-only** in `stale` when its file can't be written (the tooltip and the menu say why and what to do), how full its storage is once that matters; it opens the project menu |
| Tag chip | beside it, while a tag filter is active | how many cards match, and the way to clear the filter |
| Selection bar | beside that, or below where there is no room, while several cards are selected | Format selection |
| Rail | left, 48 wide, buttons 36 | `+` (the only lit one), Search, Techniques, Elements, Canvases, Comments, and below a line the Agent where the host has one |
| Run bar | top right, 44 high | who else is here, Queue, Share, **Run changed** with its price |
| Dock | right, below the run bar, 360 wide | one panel at a time |
| Zoom pill, and the map above it | bottom right of the canvas, 36 high | the map, Fit, the zoom ([above](#minimap-and-fit-navigation)) |
| Notices | bottom centre, at most 420 wide | what just happened ([Notices](#notices)) |

**One source of geometry.** `shell::Frame::lay` in
[`crates/ui-egui/src/app/shell.rs`](../crates/ui-egui/src/app/shell.rs) works out where each piece is
from the window's size and how wide the pieces want to be. The pieces are drawn there, panels
(`floating_bounds`), the free canvas (`usable_canvas`) and a sheet's table start at its `content`, and nothing
else keeps a position. A new piece goes in there and into `Frame::pieces`; the tests in
`shell/tests.rs` then check it against every other at 1440 × 900, 1000 × 700 and 640 × 400, from 80 % to
200 %. `shell::bar` draws the surface.

**Small windows** (`shell::Room`): under 720 wide or 480 high, margins are 8, bars 36 high, the rail 40
wide with buttons of 32, and the chip shows only its number; "Saved" goes, "Not saved" and "Read-only" stay. Under
480 wide or 320 high (640 × 400 at 200 %) the project bar is its mark and arrow, with a dot for
unsaved work and an amber one for a read-only file and for storage, the rail is only its `+`, at the bottom left, and the rest of the rail is in the
project menu. The run bar says less where it has less room (`run_bar::Fold`): the people go
first, then words become icons with a number, then Run changed its icon and price, then what has nothing to
tell moves into the project menu. Where even that is too wide, the tag chip becomes its sign alone (the panel
it opens clears the filter), then what runs and what waits are signs without numbers, and at last Run
changed is its price alone. The numbers are still in each button's accessible value. Every step keeps the price.

| Window | What gives way |
|---|---|
| 1000 × 700 | nothing: a dock of 360 leaves 616 of canvas |
| 640 × 400 | words, people and "Saved"; a panel fills the window under the bars |
| 320 × 200 (640 × 400 at 200 %) | the name and the rail but for `+`; a panel fills the window, and `+` goes while one does |

In a window under 320 high a panel's padding is 8 and its header 32, and Shared parameters and the tag filter scroll
as a whole, so that a panel is never taller than its place, even with notices below it.
`shell/whole_tests.rs` opens each kind of panel in 1440 × 900, 1000 × 700 and 640 × 400 at 80 to 200 % with everything
there can be at once: a long name, a filter, seven people, a running job, a held paid result and three
notices. No two pieces may touch, and the job, the result and the price have to be in sight and on top. It
also opens every full-window editor over the frame.

**The run bar** (`shell::run_bar`). Queue says what is under way ("2 running", with a ring that fills as
far as the jobs are) and, in amber, what waits for the person: paid results without a card and charges
nobody has settled ("1 needs you"). The spending log says which charges those are (`shell::open_charges`), not the
queue's rows: one stays after **Clear finished** and after a restart, and goes when it is settled. A job that
wasn't sent, or that a provider refused without taking anything, isn't counted; it stands in the queue as failed, **Not charged**. A job that never had a price has
no charge in the log, so its row speaks for it until it is cleared. The browser can't settle charges, so there the rows decide.
These signs stay in the bar at every size, one alone too; where the bar gives up its other entries, the project
menu also lists Queue and says it in words. **Run changed** runs what is out of
date on this canvas, as `run.changed`, with the same confirmation as ever. The price on it comes from the local
read-only quote (`run_cmds::quote_ahead`), never from `run.estimate`, which sends inputs to providers;
`price_cache` keeps it, the same one the prices on the cards come from, asks for it once the document has rested, and the confirmation quotes again. It is
off, and says why, when everything is up to date or the canvas can't be run; a text still being written counts as a change. A sheet has its own way
to run and the bar leaves it out there.

**The dock** (`shell::dock`). The panels that the bars, the rail and the project menu open share one place. Opening one closes the
one before as its close button would, so drafts stay by each panel's own rule. From 720 wide it stands
beside the canvas: its left edge drags between 320 and 480 (`dock_min_width`, `dock_max_width`),
always leaving `dock_canvas_width` (200) of canvas, and closing it gives the room back. In a smaller window it fills
what the bars and the rail leave. Dragging a panel by its header takes it out; it then floats by the
rules below, and **Dock panel** in its header puts it back. What stands at the top for a selection (the bar for several
cards, Shared parameters) stands beside the dock and never moves it. Comments can't be taken out. The keyboard goes into a
panel that was opened with it and back to the button when the panel closes. The agent is the app's own side
panel and stands beside the dock. A new panel becomes one more `Dockable` and an `Entry` that opens it.

**Names.** `shell::entries` lists everything the frame opens, once, whatever place each has. An
entry's name is what a screen reader hears and never changes with its place: the project bar's is
**File**, with "Untitled, not saved" as its value. In the rail, which shows icons only, the tooltip stands to the right with
the name, the keys and what it is for. Tests open an entry by its name with `topbar_tests::open_entry`, which looks in the
menus too, so an entry can move without them. The palette has every entry as well, as a `view.*`
command (`engine::shell_view_cmds`): it opens a panel and never closes one, and is there only in a
host that has the panel. The agent belongs to the app around the shell, so its button only asks:
`take_agent_toggle`, `set_agent_open`.

Pressing an entry that is off, or that waits for a text editor or a gesture to finish, leaves the editor its
focus. The project bar commits the editor and opens. Tab goes through the project bar, the chip, the rail and the run
bar, skipping what is off. A sheet shows the same frame without the chip and with `+` off.

**The project menu** opens 4 points below the bar, `project_menu_width` (272) wide, in rows of
`controls::MenuRow`: a column for the icon is always kept, so the words start in one line, and an entry
without a sign of its own (Save as…) has none rather than another's. Its groups: New project, Open…, Open recent ▸
(the recent projects, each with Remove, then Clear recent projects); Save, Save as…, Versions…, Copies and
backups ▸ (Save a copy…, Save workflow results…, Import folder…, Project storage…, Back up…, Restore a backup…, Recovery
copies…: what is needed rarely, so that the menu fits a window 720 high); Budgets, Spending, API
keys, ComfyUI, Providers (browser), Automation, Plugins, Settings; Tag filter, Appearance ▸, Help ▸ (Keyboard shortcuts, Copy
diagnostics…, whose text is shown in a panel and copied from there, and Open log folder). In the smallest windows the rail's entries stand
before the third group, and the zoom pill's below Tag filter. Shortcuts show on the right as this platform spells them, and in each entry's
accessible name ("Open… (Ctrl+O)"). The entries run the same flows as the shortcuts and the palette
(`file.new`, `file.open`, `file.save`, `file.save_as`, the results save, the folder import, opening a recent
project). An entry that can't run now stays listed, disabled, and says why on hover; without project
storage the reason also heads the menu, with Focus the other window when another window owns
storage. Open recent and Appearance are the same rows with a chevron (`stock::submenu`); Appearance checks the
theme and motion in use and has the three steps of the interface size, the quick way to three of the
[settings](#settings). The menu and its lists scroll in a short window, and a list never rises over the bar the menu hangs from. It closes on Escape, when an entry is chosen, or
on a click outside, which never reaches the canvas (a click on another entry of the bars or a panel's control still acts). The
browser's menu has New project, Open…, Save, Save as…, Versions…, Copies and backups ▸ (Save workflow results… and Project storage…) and everything from the third group on, with the
same rules: while it is open the canvas gets no keys or clicks.

**New project** (#1226; the menu, the palette, Cmd/Ctrl+N) puts what a first start shows in place of the open project. In the
browser that key opens a window before the page hears of it, so no key is shown there. A saved project goes
without a question, and so does a new one nobody touched. Unsaved changes are asked about: **Save**, **Cancel** and, apart from
them, **Discard**; the browser, which can't save on the way, offers **Discard and start new** and **Cancel**. While the project
is shared live it always asks, since a new one ends that here. The question also says how many jobs still run and how many
results are held for this project, and how to get them. It stays when results or others' edits come in, and
says that they are among what Discard would lose. Without a question, a notice says the same about jobs and results
afterwards. Unapplied field edits, an unapplied shader, a Technique being filled in and a file operation under way hold it
back, as they do Open, Open recent, a kept version opened as a copy, **Open the project** after restoring a backup, and Reload; for the shader and
the Technique the notice has a button that goes there. A Technique whose canvas was removed can't be shown: that notice has
**Discard it**, and nothing is let go without it. A project opened from a file or as a copy that was held back is offered again
once nothing holds it any more: that notice has **Open the project** (or **Open the copy**) and stays until it is taken or dismissed. In the browser this is looked at again when the chosen file arrives. Workflow results
or a card's export being saved to a folder or a ZIP go on to the end; any other export stops and says so, as when a project is opened.

### Canvases panel

The project's canvases and Batch Generate sheets in one list (#1226), from the rail or **Canvases** in the palette, which
also finds it as "Sheets". **New canvas** and **New sheet** at the top make one, open it and put its name in a field to type
over. A row (`bar_height`) has the kind's icon, the name and how many cards or rows it holds; the open one is lit and says
**Current**. They stand by name as people count ("Shot 2" before "Shot 10"); published Technique versions aren't listed. Choosing
a row opens it, where it was last looked at while the project is open, and closes the panel. The **…** at its end, or a right click, has **Rename** (F2 on the row), **Duplicate** and
**Remove**, each off with its reason when it can't be done. A name is typed in the row: Enter or leaving the field keeps it,
Escape doesn't. Nothing is asked before a removal, since one undo step brings all of it back: the notice has **Undo**, as
it has after a copy, and that button never takes back anything else. If the open canvas goes, the window shows another.
The person's own undo opens it again; when someone else brings it back, or something is being typed or edited, the view
stays and a notice says so and offers **Open**. With more than eight there is a line to find one,
which has the keyboard when the panel opens; Enter opens the first match. Only the rows in view are drawn.

**Recovery copies** (from the project menu, under Copies and backups, or the palette; desktop only) is a question listing every copy of
unsaved work kept from sessions that ended unexpectedly, the last changed first: the project file's name or
the title, when it was last changed, how many unsaved changes it holds, its size, whether the project file
is newer, and the cards of its first canvas drawn as plain blocks. What a copy holds is read on a thread
of its own, so the rows fill in one by one. Each has Open as copy, Show in folder and Delete…, which asks in the row. The
startup question has "See 2 other copies…" beside Recover while there are others: the list then takes
its place, the project stays held, and closing the list asks again. Opening a copy from there answers the
question and leaves the work it was about under Recovery copies; a copy that doesn't open brings
the question back, unless it is the one asked about, which then stays in the list until the next start asks
again. The window says that a copy opened this way stays, also once what it opened is saved. It opens without project storage too, where copies can only be deleted: with every slot
taken, that is what lets the next launch keep its work. The browser asks about its slots one at a time instead.

**Back up** (from the project menu, under Copies and backups, or the palette; desktop only) asks what goes into the backup (this
project, the libraries) and for a passphrase, entered twice, before it asks for the file. The keyboard
starts in the passphrase. Without one the dialog says that anyone who has the file can read it. The
button stays disabled until something is chosen and the passphrases are long enough and the same;
Enter does no more than the button. Writing goes on in the background as an export does.
**Restore a backup** asks for the file first, then for its passphrase, the project's folder and whether
to add to the libraries. A wrong passphrase is said under its field. While it restores a dialog shows
the progress and Cancel, which leaves nothing behind; at the end it lists what was added and what
wasn't, with **Open the project**. See [the format](backup-format.md).

**Project storage** (from the project menu, under Copies and backups until it matters, or the palette) shows how much of its limits the project and
its recovery copy use, each as a line over a bar. From 80% a line and its bar turn `stale`, the project bar
and a row in the menu itself show "83% full" in amber, File says it in its accessible name ("File (storage 83% full)"), and the window
title says the same. **Remove unused media…** lets go of what only undo keeps; it asks in the panel
itself, saying what is removed and that undo can't reach past it, and only a click answers. While a
run is in progress the button is disabled, since the run may still need that media. A run the project
has no room for says so in its confirmation, which offers **Project storage…** in place of a start
button; **Change budgets…** shows only when a budget refuses the run.

**Versions** (from the project menu or the palette, in the dock) keeps the project as it is under a name, and lists
what was kept, newest first, with its date and number of cards. Choosing one shows what changed
since, card by card, and offers **Restore** (one undoable step, which keeps the project as it was as
a version first), **Open as copy** (asks about unsaved changes as Open does, and leaves this
project's file alone), Rename… and Delete…, which asks in the panel. Below them **Earlier saves** lists
what the project's file held before each of its last saves, each with Open as copy; it shows only once
something was saved over. Choosing Save in that question never drops the earlier save that was chosen,
and an opened copy is unsaved work from the start: opening something else, or leaving the browser tab,
asks, and quitting keeps it for the next start. See the decisions on [named versions](decisions/2026-12-22-named-versions.md) and
[earlier saves](decisions/2026-12-22-earlier-saves.md).

**Tag filter** opens the tag panel below the bars, and closes it again. While a filter is active its chip
stands beside the project bar, named "Tag filter (3 matches)"; its cross clears the filter. Sharing status is
available on Share's tooltip. While a project is shared, its panel has, in this order: **People**, **Links**, **What
others see** and **Your other devices** (the join link), with Stop sharing in the footer; a window that joined has
only what its role may do, and **Leave**. The first link's form is open from the start, since inviting someone is what the
panel is for; it offers to edit, for 7 days. Rows are `controls::Entry`, six of each until **Show all**. A question
that Enter doesn't answer comes before revoking a link, removing someone, stopping while links exist, showing others a private canvas (also
by undo or redo), and keeping one private in a window that joined. The editors that fill the window can't ask over themselves, so such an
undo isn't taken there, and a notice says to take it on the canvas. See the [decision](decisions/2026-12-24-share-links-in-the-panel.md). For a project that was
shared before, the panel offers Resume sharing beside New room, or says why this isn't the file to
go back with. The end of a joined session, and
closing its window, ask in a centred question whether to keep a copy. See the
[layout and ownership decision](decisions/2026-10-27-unified-top-bar.md) and the
[small-window decision](decisions/2026-11-08-small-window-layout.md).

### A sheet

A sheet (`app/sheet_view.rs`) takes the frame's `content`, less the window's margin: beside the rail, below the bars, and never
under either. At its top is one row, `control_height` high, and below it the rows.

**One row of tools** (`sheet_view/header.rs`). From the left: the sheet's name, how many rows there are, and what can be
done with the selected ones; at the right end the filters, **Table** or **Grid**, **Add row**, **More sheet tools** and the run. The run is the row's one
`Primary`: **Run all**, or **Run 2 selected** while rows are selected; the other of the two is in the menu. Every tool is either
in the row or in the menu, never in both and never cut off. `Plan::of` decides it from measured widths, in one order: with
everything in words; else the tools as icons, where an icon says enough; else the least wanted go to the menu. **Add row** and the
filter go last. So a wider window never shows less. A new tool is one more `Tool` with its place in `Now::wanted`, and has
its name, its hint and its reason for being off in one place for both.

**The rows** (`sheet_view/table.rs`). What picks a row, moves it and runs it stands at the left and stays there when the rest is
scrolled sideways, so the buttons are never behind an edge or the rail. What the columns leave goes to the status, a third of it until
a held row fits on one line, and to the prompt; in a
narrow table the result loses its picture before anything has to scroll. A prompt shows two lines and an ellipsis, and all of itself, to scroll,
while it is typed in. It stands on `card_fill` with an edge in `button_stroke`, as a result still to come does, so that both show on a light canvas. Model and aspect are `Quiet` until the pointer or the keyboard is on them, so a table of them doesn't read as
a wall of boxes. A selected row has `control_fill_hover` and a bar in `accent` at its left edge. How a row went is a sign and
two short lines; the sentence is the tooltip. In the grid, a row that was run more than once has the way to its other results on
the picture, so that every tile has its number and prompt below.

**Row settings** opens at the right, below the tools; the table ends beside it where that leaves it six columns, and otherwise
goes under it. **Rows from a template** opens between the tools and the rows, and has the sheet to itself in a window too low for
both. An empty sheet says so and offers **Add row**, **From template** and **From a table…**, side by side or, where there is no room
for that, under each other.

**Rows from a table** (`sheet_view/import.rs`) is a question. It opens for cells pasted while no field has the keyboard, for one
`.csv`, `.tsv` or `.tab` file dropped on the sheet, and for a file chosen with **From a table…** (or with Open files while a sheet is
open). In a field, pasted text goes into the field. The dialog shows, from the top: what is read and how large it is; what separates the
columns; whether the first row is headings; on an empty sheet, what the rows make; the template, if the prompts come from one; every
column with its first values and the place it goes to; what can't be used, each with its row, column and reason; and the first rows as
they will be. The columns are guessed from their headings, and a place takes one column; one that a person placed or left out stays so while
the table is split the same way. The template of the last row is offered unless a column brings prompts of its own. **Add 12 rows** says how many are added, in one
undo step; the rows that can't be used are left out, and a notice says so afterwards. The title and the answers stay in sight while the rest
scrolls; the smallest windows scroll all of it. A press beside the dialog doesn't close it. A large table is read by a worker, and
**Cancel** ends the wait. Files named in cells are never opened; a note says how to bring them. Nothing runs.

`sheet_tests/place.rs` checks all of this in windows from 1440 × 900 to 320 × 200 and at 200 %.

### App mode

A Technique as a form (`app/app_mode/view.rs`) has the whole window, in three parts with a hairline between them. At the top: its
name, version and title, **Undo** and **Redo** (`Quiet`) and **Done**. In the middle one column, `app_form_width` (640) wide, that scrolls: the
description, what is wrong with its settings, **Inputs**, **Settings**, **Result** and **Results**, each under a `section_head`. At the bottom,
always in sight: how its run stands, the price, and **Run**, the only `Primary`. In a window narrower than the form, how the run stands is a line
above the price. A window twice as wide as the form or wider has the form at the left, three quarters of its width, and the results in the rest;
each scrolls by itself, and the price and **Run** stay below the form.

An input's name has at its right that it still holds the Technique's example, or **Use the example** once it doesn't. Text is a field
(`card::words`), and a setting is the row a card has for it (`card::setting`) with **Reset** after it; what is wrong with something typed is said
below its field. Pictures in tiles go through `card::show_tile_image`, which keeps their corners inside the tile's. Notices stand above the bottom
line, never over the price.

**Result** (`app/app_mode/view/stage.rs`) is one place for what a run does and what it made, from top to bottom:

- What the run does now, with **Stop**, or how it ended and what to do next, in the words its card has (`card::states`). An older result stays
  below it and is said to be older; what a run made before it failed or was stopped is said to be what it did finish.
  Beside a paid result that waits to be kept, it is said to be another one; beside what the next run uses, to be made without it. A run that
  stopped at its limit has **Continue with a higher limit** here too, and its price is asked over the form.
- Which result this is, when there are several, and whether it is the one in use.
- Its pieces, when it has more than one: all outputs, and every item of a batch. **‹** and **›** go through them, and the tiles between go to one.
  Tiles this small show a sign in place of a word that wouldn't fit. A window without room for them has only the arrows.
- The piece itself, as large as the window allows: a picture, a video or a sound with the card's own players, a 3D model to turn, the first page of
  a PDF, or a text to scroll, select and copy. Only the first 64 KiB of a text are laid out, and it says so. What can't be shown says why and what
  to do; a missing FFmpeg offers **Set up media tools…**.
- What can be done with it: **Use this result**, **View larger** or **Read**, **Export…**, **Copy**, **Send to canvas**, **Details**, **Export all…**.

**Results** has every result as a tile, the newest first, with a check mark on the one in use. A press on a tile only looks at that result; **Use this
result** is what changes the project. A tile shows a picture, the start of a text or a word such as "Sound", never a file type.

The viewer, the PDF reader, Details and Settings open over the form (`app/app_mode/over.rs`, `floating::raise`), one at a time. Escape closes what is
on top, then the form. The form has one player of its own (`app_mode::PLAYER`): what plays ends when another piece or result is
shown, when a run begins and when the form closes, and what played on the canvas ends when the form opens.

By keyboard, Tab goes through all of it and scrolls to what it is on; the arrow keys scroll a long text and turn a model, and **+** and **−** bring
a model nearer.

### Layers, slides, the timeline and a mask

The Layer Editor, a deck's slides, the Timeline editor and the mask editor have the whole window and one frame (`app/editor_frame.rs`), so that what
is learned in one holds in the others:

- **One row at the top** (`editor_frame::head`): what is edited and the card's name; the tools that add or change something, in groups;
  at the right what is done with the whole (**Export**, **Present**), then **Undo**, **Redo** (`Quiet`) and **Done**, which stand at the
  same place in all of them (a mask's says **Close**, since an edit may still be wanted). There is no `Primary` but a mask's **Create edit**,
  which puts a card on the canvas: nothing here runs or costs anything. What is wrong with a clip is a line below it. A message floats
  over what is edited, below this row (`editor_frame::notices`), as it does over the canvas, and is said only there; a menu or a question
  in front of the editor stays in front of it.
- What **adds** something is in that row. What **orders or removes** the picked thing is a small tool at the head of its list, under the
  name it always had (**Raise**, **Up**, **Earlier**), and says on hover why it is off.
- **Lists at the left, settings at the right**, the picture or the tracks between them on `canvas_bg`, from edge to edge. Settings are rows
  that fill their column; the scroll bar stands in its margin, so a row keeps its width.
- **A narrow window** cuts nothing off. In the row at the top the tools at the right lose their words first, then the others from the last
  one on; then the last ones go to **More tools**. Where the lists, the picture and the settings have no room beside each other, one
  column with tabs is left beside the picture, and in the smallest windows the picture is a tab too. A column with a field that is still being
  typed in stays until the field has let go. A tool that takes away or keeps something says so in one row with short words there
  (**Keep**, **Fit**), under its full name to a screen reader.
- **A line over a picture** (a guide, the outline and handles of what is picked, a clip's place in the frame) is `accent` with
  `accent_ink` around it (`editor_frame::traced`), so that it shows on any picture in both themes. The picked slide has the ring
  every picked picture has: `selection_ring` in `accent`, `focus_ring_gap` away from its edge.
- A font from a file is the last row of a text's **Font** menu; the fonts a card holds are listed under **Fonts**.
- Escape in an open menu closes the menu, and nothing else.

Each lane of the timeline starts with its name, or with its sign alone where there is little room. A clip has the colour of its wire at `tile_tint`, its
name along the top and its picture under it; a fade is a shaded corner below the name, and a line at the bottom says how far a clip crosses into the next. In a
lane too low for two lines the shade of a fade has no edge, which would go through the name. Where the lanes would leave the picture above them less than 72 points, it
is a tab of its own, **Preview**, and the lanes have all the height. The ruler is
a slider named **Playhead**: press or drag it, or move it by one frame of the output with the arrow keys.

In a mask, **Brush** and **Eraser** are in the row (`Does::Be`: the one in use has a button's ground), beside **Undo stroke** and **Clear**, so that they are
in reach while the picture is a tab. The settings are the stroke's size and hardness, what counts as painted, how far the canvas is expanded, and at
the end the change: its words, the model and **Create edit**. That the image changed under the strokes is a line under the row, with its answers.

## Starter templates in the Techniques panel

The Starter templates section (#953, #954) says in a note what a template is, then offers
**Update templates** (`templates.update`) and, quieter, **Clear downloaded** (`templates.clear_cache`,
disabled until something is downloaded, and asked about first). Below them one status line
(`controls::standing`) says what the last update did ("Using
the bundled templates…", "2 templates were downloaded and verified.", how many were rejected or
left for the next update), or "Updating templates…" after a clock while one runs; Update is
disabled meanwhile. A damaged cache shows one inline error beginning "Template cache:" with the
first problem and a count of the rest. Windows that can't download (the CLI has no panel; a host
without the fetch service) disable Update and say "Bundled templates only". Nothing in the panel
touches the network until Update is pressed.

## Publishing a Technique

**Publish as Technique…** stands in a card's menu (for the selection), in the palette and in the
Techniques panel (both for the selection when it has two or more cards, else for the whole canvas). It opens
one floating panel (`app/publish_technique.rs`) that `technique.draft` has filled in, so that **Publish**
can be the first click. It floats like the other tools opened for cards, above the middle of the canvas and
clear of the bars, the rail and the dock, and never has the dock itself: opening the queue or the API keys would close
it, and the draft with it. Opened from the Techniques panel it stands beside that; where the dock has the whole
window it takes its place.

- **Name** and **What it does**, then **Inputs**, **Outputs** and **Settings**, each a section head with one
  sentence that says what it means for the person who uses the Technique later. Each row has the
  picture or kind of its card (`object_picture`), its name to edit, and in a line below what it is and
  what is on the card now ("Text · for example “Lisbon”"). **Say what … is for** opens a line for a
  description, which the app's form shows. **Take out** removes a row; **Add an input**, **Add an output** and
  **Add a setting** (grouped by card) list what else there is and bring a removed row back as it was.
- `technique.check` runs again whenever the draft, the document, the model catalog or a provider changes. What it finds stands
  below the field it is about; an input or a setting none of the outputs is made from says so and is left
  out. A row whose card has to be put right has **Show the card** below what is wrong. A setting on a choice its
  provider switched off (#1221) is one of these: nothing is chosen for the person, here or on the card.
  The footer says what one use does and costs ("Each use: 2 jobs · Free"), or how many
  things there are to fix. With little room the number of jobs goes first, then **Cancel**, which the
  header's button does too; the price stays. It is only local work: nothing
  is sent to a provider.
- **Cards inside** says how many cards are copied, and how many of them weren't selected; **Select them** shows
  which.

Afterwards the panel gives way to **Published**: where the version went, **Use it here** (primary), **Open as
app**, **Add to library**, and **Upgrade** while cards run an older version (`technique.upgrade_all`, one
undo step).

**Publish new version…** is in the menu of any card on the canvas a Technique was published from, and
beside its last version in the Techniques panel. It starts from the last version, says under **Since
version N** what is different, and warns in the section concerned when cards that use it would lose a wire or
a value, or hold one the setting no longer takes, with what an upgrade sets it to. **Publish as** switches between the next version and a new Technique, and keeps what was changed
by hand: a row someone added is there again in the draft they added it to, a changed row the other draft
doesn't have waits until it is back in one that does, and only a row a person took out stays out. A name or
a description nobody typed, each for itself, is that of the draft the row is in, also
when it is put back or its card is back. The menu names five Techniques at most, the panel all of them. A row whose card is deleted goes with
it and is back when that is undone. While the panel holds changes, those of the draft
that isn't shown included, asking to publish again brings it to the front instead of filling in another, and says so. **Add to library** is off, with the reason below it, for a version the
library can't keep.

Going back to a named version of the project, or undoing, can take away what the panel is about. **Published**
closes with its version. The next version of a Technique that was never published there becomes a new one, with
what was typed.

The panel closes when the canvas it is for is removed. What was filled in by hand is kept while the project is open and comes back with
that canvas, which the notice says. Back on that canvas it takes the place of a panel nobody changed; it waits while another panel is open
elsewhere, or something is typed or edited there, and a notice says so and offers **Show it**. A copied canvas is no source of what
was published from its original: publishing it makes a new Technique. Where the source is gone, there is no **Publish new
version…**.

`pictures_of_publishing` (an ignored test) draws all of it at every size in both themes.

## Library browsers

The Techniques panel (#96) has four tabs: **Library** (published techniques, the shared
technique and shader libraries, starter templates), **Assets**, **History** and **Styles**, in a
`segmented` row that stays in view while the list below it scrolls. What the Library tab holds are
`controls::Entry` rows under section heads: a name with its version, its description below, **Place**
and an icon (**Add to library**, **Remove**) at the right end, and before them **Publish new version…** on
the last version of a Technique whose canvas is here. A version is **In library** when the library has the
same one. Where it has another one of that number, both rows say so, and neither **Add to library** nor the
library's **Place** can be used. **Publish as Technique…** ends the project's list. Remove asks in the row's place, with
the focus on **Keep**. Each browser shows a page of 20 entries with Previous and Next, read with a read-only command when
the tab opens and again whenever the document or a filter changes, so a large project never
draws more than a page.

- **Assets** (`library.assets`) lists every distinct image, video, sound, 3D model and PDF the
  project's cards hold or made, once each, with how often it is used. Images and PDFs show a
  thumbnail of `object_picture` through the shared preview cache; other kinds show the sign of
  their kind in its colour. Kind chips (All, Images, Videos, Sounds, 3D, PDFs) and a
  search field filter it. **Insert** adds a source card holding the asset in the middle of the
  view, selected, as one `node.add` undo step.
- **History** (`library.history`) lists the open canvas's past results, card by card and newest
  first, with the first image's thumbnail or a quote of the text, the model by its name in the catalog, and
  whether the card uses it now. The search field finds card titles, models (by name or id) and the prompts recorded with the results; a row
  quotes its prompt, around the words that were found. A text result quotes its own text, and its prompt
  only while something is searched. **Use this result** restores it (`history.select`); **Place** puts its
  value on the canvas as a source card in the middle of the view (`history.extract`); **Details** opens
  [Result details](#result-details). **Selected card only** narrows it to one card.
- **Styles** (`library.styles`) lists every Train style card on every canvas: its family and
  trigger, a **Soul ID** mark (`accent_text`) for a trained identity, and "Kept by provider": the
  weights or the identity stay with that provider and only that account can use the handle. A
  Soul ID instead says it is bound to the Higgsfield account that trained it and is not exported,
  and, against the account whose Soul IDs were last fetched, "Unavailable on this account"
  (`danger`) or "Not checked on this account yet" (`text_muted`); a Soul ID whose descriptor is
  missing says so and to train it again (`danger`). A muted line counts the SOUL 2 cards that name
  a Soul ID picked from the account's list, even when no Train style card exists.
  **Use on selected card** wires a style on the open canvas into the selected card
  (`style.use`), or sets a SOUL 2 card's Soul ID, disabled with the reason when the card can't
  take it; a style on another canvas offers **Open its canvas**. The **Share live** panel adds a
  muted note when the project uses Soul IDs: others see them, but runs on another account are
  refused. A technique in the **Library** whose cards name a Soul ID carries a "Uses a Higgsfield
  Soul ID" note: it runs only on the account that trained it, in any project.

**Ticking entries.** In Assets and History, each entry's title is a tick box; up to 32 entries
per tab can be ticked across pages (the ticks are forgotten when the project or canvas changes,
and an entry the document no longer holds is unticked). The panel's
footer then says in one row how many are ticked and offers **Place on canvas** (`library.attach`:
every entry as a source card in a grid centred in the view, selected, one undo step, each card
titled after where it came from), **Clear ticks** and a menu, **More for the ticked**: in History
**Continue with 4** ([going on with several](#going-on-with-several-results); a button in the row where the
panel is wide enough), **Export…** (the
workflow-result save with the ticked results as targets, to a folder or as a ZIP; disabled for an
asset that is a card's own file rather than a result on this canvas) and **Save to My library**, or
in My library **Remove from My library**. What is disabled says why.

**Import files…** (Assets, desktop only; the browser build says to drop files on the canvas)
opens the system's file picker. The files are read on their own thread while a foreground
panel at the bottom left shows "Reading files for the library… 2 of 5" with a progress bar and
**Cancel import** (then "Checking the videos' lengths…" while a video without a stated length
is measured); the import then adds a source card per new file in the middle of the view,
selected, as one undo step, titled with the file's name. A report above the list gives the
summary ("2 added · 1 duplicate · 1 failed") and a line per file, failures in `danger`, with
**Retry failed (N)**, which reads only the failed files again (disabled while files are being
imported), and **Dismiss**.

**Import from URL…** (Assets, desktop only) opens a row with an address field, **Import** and
**Close**. The field says under it why an address won't do ("only https addresses are imported",
"addresses on this computer or its local network aren't imported") and Import stays disabled
until it will. While the file downloads, the same foreground panel shows "Downloading from
<host>…" with **Cancel import**; the file then takes the Import files… path and gets a line in the
report, titled with the address's file name. A failed download gets one `danger` line naming the
host, with nothing to retry. The browser build disables the button and says to download the file
and drop it.

**My library.** The Assets tab has two scopes, **This project** and **My library**. With entries
ticked, the bar also offers **Save to My library** (Assets and History), which copies the files
into the library every project shares and says what became of each in the notice ("2 saved to My
library · 1 already in My library"). The My library scope lists the saved files newest first,
with the same kind chips and search, a square naming each file's kind where a project asset shows
its thumbnail (the file isn't in the project until it is placed), "Image · from <project> ·
1.4 MB", and **Place** (a card in the middle of the view, copied into this project, one undo step)
and **Remove from My library**. Ticked entries get **Place on canvas** and **Remove from My library**. Above the
list, "12 files · 34.0 MB of 1.1 GB" and **Refresh** (to see what another window saved). An index
that can't be read is explained in `danger` with **Repair**, which rebuilds the list from the
saved files and says in the notice what it recovered and where the old index was kept. With more
entries ticked than one request takes, the bulk buttons are disabled with the reason. In the browser My library lasts until the page is
closed, and says so ([decision](decisions/2026-11-03-library-url-import-and-global-library.md)).

## First run and the empty canvas

An empty canvas asks one question in its middle, **What are we making?** (#1231), and so does a new window, which
starts with one. The question stands on the canvas itself, without a panel round it; only the dots end there.

- **The line under it** takes a description. Enter, or **Put on the canvas** inside the line, puts a generation card with those words
  in the middle of the canvas as one undo step (`node.add`), selects it and brings it into view down to the button that runs it,
  smaller where the window is too low for all of it. Beside the
  question, **Image**, **Video** and **Audio** choose what the card makes. Without words the button puts an empty card down
  and Enter does nothing.
- **Open files** opens the system's picker. The files take the way of dropped ones, side by side in the middle. A single
  `.ncraft` file is opened as a project instead (desktop only), which asks about unsaved changes first and waits for
  what isn't applied yet, as **Open project…** does. Files chosen after another project was opened are not added.
- **Use a template** opens the Library tab of the Techniques panel at the starter templates.
- **Nothing runs until you confirm a price.** is always the last line. Nothing here starts a run.

It is centred in the window, or in what the bars and the dock leave of it where the middle isn't free; a panel that
fills the window hides it. It moves up above notices, and is gone while they leave it no room or a panel that floats lies on
it, except from under someone who is typing in it. Where the choice has no room beside the question it goes under it. In the smallest windows (640 × 400
at 200 %) the choice goes, the two ways to begin are buttons without a second line, and **Put on the canvas** is a check: a `+` is the canvas' own button to add a card. The line isn't
focused by itself: a blinking caret keeps an idle window drawing, and the canvas' shortcuts would end up as letters.
The two ways to begin are `controls::StartRow`: a tile, a name, one line on what to know first and an arrow, on
`panel_fill`.

While the canvas holds only a Text card with nothing wired, a tip beside it says **Drag from + to connect to a
model** until it is dismissed or something is wired; where the frame leaves it no room there it waits. A canvas with nodes has the rail's `+` for the next one. With no API key and no ComfyUI server set up,
a generation card's submit tooltip says so, and the run question names what the card's model needs and leads there: **Add a key for …** opens
API keys with that provider chosen, **Set up ComfyUI** its panel. Only where the model isn't known does it offer **Open API keys** and **Open ComfyUI**.
A run started in the window is told this in that question alone, never in a notice, also when other providers are set up. It is about the first
provider that is missing and names the others ("Runway needs one too."), and has no button that starts the run.
The run waits meanwhile, and the panel says which; once the key is saved or the server answered it is asked for again,
with a new price ([decision](decisions/2026-12-24-from-a-missing-provider-back-to-the-run.md)). All of it is view state drawn by the shell: the CLI, MCP and control channel
never see it, and a shared-room viewer who can't add nodes gets no prompt to. Files they drop are refused with
that reason, which the drag already shows, before any of them is read.

A project shared live can be left without any canvas, when two people each remove one of the last two (#1226). A
panel in its middle then says **This project has no canvas** and offers **New canvas**, or that someone who can edit has to add one.

## Settings

**Settings** (⌘, or Ctrl+, also from a text field or a sheet; the project menu; `view.settings` in the
palette) is a docked panel drawn from `engine::settings::schema::SETTINGS`: a section head, then one row a
setting (`controls::Entry`) with its name, its control at the right and one plain sentence below. The schema says which
control: a `segmented` choice, a `number_stepper`, a `switch`, or **Choose…** for a program. **Reset**, quiet,
stands beside the control only while the value differs from the default. There is no Save button: `settings.set`
puts the value on a `Desk` the session and the shell share, and the shell uses and saves it on the next frame, or in
`logic` while the window is hidden: only the settings that changed on the desk, never the others as they were.
Whatever changes a setting elsewhere (Appearance, the update banner, an agent, another window) shows in
the open panel.

A new setting is one entry in `SETTINGS`, and a test fails until it stands in `AGENTS_MAY_SET` or, with the reason, in
`PERSON_ONLY`; a new key of `config.toml` that isn't in the panel is named in `ELSEWHERE` with where it is changed. Only what does
something now gets a row; a section without rows has no head. What the
browser can't do (`web: false`) isn't shown there, and the media tools only in a host that can look for them. See the
[decision](decisions/2026-12-23-settings-panel-and-who-may-set-what.md).

**Runs** has **Start without asking** (#1261, off by default) and **Amount per run**, from 0.00 USD (free runs only) to 2.00 USD. With it a
person's own press starts a run at once if its price is known and no more than that. A notice says **Started “Fox” for 0.03 USD.**, with
**Stop**. Anything the question would warn about still opens it, and it says why it asks where that isn't plain
from the rest ("You are asked because only runs up to 0.10 USD start without asking."). A new way to start a run calls `press_run` only
for a press in this window, else `request_runs`, which always asks ([decision](decisions/2026-12-24-start-without-asking.md)).

**Media tools** names FFmpeg and FFprobe. **Check** looks for both on a thread of its own and asks their version;
below each stands what was found, with a sign and where it comes from (chosen here, found on this
computer, or an environment variable that goes before the choice), its path on hover. A program chosen or reset is checked and used at once.
If the settings file can't be written the panel says at its top that changes last until NodeCraft closes.

**Notices** has **Call for attention** (#1233, `notices.runs`, on by default): the dock icon bounces or the taskbar
entry flashes when a run ends, fails or needs a decision while the window isn't in front (`app::run_attention`). Each run asks once,
however many jobs or cards it has, and several that end together ask once between them. A run that was stopped as asked
asks nobody, nor does one of under five seconds that ends well within five seconds of the window being left. What needs a decision asks at once: a
held result, a budget that stopped a card, a price that is ready to be accepted, a run the agent's panel wants a yes for. The
request is taken back when the window comes to the front. It is never a dialog or a message of the system
([decision](decisions/2026-12-24-calling-for-attention-when-a-run-ends.md)).

## Interface size

The interface size (#1107) draws the whole shell larger or smaller, from 80 %
to 200 % (default 100 %). It is a setting of this installation, not of a project:
`[appearance] interface_size = 150` in `config.toml` on the desktop, this origin's
`localStorage` (`nodecraft.interface_size`) in the browser. The shell applies it as egui's zoom
factor (`Context::set_zoom_factor`), so every token in points (text, spacing, radii, panel widths)
grows together and nothing needs its own scaled size. What was in the middle of the free canvas stays there. A value the file holds that isn't a number
from 80 to 200 reads as 100 %, is written back as 100 %, and the startup notice says so; the rest
of `[appearance]` keeps its values.

**Appearance** in the project menu has all three steps. Commands, which it, the palette, shortcuts, control channel and MCP share: `view.ui_scale.increase`
(⌘⌥= or ⌘⌥+, Ctrl+Alt elsewhere) and `view.ui_scale.decrease` (⌘⌥-) step by 10 % to the next
multiple of ten; `view.ui_scale.reset` (⌘⌥0) returns to 100 %; `view.ui_scale.set {percent}`
takes any number from 80 to 200, rounded to a whole percent, and refuses anything else. Increase,
decrease and reset are disabled when they would do nothing (at 200 %, at 80 %, at 100 %); a
damaged value counts as 100 % once the shell has saved the clean value on its first frame. Each
returns `{percent, previous}`. They record no document change and no undo step. They are
live-only: the control channel routes them to the window, and without one (`nodecraft-cli`, a
headless session) they are unsupported. The shortcuts match the key's logical character; only `0`
also matches its physical key, as the other digit shortcuts do, so an AltGr character on the `-`
or `=` key (Ctrl+Alt is AltGr on many layouts) never changes the size. They are taken before the
canvas reads its zoom keys, so Ctrl+Alt+= never also zooms the canvas, and never while a text
field has focus, where AltGr types a character. On macOS, ⌥⌘= and ⌥⌘- are also the system's
Accessibility Zoom shortcuts when that feature and its keyboard shortcuts are turned on; macOS
then takes them first, and the palette entries still work.

Canvas zoom is unchanged and separate: the zoom badge still reads the canvas zoom, and cards,
which are drawn in points like everything else, grow with the interface the way a browser's page
zoom grows a page ([decision](decisions/2026-11-08-interface-size-is-a-zoom-factor.md)). Previews
are requested at `pixels_per_point`, so they stay sharp. At 200 % a 1280×720 window is 640×360
points: the bars fold as in any window that small, floating panels are clamped to the panel area,
and questions (#1116) fit, which a test checks at 150 % and 200 %.

## Theme and motion

`view.theme.set {theme}` draws the window in the `dark` (default) or `light` theme;
`view.motion.set {motion}` picks `full` (default) or `less` motion. **Appearance** in the project menu has the same
four choices. Both are settings of this installation: `[appearance] theme` and `motion` in
`config.toml`, this origin's `localStorage` (`nodecraft.theme`, `nodecraft.motion`) in the browser. A
`motion` the file holds that is neither value reads as full and costs the section nothing else. In the browser the first value
follows the page's `prefers-reduced-motion`; egui can't ask the system on the desktop, so there it
starts at full. The commands work like the interface size's: live-only, no document change, no undo
step, and each returns the new value and `previous`.

| What moves | Full | Less |
|---|---|---|
| A control's colour under the pointer | 90 ms | at once |
| A menu, a panel, a hint that opens | fades in for 160 ms where it stays | at once |
| The current, on the wires into a card in sight whose job runs | 20 frames a second | the wire is wider and has a bright line inside |
| A picture or clip that a run in this window has just made | comes in out of its average colour, once, in 260 ms | at once |
| The ring beside "Reading the file…" and the like | turns | stands still |
| A list that brings something into view | glides | jumps |

- **A menu doesn't slide.** Whatever moves under the pointer makes a click hit the neighbour of what was aimed
  at, so what opens only fades. Its rows take clicks from the first frame in which they can be seen.
- **The current** (`app/current.rs`) asks for its next frame with a timer, as often as a running job is followed
  anyway, and only where a wire with light on it was drawn. In a window that is minimized or covered, and behind
  a question or an editor over the whole canvas, nothing runs: there the wire looks as it does with less motion.
- **A result settles once** (`app/arrivals.rs`): only one whose job was seen at work in this window, on a card in sight.
  One that scrolls back, one in a project that opens, one that undo brings back and an older one somebody
  picks are simply there. Words, sounds and 3D models don't fade.

## Overlays and stacking

One rule decides how every surface over the canvas moves, resizes and stacks (#957). It is
implemented once, in [`crates/ui-egui/src/floating.rs`](../crates/ui-egui/src/floating.rs);
panels do not position themselves. See the [decision](decisions/2026-10-28-floating-panel-rule.md).

**Stacking, back to front** (egui `Order` in brackets):

1. **Canvas** (`Background`): the board, cards and wires.
2. **Floating panels** (`Middle`, `floating::PANEL_ORDER`): the last opened or pressed panel is
   in front. Opening one never reorders the others.
3. **Pinned chrome** (`Foreground`): the project bar, the tag filter's chip, the rail, the run bar, the Tags panel, Format selection, Search,
   Discussions (in the dock), the zoom pill, the map and comment pins.
4. **Menus, popups and dialogs** (`Foreground`, shown after chrome): the project menu, quick-add,
   Turn into, mention lists, egui menus and combo boxes, and question dialogs.
5. **Notices** (`Foreground`, bottom centre): the notice and staleness check, and above them the update banner,
   pending drop, folder import, library import and background export progress. They lie on no
   panel and no other piece of the window: the stack stands in the widest part of the bottom that nothing else
   has, as near the middle as that allows, or, where that would be too narrow, takes a few lines at the bottom,
   which the dock, floating panels and the tag filter leave free while it is there (`Notices::make_room`,
   `shell::notice_place`; `NodeCraftApp::notice_ground` lists what to keep clear of). The quick-add palette and Turn into
   menu are raised over a notice while open (2026-10-18 staleness decision), so a menu the keyboard
   owns is never under a notice.
6. **Tooltips** (`Tooltip`): egui's own, above everything.

**Floating panels** are built by `floating::panel` and behave the same everywhere. One in the dock has
the same header, body and footer, its place and size from the shell, and is taken out by its header:

- **Header** (#1123): one style for every panel, 44 points high (32 where the panel area is small),
  drawn by `floating::panel` rather than egui's title bar: the title on the left as a `Title` (see
  Type), a quiet word beside it where there is one (`.hint("2 running")`), a 28-point close button
  on the right, a `hairline` divider below.
- **Footer** (`Panel::show_with_footer`): the panel's main action and what it adds up to, laid out from
  the right below a divider. A quiet button there is drawn with `floating::flush`, so that its words end
  where the content does. It stays while the body scrolls, in small windows with less room around it. Only where
  not even one row of the body would be left (`floating::has_footer`) does it end the body instead.
- **Body**: 16 points from the edges (8 in a small panel area). Its scroll bar stands in that margin, so
  words never run under it and the content is as wide with it as without. What scrolls away fades out within
  the content's width, so that a docked panel's round corners stay clean. Without a footer it scrolls to
  the panel's bottom edge, with the margin after its last line. A body has one scroll bar: a long list
  in it draws the rows in sight with `controls::rows_in_view` instead of scrolling by itself.
- **Move** by dragging the header (title bar). Dragging inside the body never moves a panel.
- **Width**: a panel at the right is 360 wide (`side_panel_width`), whatever it holds; the pinned
  Comments panel (`floating::fixed`, with the same header and footer) is too. Viewers and choosers in the middle are as wide as what they show.
- **Tabs** (Techniques, Workflow fields) are a `segmented` that stays while the body scrolls. What can be
  done with ticked rows stands in the footer with their number, and only while something is ticked.
- **Resize** from the right or bottom edge or the bottom-right corner, never larger than the
  panel area. Every panel is pivoted at its top-left corner, so the header and the top-left stay
  where they are while resizing; the left and top edges are not handles. The pointer says so; there is
  no drawn grip.
- **Dismiss** with the header's close button (AccessKit: "Close window", focusable by Tab) or the
  control that opened it.
- **Panel area**: the window below the bars and right of the rail, and below an open Search and left of
  a dock beside the canvas. A panel is clamped into it every
  frame, so dragging, a smaller window, a resized panel or opening Search or a docked panel can never
  put its header under chrome or out of reach, and it can never cover the control that opened it.
- **Opening**: a panel that isn't docked opens where it was last left, or first at its home: its top-right corner
  at the panel area's top-right (12 in from the window edge, 8 in a small window); viewers open
  centred at the same height. A first opening is measured by egui unseen and placed on the next
  pass with its real size. If it would cover an open panel's header, it steps down by
  `panel_cascade` (44) until every open panel's title and close button stay visible.
- Position, size and stacking are view state in egui memory, never document changes or undo steps.

**Dialogs: questions and tools** (#1116, [decision](decisions/2026-11-08-dialogs-question-or-tool.md)):

- A **question** the person must answer before continuing (a confirmation, a rename) is a modal
  built by `floating::question`: centred over a dimmed window, in the shared panel frame
  (`theme::panel_frame`), no wider or taller than the window less its margins. **Enter** takes its
  primary action and **Escape** cancels; it reads both with `floating::answer_keys` before it is
  drawn, consuming them, and is drawn before any canvas handler, so neither key also reaches the
  canvas. Only a fresh press counts: key repeats never answer, and Enter answers only after it has
  been released since the question opened (an Enter held in the step before can't also answer
  it). With one of its buttons focused (Tab), Enter presses that button, so a focused Cancel
  cancels. A question whose only action loses work answers Enter with nothing (browser Unsaved
  changes: **Discard and open** takes a click). Clicking the dimmed backdrop cancels too. Screen
  readers see it as a `Dialog` named by its title. It comes to the top while it is open, also when it
  is asked in the first frame, before the bars and the map exist; a menu or list opened from it stays
  above it.
- `floating::ask` lays a question out, and every question uses it: 440 points wide (`dialog_width`),
  its title, one or two sentences, what it is about in a quiet box (`floating::facts`: a price, the
  number of runs), then its `answers`. The main answer is at the far right, Cancel to its left as a
  `Quiet` button, and an answer that loses something is `apart`, at the far left: Discard, Reload,
  Close without a copy, Cancel export and quit. Three cases differ. Changed on disk has a second one,
  Save anyway, which replaces the other version: it stands beyond Cancel, never beside the main
  answer. Recover unsaved work has up to two, Discard these changes and Start from last save, which
  come and go as the file does: they are on a line of their own below Recover, under "Or lose the
  unsaved work:", Start from last save first, each in its own place even while the other is away (one
  below the other in a narrow window). No answer there that loses the
  work can be pressed until the question has stood unchanged for a second, whether it has just opened,
  is asked again after an answer failed or was cancelled, or changed with the file; Recover never
  waits. And where the question only confirms the one thing that was
  asked for (Discard and open, Replace files, Delete tag), that thing is the main answer, in red
  (`DangerFinal`). The same goes for a question inside a panel: its answers stand at the right of its
  box, the red one last and Keep before it. A way back to
  the step before (Back to models) is `apart` as well. Answers are verbs ("Discard and open"), and one
  that can't be given says why on hover. A question taller than the window scrolls, answers included.
- **Money** in the window is written by `cost::format_money`: two decimals, or as many as the amount needs up to six
  ("0.10 USD", "0.0025 USD"). Only the exported CSV leaves out zeros at the end.
- What a run costs is a list in the box: each card and its model at the left (by the name its card and the
  model picker show, by its id only where the catalog has no name), its price at the right,
  and the total below when there are several. More than six cards, or a quote that doesn't list every
  step, is one line with the number of them and the whole price.
  Above it **Runs 3 cards: …** names what runs, in order, whenever that is more than one card: a card
  with what it needs first, a refresh, several selected cards and the whole canvas alike (#1261).
- A **problem** is said by `feedback::remark` (`inline_error` for an error): a warning or error icon in
  `stale` or `danger`, then the sentence in `text`. Whole sentences are not amber or red.
- A **tool** the person works alongside is a floating panel (`floating::panel`); the fixed Shared
  parameters panel is `floating::pinned`. Escape closes the frontmost of Workflow fields, Publish
  as Technique, Batch items, Keyboard shortcuts and the Image viewer, taken before the canvas reads it. One with nothing in sight
  (`floating::covered`: a docked panel fills a small window, or a larger panel lies over it) stays, as Escape
  doesn't close what is over it. It also waits until no other Escape owner is active: a
  question, a popup, quick-add or Turn into, a text field (Escape leaves it first), the keyboard
  connect flow, Search, Discussions, the Tag filter, any drag or gesture, or a browser file read
  each take Escape first and the tool stays open. On a sheet Escape closes Keyboard shortcuts the
  same way, after a field, an open menu and a drag. Choose a model closes on Escape too, and the
  project menu (#1123) takes Escape at the top of the frame, before any of these.
- Nothing uses a raw `egui::Window`: `floating.rs` is the only place that builds one (inside
  `panel` and `pinned`), and `floating::tests::no_raw_windows_outside_floating` fails on a new one
  elsewhere in non-test code.

| Surface | Kind | Moves | Resizes | Dismiss |
|---|---|---|---|---|
| Canvases, Techniques, Elements, Queue, Result details, Share live, Budgets, Spending, Project storage, Versions, API keys, ComfyUI servers, Provider servers (browser), Plugins, Automation, Settings, Keyboard shortcuts | docked, or floating once taken out | header (takes it out) | docked: left edge; floating: right/bottom edges, corner | close button or its own control |
| Custom shader, Image viewer, PDF reader, Charges to review, Batch items, Workflow fields, Publish as Technique, Choose a model | floating panel (viewer/review/tool) | header | right/bottom edges, corner | close button or Escape |
| Shared parameters (bulk) | fixed: pinned top-right while several nodes are selected; panels opening over it step below its header | no | no | change the selection |
| Project bar, rail, run bar, Tag filter and its chip, Format selection, Search, zoom pill, map | pinned chrome | no | no | its own control |
| Discussions | docked | no | left edge | close button or its own control |
| Comment pins, toolbar of the selected card | attached to their card or comment | with the canvas | no | deselect |
| Project menu, quick-add, Turn into, mentions, context menus | menu | no | no | Esc or click outside |
| Model preview changed, Review model change, Rename field | question (`floating::question`), above panels | no (centred) | no | its buttons, Enter (primary), Escape or the backdrop (cancel) |
| Unsaved changes (browser) | question (`floating::question`), above panels | no (centred) | no | its buttons; Escape or the backdrop cancels; Enter does nothing |
| Changed on disk | question (`floating::question`), above panels | no (centred) | no | its buttons (Save a copy…, Save anyway, Reload, Cancel); Enter saves a copy, Escape cancels |
| Recovery copies (desktop) | question (`floating::question`), above panels | no (centred) | no | its buttons; Escape closes it, back to the recovery question if that is waiting |
| Back up, Restore a backup, Backup restored (desktop) | question (`floating::question`), above panels | no (centred) | no | its buttons; Enter does what the main button does; Escape cancels |
| Restoring the backup (desktop) | question (`floating::question`), above panels | no (centred) | no | Cancel, or when it is done |
| Recovery (desktop and browser) | question (`floating::question`), above panels | no (centred) | no | its buttons; Enter recovers (or keeps a copy that can't be read); Escape does nothing |
| Run quote, export and the other modals | modal, above panels | no (centred) | no | their buttons only (Escape where noted); Enter is never wired to a paid run |
| Notice, update banner, pending drop, folder import, library import, background export | notice | no | no | its own button |

The toolbar of a selected card draws in the panel order. It follows the card, so it is not cascaded, and it
stays on the free canvas: below the bars (#1115), between the rail and the dock or the window's edge, and
clear of the zoom pill and the map. Where there is no room for it over the card it goes under the card, or
beside it, or past what is in the way, and off the other cards if there is such a place; on a card with no room round it, under the title and the ports, so that
it never covers those. **Run settings** and a card's results keep to the same free canvas (`card/popover.rs`)
and scroll where it is too low for them. A panel that fills the canvas of a small window leaves it out. A comment pin that would lie on the
toolbar, and take its clicks, stands beside it until the card is let go.

## Menu and panel inventory (#959, in progress)

The shared check is `panel_check::check_open_panels`
([`panel_check.rs`](../crates/ui-egui/src/app/panel_check.rs)), run by
[`menus959_tests.rs`](../crates/ui-egui/src/app/menus959_tests.rs) for what the bars, the rail and the project menu open and by each
service-backed panel's own test once that panel is open. It finds a panel's controls through
that panel's own accessibility node, by id. Each of these floating panels opens as exactly one panel inside the floating panel area (below the
bars, right of the rail, clear of open Search and Comments), at 1000 × 700 and 1600 × 900, in both themes. None of its
on-screen controls (buttons, fields, checkboxes, combo boxes, sliders, links) crosses another (a
control and its own accessibility descendants aside). Clipping isn't checked: egui's accessibility
tree doesn't mark scroll areas, so scrolled-away content can't be told from cut-off content. Choosing its entry
again closes it. Only the state a panel opens in is checked, nothing scrolled or expanded.
Questions (`floating::question`, #1116) get `panel_check::check_question`: open, on the screen,
and no crossing controls inside their `Dialog` node.

| Surface | Opens from | Kind | Covered by |
|---|---|---|---|
| Canvases, Techniques, Elements; Budgets, Spending, API keys | rail; project menu | floating panel | `menus959_tests` (open, area, overlap, close) |
| ComfyUI servers, Plugins | project menu (disabled without their service) | floating panel | `menus959_tests` (opened through their state), `topbar_tests` (disabled state) |
| Queue | run bar (disabled without runs) | floating panel | `held_restart_tests` (with the layout check) |
| Result details | a card's results, its menu, the image viewer, the History tab, palette `view.details` | floating panel | `result_details_tests` (every way in; restoring, undo, the seed, a new card, copying; with pictures at 640 × 400), `shell::whole_tests` |
| Automation | project menu (with an MCP host) | floating panel | `automation::tests` (with the layout check, server running) |
| Charges to review | palette `usage.ownership` | floating panel | `ownership_panel::tests` (with the layout check) |
| Custom shader | a shader card's menu | floating panel | `shader_editor_tests` (opened at 1000 × 700 and 1600 × 900, with the layout check; every field and button in reach down to 320 × 200; still with full and with less motion) |
| Keyboard shortcuts | project menu, palette `view.shortcuts` | floating panel | `shortcuts_tests` (with the layout check; Escape) |
| Share | run bar | floating panel | `sharing::tests` (with the layout check, idle and live, at 1000 × 700 and 1600 × 900), `sharing::tests::panel` (every control; long lists and the questions down to 320 × 240 and at 200 %) |
| PDF reader | a PDF card's menu, Read PDF… | floating panel | `reader_tests` (with the layout check) |
| Image viewer | the toolbar's Expand, a result's menu, **Compare** in the bar for two selected cards and in their menu, Batch items, palette `view.viewer` | floating panel | `viewer_tests` (every way in, pointer, wheel, keys; with the layout check at 320 × 240, 640 × 400 and 200 %), `loupe_tests` (memory), `runs_tests`, `preview_tests` (a tall image at 1000 × 700 and 1600 × 900) |
| Batch items | a fanned card's menu, Review items… | floating panel | `batch_review_tests` (with the layout check; at 640 × 400 with Escape) |
| Publish as Technique, Published | a card's menu, the palette `technique.draft`, the Techniques panel | floating panel | `publish_technique_tests` (with the layout check; at 640 × 400 with Escape) |
| Workflow fields | a ComfyUI workflow card's menu, Edit workflow fields… | floating panel | `comfy_mapping::tests` (with the layout check; at 640 × 400 with Escape) |
| Settings | project menu; ⌘,; palette `view.settings` | docked panel | `settings_panel::tests` (with the layout check, at 320 × 240 to 1440 × 900 and 100 %, 150 % and 200 %; every kind of control, Reset, two windows, the media tools) |
| Copy diagnostics | project menu, Help, Copy diagnostics…; palette `app.diagnostics` | floating panel | `diagnostics::tests` (with the layout check, at 640 × 400, 1000 × 700 and 1600 × 900; copies what it shows, private text left out, Refresh, close) |
| Update banner | an update check that finds a newer release | notice | `updates::tests` (above the notices, Release notes, Dismiss) |
| Project menu (File) | project bar | menu | `file_dialogs::tests` (`panel_check::check_menu` at 1000 × 700 and 1600 × 900; Open recent, Remove, Clear; disabled with reasons), `small_windows1115_tests` (640 × 400: below File, Open recent lists entries, Escape), `ui_scale_tests` (150 % and 200 %, with Open recent) |
| Tags panel | project menu, Tag filter; the chip of an active filter | pinned chrome | `small_windows1115_tests` (opens below the bars, closes, the count) |
| Choose a model | a card's model row (Choose model… or Change model…) | floating panel | `models::comfy970_tests` (with the layout check, while searching), `models::tests` (640 × 400, Escape; a failed choice shows at its top) |
| Shared parameters | selecting two or more cards | pinned panel | `small_windows1115_tests` (on screen at 640 × 400, goes when Escape clears the selection) |
| Rename field | a field's menu, Rename field… | question | `fields_tests` (with the question check; at 640 × 400, Enter saves, Escape cancels) |
| Review model change, Model preview changed | the model picker, after a choice | question | `models::tests` (with the question check; at 640 × 400, Enter applies or refreshes, Escape cancels) |
| Unsaved changes (browser) | File, Open… over unsaved changes; with jobs under way it also says how many still run and that opening this project again brings their results | question | `web_files::tests` (on screen at 640 × 400, Escape keeps the project, Enter does nothing) |
| Search | rail, Ctrl/⌘+F | pinned chrome | `menus959_tests` (open, Escape), `topbar_tests` (focus) |
| Comments (Discussions) | rail | docked | `menus959_tests` (open, close), `comment_layout_tests` |
| Zoom pill, map | always there; the pill, Shift+M | pinned chrome | `shell::zoom_pill_tests` (clear of everything at every size, no click falls through, remembered, the project menu in the smallest window), `shell::whole_tests` |
| Layers, Slides, Timeline, Mask | their card's menu | full window | `editors_tests` (at every size from 1440 × 900 to 320 × 200 and at 200 %: Undo, Redo and Done at the same place, every tool in the row or in **More tools**, the tabs, still with full and with less motion) |
| Quick-add, Turn into | canvas | menus | `palette_scroll_tests`, `palette1121_tests` (sections, ranking, unavailable commands, on screen from the bottom-right corner at 1440 × 900 and 640 × 400), `turn_into_tests` |

Since #1116 there are no windows outside `floating.rs`: questions are modals sized to the window,
tools are floating panels clamped to the panel area.
`small_windows1115_tests` opens Techniques, Budgets, API keys and the project menu at 640 × 400,
800 × 520 and 1440 × 900 with the layout checks.

**Outcome so far.** Every panel in the first two rows passes at both sizes and in both themes.
The API keys panel sits past the window's right edge for its first placement frames at 1000 px
and settles inside once laid out; the checks run after placement settles. The image viewer ran
past the bottom of the window for a tall or square image; it now shows the image smaller, keeping
its shape, so the panel fits (`floating::body_room`).

**Not yet reviewed or covered:** Provider servers (browser only), every modal (the deck presenter, tag
definition, export, results save, file progress, unsaved-changes confirmation),
card and field context menus, the inspector and bulk panels, notices, and the
Tag filter (#958). The issue's per-surface checklist (focus order, Enter, empty and disabled
states, tokens), before-and-after screenshots, and Escape closing a floating panel are open too.
The dialogs migrated in #1116 consume their Escape (each test checks the canvas selection
survives it); the remaining panels still close only by their button, since several canvas
handlers read Escape without consuming it.

### Spending

**Spending** in the project menu (or **Show spending** in the palette), beside Budgets, shows, in the dock, what jobs cost in the last 7,
30 or 90 days, or in all, from the [usage log](usage-accounting.md#what-was-spent)
(`crate::spending`). It changes nothing. From the top: the total, a bar for each day, what the total
is made of, and a table by model, provider, project or day. **Save CSV…** saves a line for each job of
the time shown.

- **One currency at a time.** With several, a choice beside the time says which. They are never added
  and never share a scale; a row that was also charged in another says so. The number of jobs beside
  an amount is that of the jobs it was charged for: "4 of 6 jobs" where others have another currency
  or no known price.
- **How sure an amount is** has its own line and its own fill, the same in the bars and beside the
  name: charged is solid `accent`, estimated solid `control_stroke`, running an outline of it, and
  what may have been billed a `stale` outline with stripes. Strength and pattern tell them apart, not
  hue; `chart::tests::fills_stand_out_in_both_themes` holds each at 3:1 against the panel and the two
  solid ones at 3:1 against each other. Parts of a bar have the panel showing between them.
- **Nothing needs a hover.** The scale and the days are written out, and so is every bar's amount
  where all have the room, else the highest one's. The table by day has every value, and each bar has
  a name for a screen reader; pointing at it shows the same.
- **What the agent's chat cost** is part of the total and said below it in a line of its own ("Of that,
  agent chat"), as are its requests without a known price ("Of those without a price, agent chat"). The table by model
  has it as "Agent chat: Claude Opus 5.5", apart from the cards' jobs of that model.
- **Jobs without a known price** and charges whose day is no longer kept have lines of their own,
  outside the chart. The second are in the total only when all is shown.
- Past 92 days a bar stands for whole weeks, and a line says how many days.
- What may have been billed has **Review…**, which opens Charges to review (desktop). A model whose
  provider keeps charging something else than quoted is named, since its price is probably out of date.

### Notices

A notice says what just happened (#1110). It has one of four kinds, and colour is never its only
cue: each kind has its own icon, and the words keep the colour of all words. A notice is at most
`notice_width` wide; several stand in one frame with a line between them. Over an editor that fills the
window they stand in the same frame, clear of its tools. One about a card stands beside that card, if there
is room, so that what the card says and offers stays in sight. The notice that a card failed goes when a
press puts that right: **Reduce to 16 MP**, **Convert for editing** (also through a Batch, once none of its videos needs
converting any more), or a run that goes on after one that stopped at its limit. It isn't shown over the App mode form of that
card while the form's message tells that same failure (`Status::tells`). What was said to come next for results that were
sent on goes when that step is undone or the cards named run (`Notices::sent_on`).

| Kind | Icon | Its colour | Stays | Screen reader (AccessKit live region) |
|---|---|---|---|---|
| Information | `Info` | `text_muted` | 6 s while visible | polite |
| Success | `Success` | `done` | 6 s while visible | polite |
| Warning | `Warning` | `stale` | 6 s while visible | polite |
| Error | `Error` | `danger` | until dismissed | assertive |

Up to three show at once, newest on top, at the bottom centre (above the staleness
check and the hidden-draft reminder). A timed notice's clock waits while the pointer is over it
or one of its buttons has focus. Every notice has a close button (AccessKit "Dismiss notice";
Escape dismisses the focused one, and nothing else answers that Escape) and may carry one button, which runs a command by id as the
palette would (a staleness check that lost its context offers **Check again**) or goes to where the
problem is: the card that failed, the ComfyUI panel, or a custom shader's editor. What a panel says itself
is not said beside it: a check of a ComfyUI server is answered in the open panel, and a notice about one goes when the panel opens. The same
message again moves to the top instead of showing twice. Notices are view state.

In code, `NodeCraftApp::notice` stays the latest message; `self.notice = self.notices.error(…)`
(or `success`, `warning`, `notify(kind, …)`, `with_action`) queues a typed notice and keeps the
slot in step. A slot change made any other way shows as information that follows the slot until
it changes, so a call site picks the kind by what happened:

- **Error**: something failed or was refused by a fault (a file that can't be read, a provider or
  command error, an allocation that failed).
- **Warning**: the action was blocked by a state the person can fix, or only partly happened
  ("Finish or discard … first", "The document changed while …", files left out of an import).
- **Success**: the action completed ("Copied …", "Exported …", "Saved …").
- **Information**: neutral (progress such as "Reading the clipboard…", a cancel the person asked
  for, a feature that needs the desktop app).

Where a summary's kind depends on its outcome (an export with some failures, a fetch report) the
kind is chosen beside the summary. Run events from the engine map to a kind in one place,
`notices::kind_for` (a failed, refused or unaccounted run is an error, a placed held result a
success); several in one frame show the first message with the most severe kind.

An error that belongs to one control (a card's parameter, the model picker's or model review's
choice) is not a notice: it uses `feedback::inline_error`, the `Error` icon in `danger` beside the message. A failed run's message on its card and its row in the queue panel lead with the
`Error` icon too.

## Keyboard shortcuts

**Keyboard shortcuts** in the project menu and the palette (`view.shortcuts`) lists every key: the commands' own
`shortcut` metadata, each node kind's `quick_add` key, and the few keys the canvas handles itself
(`app::shortcuts::CANVAS_KEYS`; add to it when adding such a key). What a key does stands left, its
`key_cap`s right, with "or" between two that do the same. ⌘/Ctrl+K opens the palette from
the keyboard. Tab stays focus navigation and never opens it.

## Custom shader

The shader editor is a panel beside its card, not a full-window editor: applying a shader shows on the card, and a model that writes one is a card to run.
Its parts are the code in a field that scrolls by itself, and right below it whether it compiles; the parameters, a table that becomes two rows for
each in a narrow window; the library; and **Ask a model**. The footer stays in sight: **Apply** (`Primary`) and **Revert**, and at the left
**Not applied yet** while the draft differs from the card. In a low window the code gets lower, so that what is wrong with it stays in sight. The code and the compiler's message are in Geist Mono, so that the message points at the right letter.

## Custom shader drafts

What is typed in the shader editor stays until it is applied or reverted: closing the window, opening
another card's shader or another canvas puts the draft aside for this session, and the card's editor
brings it back, also after the card was deleted and restored or another project was open meanwhile. A
draft nobody changed isn't one of those: it follows the card's shader, and only the **Ask a model**
text is kept with it. A model's answer that arrives after the shader was changed, or while its editor
was closed, is offered (**Use the answer** or **Keep mine**) and never replaces it. Opening a project waits for **Apply** or **Revert**;
a save goes ahead, since a shader may not compile yet, and says what isn't in the file
([decision](decisions/2026-12-22-shader-drafts-are-kept.md)).

## Saving results

Generated media previews and their card menus offer **Save as…** and **Save to folder…**
(#967). A gallery thumbnail targets that exact output and flattened batch item; a card with
several outputs offers a choice. An open menu keeps the historical result that was clicked,
even when a new run finishes. A transient live-action preview cannot be saved as a finished
result. With no saved media, the disabled actions explain how to obtain one.

The selected card's toolbar has **Save result**: at once for one result, a menu for several.
These actions share the existing `history.export` background file writer and its native dialog,
which suggests the stored media's extension. Saving one file writes nothing beside it (except a
recipe the person asked for, below) and does not edit the document or history selection. Save to folder passes the same exact historical
selector to the workflow-result preview, manifest and worker (#966). The secure folder writer
supports macOS and Linux; where folders can't be written the menu has **Save as ZIP…** instead.
The browser can't ask where to save a file either: its menus have only **Download as ZIP**, and
**Save result** and a result's **Export…** open the window of that ZIP (#1224).
Individual Save as remains available on desktop Windows.

**Save workflow results** (`app/results_save.rs`) shows what would be saved before it asks where:
which results, the filename pattern, the recipe switch, the number of files, their size and the
first names. **Save to folder…** is the main button and **Save as ZIP…** stands beside it (#1224).
On Windows and in the browser the ZIP is the main and only button; the browser's says **Download as
ZIP**. A dismissed file dialog comes back to this window. The browser builds the ZIP in memory, so the
window states the limit (256 MB), and disables the button with the reason when the results are larger.
While a ZIP is made the window shows files and bytes done, **Cancel save** and "Nothing is saved
if you cancel."; the quit question says the same.

An **Export to folder** card (`media.export`, #746) is a sink: wire image, video, audio, 3D or
document results into its ports, and its generated body shows the file-name pattern, what to do
when a file exists (keep, number or replace), the format and an optional subfolder. Above them the
card shows the chosen folder's name ("No folder chosen yet" until then), **Choose folder…** (the
native folder dialog; the only way to grant a folder) and **Export**, enabled once a folder is
chosen. The folder is the window's view state for that card and never enters the project. Export
writes on the background export worker behind a progress window with **Cancel export**; when it
finishes, a notice says how many files were written, kept or failed and why. Running the canvas
never exports. The buttons stand in two columns of one width. **Save as ZIP…** below **Export** saves the same files, under the same names, as one ZIP and
needs no folder (#1224). In it the "If a file exists" setting applies to two results that get the same
name. On Windows and in the browser, which can't write a folder, it stands in place of the folder row
and its buttons.

**Include recipe** is one switch in three places: the Save menu of an image, Save workflow results
and the Export to folder card. It stores how an image was made with it, inside a PNG or in a `<file
name>.recipe.json` beside another image. It is off until the person turns it on, then remembered
(`[export] include_recipe`), and never changes the project. **Preview recipe…** beside it shows
exactly what would be stored, in words and as JSON, what was left out, and whether the file already
holds a workflow ComfyUI saved in it, a recipe or other text, which every export keeps. Only PNG
files are checked for that; for another format the preview says so. While a large import keeps the
project's storage busy, it says that it hasn't checked yet and has **Check again**. The switch's
hint doesn't promise that every address or key in a prompt is found: the preview is where the person
checks. After an export the notice says where the recipe went or why there is none; a recipe that
couldn't be saved makes it a warning, and the image is saved either way. Saving over an image
without a new recipe file removes the replaced image's, and the notice says that too. When no image was replaced, a
recipe file already under the name stays, and the notice says that it may describe another image. A ZIP
stores recipes as a folder does, each `.recipe.json` beside its image.

A dropped or pasted picture that says how it was made (a NodeCraft recipe or a ComfyUI workflow) is
added as a picture as always. An offer in the notice corner then names what it found, with **Rebuild
as cards** and **Not now**. Unlike a notice it doesn't time out, and it goes when its picture does.
It waits on the canvas it was dropped on; **Skip all** answers for that canvas only. Rebuilding is
one undo step, puts the cards in free space beside the picture, brings them into view and runs
nothing; a notice lists what couldn't be restored. A ComfyUI workflow needs the server's nodes:
until they are read the offer stays and a notice has **Read nodes**. See the [recipe
decision](decisions/2026-12-22-recipes-in-images.md).

## Result details

**Result details** (`app/result_details.rs`, `view.details`) says how one result was made and puts its
settings back. It is one panel in the dock at the right, the same from everywhere: **Details** beside a
card's results and in a result's menu, **Result details** in the card's menu, **Details** in the image
viewer and on every row of the History tab. Open, it follows the card's result in use and moves to another
card that is selected and has a result; a result picked by hand (the arrows at the top, a row of the
History tab) stays.

- **What it shows**, from `history.settings`: the prompt, at most 10 lines until **Show all of it**, with
  **Copy prompt**; the model, the settings in the order the card has them, the seed and who chose it; the
  inputs, with a picture and the card they came from; and the time, units and cost. The cost is for the
  whole result, the cards inside a Technique included, from the charges recorded on this computer, and says
  when it is estimated, not settled, known for a part only or not known. A copied canvas's results never cost
  anything themselves, so theirs isn't known.
- **What isn't known is said.** A result from before settings were recorded, one that came from elsewhere, and
  one made without a model or by a Technique have a sentence instead of the lists, and no buttons. A setting its model no longer has
  is a warning at that setting; a model that is gone or switched off is one at the model.
- **A batch, or a result of several model calls,** has a second row of arrows: each item has settings of
  its own.
- **Use these settings** is the primary action, and **New card** beside it makes a card with them, wired to
  the same inputs, in free space beside this one. Both are `history.restore_settings`: one undo step, and
  nothing runs. What was put back, and every setting that was left out with the reason, then stands at the
  top of the panel, where it stays until another result is shown. **Reuse this seed** stands at the seed and changes only that.
- No key, address or file path is shown or copied, and never which account or server made the result. What
  was taken out of the prompt is said under it.

The rules are in the [decision](decisions/2026-12-22-show-and-reuse-settings.md).

A source card made by [going on with several results](#going-on-with-several-results) has no result of its own.
Selected, it shows the one it holds a copy of, and says so, as long as it still holds that.

## Going on with several results

Results are ticked wherever they are looked at, and **Continue with 4** goes on with all of them
(`history.continue`, `app/chosen.rs`): each on a source card, a **Batch** that collects them, and the Batch in
the place of the results' card in what comes next. One undo step, and nothing runs.

| Where | Ticks |
| --- | --- |
| a card's results | **Choose** gives each number a box, five rows at once and the rest scrolling; **Cancel** lets go of every tick (`history/choose.rs`) |
| the image viewer | **Choose this one** below the picture, `T`; in Compare **Choose A** and **Choose B**, `Shift`+`T` and `T` |
| Batch items | **Choose this item** |
| the Library's History tab | its own ticks, with **Continue with 4** among what can be done with them |

- **The ticks are shared** by the first three and kept for each canvas until they went on or were let go. They are
  view state. A ticked result that is deleted loses its tick. A result of several items counts each of them.
- **At most 32** go on at once; the other boxes are off then and say why. Why the ticked ones can't go on as
  they are (of two kinds, a file that is missing) stands above the button, which is off.
- **One result** needs no ticks: **Continue with this result** in its menu, without a Batch.
- **The new cards** go in a free place right of the results' card. The Batch is selected, and the viewer closes.
- **A notice says what comes next**: "4 pictures go on into “Clip”: 4 jobs, 1.00 USD. Nothing has run yet.", with
  **Review and run**, which opens the question every run asks. A card that takes several files gets them
  all in one job, and the notice says that. What keeps the result in use is named with the reason. Where nothing was
  connected yet it says to connect the Batch, and where only a Batch or router with nothing behind it was, it names that. Where a bypassed card is why nothing takes them, also one behind that Batch or router, it says so, with **Show card**.
- **A Timeline or Layer Editor** keeps its cuts and layers: a chosen result takes the place of the one in use, and
  the others come last. The notice says so, and also when fewer were chosen than the edit used. Behind a Batch with a
  card that has no result yet, nobody can say which clip shows what: the edit stays as it is, and the notice says to check it and stays until it is taken or dismissed.
- **The run question** says how many jobs a card runs beside its model, when it is more than one.
- **The new source cards are like those of files that were added**: the same colors, their embedded color profile in the
  menu, **Reduce to 16 MP** and **Convert for editing**, also where a Batch is in between.
- Who may not edit sees **Choose** switched off with the reason, and no boxes in the viewer. Neither has the viewer over
  [App mode](#app-mode)'s form: going on makes cards on the canvas, which is out of sight there. Ticks made on the canvas stay.

The rules are in the [decision](decisions/2026-12-24-continue-with-chosen-results.md).

## Image viewer

The **Image viewer** (`app/viewer.rs`, `view.viewer`) shows a card's picture large and compares two. All of
it is view state; only **Use this result** (`history.select`) and
**Continue with 4** ([above](#going-on-with-several-results)) change the project, each in one undo step. Who
may not edit isn't offered them.

| Do | With |
| --- | --- |
| Zoom to the pointer | a pinch, the wheel as [set for the canvas](#settings), Ctrl/⌘ and the wheel |
| Zoom in steps, to the middle | **−** and **+**, the keys `-` and `+`, also with Ctrl/⌘ |
| Pan | a drag, two fingers or the wheel, Up and Down, Shift and any arrow |
| **Fit** and **1:1** | their buttons, `0` and `1`; a double click goes from one to the other |
| Go through the card's results, and the pictures of a batch one by one | the arrows at the top, Left and Right |
| **Compare** on and off | its tick, `C` |
| Tick what is shown, to go on with several | its box, `T`; for A in a comparison `Shift`+`T` |
| Move the wipe | its handle; with the keyboard on it, Left and Right, with Shift further, Home and End |

- **Zoom** goes from the whole picture to 16 screen pixels for one of its own. **1:1** is one for one, on a
  dense screen too. The picture stays on its place while the window changes, and zoom and place stay from one
  result to the next. A scroll the picture has no use for scrolls the panel.
- **Compare** starts with the result the card uses, or with the one before it when that is what is shown. From a result's menu it is that result and the one in use; from two
  selected cards, theirs. **Wipe** has one over the other, **Side by side** shows the same part of both, next to
  or above each other, whichever is larger, and **Difference** is black where they are the same. Left and
  Right then change B, and both have arrows of their own.
- **Different sizes** share a place as wide as the wider and as high as the higher one, each as large as fits in
  the middle. Neither loses pixels to the other, and the viewer says so. A size that isn't recorded is read from
  the picture first; until then the viewer says that it loads.
- **Settings that differ** come from `result_settings::differences`. Without a record for both it says that
  nothing can be compared.
- **What isn't a picture** (a video, sound, 3D, a text) is named in place of it, with the zoom and Compare
  switched off. Of an animated picture the first frame is shown, and the viewer says so.
- **What goes away** (deleted, undone, by someone else, on another canvas) leaves the other picture, or the
  result its card uses now, with a sentence that says it. Without either the viewer closes.
- **Memory** is fixed, whatever the pictures: see `loupe.rs` and the
  [decision](decisions/2026-12-24-viewer-zoom-and-compare.md).

## Control icons

Controls use Tabler outline SVGs through `icons::Icon`, prepared by the pinned Craft SVG
catalog and loaded by egui's SVG loader. The loader rasterizes at the requested display pixel
size on desktop and WebAssembly. It loads only embedded bytes; no network or filesystem access
is enabled. Source files stay unchanged under `assets/icons/tabler/`, with the MIT license beside
them and one attribution row per file. Icons for the controls that this set lacks are our own
drawings in `assets/icons/nodecraft/`, on the same 24-unit grid with the same round strokes, so either
kind can stand in for the other. See the [choice and comparison](decisions/2026-10-26-tabler-control-icons.md).

| Icon variant | SVG | Initial use |
| --- | --- | --- |
| `Search` | `search.svg` | canvas Search button |
| `Comments` | `message-circle.svg` | Comments button |
| `Key` | `key.svg` | API keys button |
| `Wallet` | `wallet.svg` | Budgets button |
| `Open` | `folder-open.svg` | Open project and Import folder |
| `Save` | `device-floppy.svg` | Save project and Save project as |
| `Table` | `table.svg` | a Batch Generate sheet, and what makes a grid |
| `Technique` | `affiliate.svg` | Techniques |
| `Elements` | `components.svg` | Elements |
| `Queue` | `list-details.svg` | Queue |
| `Share` | `share.svg` | Share |
| `Server` | `server.svg` | ComfyUI |
| `Plugin` | `puzzle.svg` | Plugins |
| `More` | `dots.svg` | more to do with one thing |
| `Apps` | `apps.svg` | Open as app |
| `Cloud` | `cloud.svg` | browser Providers |
| `Info` | `info-circle.svg` | information notice |
| `Success` | `circle-check.svg` | success notice |
| `Warning` | `alert-triangle.svg` | warning notice |
| `Error` | `alert-circle.svg` | error notice, inline control error |
| `Close` | `x.svg` | a notice's dismiss button |
| `File` | `file.svg` | Project storage |
| `Tag` | `tag.svg` | Tag filter, in the project menu and on its chip |
| `Map`, `Fit`, `FitSelected` | own, `assets/icons/nodecraft` | the zoom pill |
| `Dock` | own, `assets/icons/nodecraft/dock.svg` | Dock panel, on a panel taken out of the dock |

Our own, in `assets/icons/nodecraft/`:

| Icon variants | Use |
| --- | --- |
| `Text`, `Image`, `Video`, `Audio`, `Mesh`, `Document`, `Style` | data types, in tiles and rows (`Icon::of`) |
| `Plus`, `Minus`, `Check`, `Up`, `Down`, `Left`, `Right` | steppers, ticks, choices, submenus and headings that fold |
| `Run`, `Play`, `Pause`, `Stop`, `Retry`, `Clock`, `Expand` | running, playing and waiting |
| `Copy`, `Download`, `Publish`, `Trash`, `Bypass`, `Lock`, `Wand`, `Agent`, `History`, `Tidy` | actions on a card, its results, a selection or the whole canvas |
| `Fit`, `Map`, `Keyboard`, `Sun`, `Sliders`, `Ratio` | the view, settings and parameters |
| `Chart` | the Spending button |
| `Canvas` | the Canvases button, and a canvas in its list |

Use `Icon::button` for an icon beside action text; it retains the ordinary Button label,
keyboard behavior and disabled state. For an icon-only control use `Icon::icon_button`, which
requires an action label and supplies both its screen-reader label and hover tooltip (an empty
label falls back to the icon's action name). Standalone images also carry an alternative label.
Buttons keep their existing enabled conditions, commands and action tooltips.

The `icon_size` and `icon_large_size` tokens are 16 and 24 screen points, `icon_rail_size` (18) is for
toolbars and `icon_small_size` (14) for a mark beside a word. `icon_stroke` is `"2"`
in the source SVG's 24-unit coordinates and drawn at 1.75; it is textual because the shared SVG preparation API
substitutes that exact attribute. Both themes share this stroke. The intermediate white mask
is tinted with the theme's `text` colour at draw time, including inside disabled controls.
Never add a coloured icon asset or bake a fixed-resolution icon bitmap into a control.
