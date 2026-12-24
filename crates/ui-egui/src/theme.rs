//! Theme tokens: every colour, radius and spacing the shell paints with, in one place.
//!
//! The values and their rationale are documented in `docs/ui-design.md`; change both together.

use egui::{Color32, CornerRadius, Shadow, Stroke};

/// Which palette the shell paints with. Dark is the default (the reference look).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeKind {
    #[default]
    Dark,
    Light,
}

/// Design tokens. Sizes are in points at 100% canvas zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    /// Infinite canvas background.
    pub canvas_bg: Color32,
    /// Grid dots on the canvas.
    pub grid_dot: Color32,
    /// Floating surfaces over the canvas: bars, menus, panels and dialogs, with their outline.
    /// Draw them with [`panel_frame`], which adds the corners and the shadow.
    pub panel_fill: Color32,
    pub panel_stroke: Color32,
    /// A divider inside a surface, and the outline of a group within a panel.
    pub hairline: Color32,
    /// Node card body, and its title row.
    pub card_fill: Color32,
    pub card_head: Color32,
    /// The fine line that gives a card its edge: light along the inner top in the dark theme, a
    /// dark outline in the light one.
    pub card_edge: Color32,
    /// `card_edge` goes all the way round rather than along the top.
    pub card_edge_round: bool,
    /// The accent ring of a selected card, outside it, in screen points.
    pub selection_ring: f32,
    /// The outline of a card too small to have a shadow, under the pointer and selected.
    pub card_stroke: Color32,
    pub card_stroke_hover: Color32,
    pub card_stroke_selected: Color32,
    /// Text inside cards and panels.
    pub text: Color32,
    /// Secondary text: the label above a card, hints. Never on `control_fill_pressed`, where it is
    /// under 4.5:1 in the dark theme: a pressed or chosen control uses `text`.
    pub text_muted: Color32,
    /// Text of a control that is switched off; nothing else, it is under 4.5:1.
    pub text_off: Color32,
    /// The `+` output handle on a card's edge.
    pub handle_fill: Color32,
    /// The one accent, a warm near-white (near-black in the light theme): the main button of a
    /// surface, the run button, focus and selection. Every other colour means a data type, a
    /// state or a person.
    pub accent: Color32,
    /// Text and icons on `accent`, and the accent under the pointer and held down.
    pub accent_ink: Color32,
    pub accent_hover: Color32,
    pub accent_pressed: Color32,
    /// Status words and links. The same as `text`: a state's colour goes on its icon, not its word,
    /// and a link is told apart by its underline.
    pub accent_text: Color32,
    /// Background of a highlighted row (the palette's).
    pub selection_fill: Color32,
    /// Text on `selection_fill`: at least 4.5:1 against it.
    pub selection_text: Color32,
    /// Translucent fill of the box-select rectangle (outlined with `accent`).
    pub marquee_fill: Color32,
    /// The painted area in the mask editor (#102), at full mask strength.
    pub mask_overlay: Color32,
    /// Finished and in order.
    pub done: Color32,
    /// Errors and failed states in chrome (not the accent, which reads as a highlight).
    pub danger: Color32,
    /// The last step of something that can't be undone: this fill, under `danger_ink`, and the same
    /// under the pointer and held down.
    pub danger_fill: Color32,
    pub danger_fill_hover: Color32,
    pub danger_fill_pressed: Color32,
    pub danger_ink: Color32,
    /// The light that runs along a wire while its job runs.
    pub current: Color32,
    /// Over the canvas behind a dialog, and only there.
    pub scrim: Color32,
    /// A chip on a picture and its text, readable over any picture.
    pub chip_fill: Color32,
    pub chip_text: Color32,
    /// The badge on a card whose result no longer matches its inputs (its text is `card_fill`).
    pub stale: Color32,
    /// Noodle and port colours by the modality they carry.
    pub wire_text: Color32,
    pub wire_image: Color32,
    pub wire_video: Color32,
    pub wire_audio: Color32,
    pub wire_mesh: Color32,
    pub wire_document: Color32,
    pub wire_style: Color32,
    /// A sound card's waveform where it hasn't played yet; the played part is `wire_audio`.
    pub waveform: Color32,

    pub tag_colors: [Color32; 8],
    /// Each other person in a shared project (#120): their pointer, name and selection, picked
    /// by their place in the room.
    pub presence_colors: [Color32; 8],
    /// The name on a person's pointer, over their colour.
    pub presence_ink: Color32,
    /// How tall another person's pointer is drawn, in screen points.
    pub presence_pointer: f32,
    /// The outline round a card another person has selected, and how far outside the card it
    /// starts: clear of the keyboard focus ring.
    pub presence_ring: f32,
    pub presence_gap: f32,
    /// The outline round another person's pointer, in `presence_ink`.
    pub presence_outline: f32,
    /// The size of a person's initial beside the Share chip.
    pub presence_avatar: f32,
    pub tag_marker_width: f32,
    pub tag_panel_width: f32,
    pub tag_panel_height: f32,
    pub tag_row_height: f32,

    /// Fields (#66): header band, padding round members, smallest resize, and fill alpha.
    pub field_header_height: f32,
    pub field_padding: f32,
    pub field_min_width: f32,
    pub field_min_height: f32,
    pub field_fill_opacity: f32,
    /// The batch items review window's width (#92).
    pub batch_review_width: f32,
    /// The width of one result in the batch items review's Cross grid, and its height when the
    /// results are images.
    pub batch_review_cell: f32,
    pub search_width: f32,
    pub search_height: f32,
    /// The File menu's width (#1123): its entries, their shortcuts and a storage problem's text.
    pub file_menu_width: f32,
    /// The project menu, whose rows carry shortcuts and states.
    pub project_menu_width: f32,
    /// The narrowest menu of a few short choices.
    pub choice_menu_width: f32,
    pub comments_height: f32,
    /// The shader editor window (#90): its width, its source area's height, a parameter name field's width.
    pub shader_editor_width: f32,
    pub shader_editor_height: f32,
    pub shader_name_width: f32,
    /// The most height a compiler message takes before it scrolls.
    pub shader_message_height: f32,
    pub comment_marker_size: f32,
    pub comment_marker_tail: f32,
    pub comment_marker_ring: f32,
    pub comment_marker_gap: f32,
    pub comment_marker_radius: u8,
    /// The agent sidebar's width (#114): where it opens, and the narrowest it can be dragged.
    /// It never takes more than `agent_max_fraction` of the window (#1115).
    pub agent_width: f32,
    pub agent_min_width: f32,
    pub agent_max_fraction: f32,
    /// How high the sidebar has to be for its answers and its settings to keep their place beside a
    /// list; in a lower window they scroll with it.
    pub agent_roomy_height: f32,
    /// Below this width or height the window is small: tighter bars, panels that fill it, and, below the
    /// height, no map (#1115).
    pub minimap_hide_width: f32,
    pub minimap_hide_height: f32,
    /// The map above the zoom pill.
    pub minimap_width: f32,
    pub minimap_height: f32,
    /// The zoom pill: room for three buttons and the largest zoom.
    pub zoom_pill_width: f32,
    pub zoom_pill_height: f32,
    pub navigation_toolbar_height: f32,
    pub navigation_margin: f32,
    pub navigation_gap: f32,
    pub fit_padding: f32,
    pub layout_gap: f32,
    pub minimap_node_min: f32,

    /// Distance between grid dots, at 100% zoom.
    pub grid_spacing: f32,
    /// Grid dot radius, in screen points (dots do not scale with zoom).
    pub grid_dot_radius: f32,
    /// Corner radii, from small to large: a key cap or thumbnail, an icon tile or segment, a
    /// control or picture, a floating surface, a card. A shape inside another takes the outer
    /// radius less the margin between them.
    pub key_radius: u8,
    pub tile_radius: u8,
    pub control_radius: u8,
    pub panel_radius: u8,
    pub card_radius: u8,
    /// Spacing, with nothing in between: parts of one thing, neighbours, groups, sections, blocks.
    pub space_xs: f32,
    pub space_s: f32,
    pub space_m: f32,
    pub space_l: f32,
    pub space_xl: f32,
    /// Padding inside a dialog.
    pub dialog_padding: f32,
    /// Above and below a button's text, and the side of a checkbox and of its mark.
    pub button_padding_y: f32,
    pub check_size: f32,
    pub check_mark_size: f32,
    /// Beside a button's text: on a card, in a panel, in the rail and toolbars.
    pub button_padding_x: [f32; 3],
    /// A switch's track, the corners of a checkbox and the height of a key cap with its letters.
    pub switch_width: f32,
    pub switch_height: f32,
    pub check_radius: u8,
    pub key_cap_height: f32,
    pub key_cap_size: f32,
    /// A row for something made or found (a job, a model), and the picture that leads it.
    pub object_row_height: f32,
    /// The same in a long list to choose from, such as the models.
    pub object_row_low: f32,
    pub object_picture: f32,
    /// How wide a panel of rows opens, such as the queue.
    pub side_panel_width: f32,
    /// How narrow and how wide a person can make the dock, and the canvas it always leaves.
    pub dock_min_width: f32,
    pub dock_max_width: f32,
    pub dock_canvas_width: f32,
    /// A chart in a panel, its scale and its days included, and its widest bar.
    pub chart_height: f32,
    pub chart_bar_width: f32,
    /// The widest a tooltip gets before it wraps.
    pub tooltip_width: f32,
    /// Heights: an icon button on a card, a card's rows, controls in panels and dialogs, the rail
    /// and toolbars, bars and panel headers.
    pub icon_button_height: f32,
    pub card_row_height: f32,
    pub control_height: f32,
    pub rail_height: f32,
    pub bar_height: f32,
    /// A bar in a small window.
    pub bar_height_small: f32,
    /// The tool rail, and the rail of a small window.
    pub rail_width: f32,
    pub rail_width_small: f32,
    /// Narrower or lower than this a window has room for the project bar, one bar of actions and
    /// one button.
    pub tiny_width: f32,
    pub tiny_height: f32,
    /// Two shadows each, a tight one for contact and a wide one for height: under a card, and
    /// under a floating surface.
    pub shadow_card: [Shadow; 2],
    pub shadow_float: [Shadow; 2],
    /// How far a card's top is lifted above its saved position, for the title row.
    pub card_lift: f32,
    /// A bypassed card's outline: width, dash and gap, in `control_stroke`.
    pub bypass_dash: [f32; 3],
    /// Its rows, which are outlines too, how much of its picture is left, and the dots that carry a
    /// wire through it: their size and how far apart they are.
    pub bypass_row: Color32,
    pub bypass_picture: f32,
    pub bypass_dots: [f32; 2],
    /// The icon tile before a card's title.
    pub card_tile: f32,
    /// How tall a card's title row is, inside the card at its top.
    pub card_head_height: f32,
    /// The half-round recess in a card's edge that a port's dot sits in.
    pub socket_radius: f32,
    /// How much of its type's colour an icon tile's fill takes.
    pub tile_tint: f32,
    /// How much a wire keeps of its colour while something it doesn't touch is selected.
    pub wire_rest: f32,
    /// Motion, in seconds: hover and press colours, a menu or panel opening, a result settling in.
    pub motion_press: f32,
    pub motion_open: f32,
    pub motion_settle: f32,
    /// How fast the light runs along a wire, in points a second.
    pub current_speed: f32,
    /// A floating panel's header band, title and close button included: how far a panel that
    /// opens over another steps down so the one beneath keeps its header in view (#957).
    pub panel_cascade: f32,
    /// Inner padding of a card.
    pub card_padding: f32,
    /// Gap between the label and the top of its card.
    pub label_gap: f32,
    /// Text sizes: section heads and the title above a card, labels and hints, everything else,
    /// and the title of a panel or dialog.
    pub caps_size: f32,
    pub label_size: f32,
    pub body_size: f32,
    pub title_size: f32,
    pub handle_radius: f32,
    pub card_width: f32,
    /// Duplicate displacement in world points, independent of zoom.
    pub duplicate_offset: f32,
    /// Legacy creation seed baseline; not a card geometry or placement budget.
    pub card_min_height: f32,
    /// Generation composer body budget including card padding.
    pub composer_body_height: f32,
    /// Maximum parameter body, including padding; previews and history reserve separate space.
    pub card_max_height: f32,
    /// Height of the image preview at the top of a card that shows an image (#386).
    pub card_preview_height: f32,
    /// Width of a modal question such as the startup recovery prompt (#408).
    pub dialog_width: f32,
    /// How wide the quick-add palette opens.
    pub palette_width: f32,
    /// Starting size of the model picker; its list fills the rest and the window can be resized.
    pub model_picker_width: f32,
    pub model_picker_height: f32,
    pub control_row_height: f32,
    pub control_gap: f32,
    /// Control icons in screen points; SVG strokes are in their 24-unit view box.
    pub icon_size: f32,
    /// In the rail and toolbars, and the small mark in a tile, a checkbox or beside a word.
    pub icon_rail_size: f32,
    pub icon_small_size: f32,
    pub icon_large_size: f32,
    pub icon_stroke: &'static str,
    /// Vertical button padding on cards, keeping native controls within the logical row budget.
    pub control_vertical_padding: f32,
    pub title_min_screen_px: f32,
    pub handle_min_screen_radius: f32,
    pub handle_stroke: f32,
    pub preview_chars: usize,
    pub text_rows: usize,
    /// Noodle stroke width (screen points; wider when selected).
    pub wire_width: f32,
    pub wire_width_selected: f32,
    /// Radius of an input port dot on a card's left edge, and its smallest on-screen radius.
    pub port_radius: f32,
    pub port_min_radius: f32,
    /// Input port ring width (screen points).
    pub port_stroke: f32,
    /// Extra width of the `card_stroke_selected` halo under a selected noodle.
    pub wire_halo: f32,
    /// The ring around inputs that accept the noodle being dragged: gap outside the port, width.
    pub drop_ring_gap: f32,
    pub drop_ring_width: f32,
    /// The `accent` ring around a port with keyboard focus, which is also where a keyboard
    /// connection would land (#1109), in screen points.
    pub port_focus_width: f32,
    /// The prompt composer on a generation card (#83): its fill, and the submit arrow's size.
    pub prompt_fill: Color32,
    pub submit_size: f32,
    /// Behind an `@` mention chip in a prompt being edited (#579).
    pub mention_fill: Color32,
    /// The toolbar over a selected generation card: its height and gap above the card (screen
    /// points), and the default width of the image viewer it opens.
    pub toolbar_height: f32,
    pub toolbar_gap: f32,
    pub viewer_width: f32,
    /// The PDF reader's thumbnail column width (#590).
    pub reader_thumb_width: f32,
    /// The side of a connected-media thumbnail above a text card's answer (#84), in world points.
    pub connected_thumb: f32,
    /// The sheet table (#163): its narrow checkbox and number columns, every other column but
    /// the prompt, the canvas list's height in the Sheets panel, its title field's width, and the
    /// side of a result thumbnail in the sheet's grid.
    pub sheet_index_width: f32,
    pub sheet_column_width: f32,
    pub sheet_title_width: f32,
    pub sheet_thumbnail: f32,
    /// How tall a row of a sheet's table is: two lines of its prompt.
    pub sheet_row_height: f32,
    /// The Layer Editor (#101): how wide its list of layers is at most, how near (screen
    /// points) an edge or centre snaps to a guide, and how far above a layer its rotate handle sits.
    pub layers_panel_width: f32,
    /// How wide the settings are at most in the editors that take the whole window.
    pub editor_settings_width: f32,
    pub layer_snap_distance: f32,
    pub layer_rotate_offset: f32,
    /// App mode (#95): the width of its form and side of a result or media thumbnail.
    pub app_form_width: f32,
    pub app_thumbnail: f32,
    /// The smallest pointer target on screen (#1114, WCAG 2.5.8): a badge's or avatar's hit
    /// rect grows to this square around its painted shape, at any zoom.
    pub min_target: f32,
    /// Half the width of a noodle's hit band, in screen points; only the hit area, not the line.
    pub noodle_hit: f32,
    /// The smallest on-screen height, in points, at which a card's controls still take clicks
    /// (#1114). Zoomed out further they keep their look, but clicks go to the card and hovering
    /// says to zoom in; the inspector edits the same parameters at full size.
    pub control_min_screen: f32,
    /// A button at rest, under the pointer and held down (#1112): its fill, and a soft outline.
    /// Quiet buttons (the bars, menus) opt out with `frame_when_inactive(false)`.
    pub control_fill: Color32,
    pub button_stroke: Color32,
    /// The outline of what takes a value (fields, checkboxes, switches): at least 3:1 on every
    /// surface, since an empty field has nothing else to show where it is.
    pub control_stroke: Color32,
    pub control_fill_hover: Color32,
    pub control_fill_pressed: Color32,
    /// A noodle under the pointer is drawn this wide, a little brighter, so it reads as clickable.
    pub wire_width_hover: f32,
    /// The Timeline editor (#109): the height of its clip track and time ruler, and how near
    /// (screen points) a clip's edge the pointer must be to trim it.
    pub timeline_track_height: f32,
    pub timeline_ruler_height: f32,
    pub timeline_trim_grip: f32,
    /// The keyboard focus ring on painted canvas widgets (#1108): its width and its gap outside
    /// the widget, in screen points at any zoom.
    pub focus_ring_width: f32,
    pub focus_ring_gap: f32,
    /// Stroke widths (#1124): a hairline outline (panel and frame edges, guides), a medium line
    /// (a playhead, a traced shape) and a strong one (a chosen thumbnail or clip, a drop marker).
    pub stroke_hairline: f32,
    pub stroke_medium: f32,
    pub stroke_strong: f32,
    /// A heading in an overlay (the drop hint), and the large message on an empty deck slide.
    pub heading_size: f32,
    pub display_size: f32,
    /// How far a thumbnail's image sits inside its outline, and the radius of a small swatch.
    pub inset: f32,
    /// How much a dimmed fill keeps of its colour (`gamma_multiply`), for a shape drawn behind
    /// what is being edited.
    pub dim: f32,
    /// A number inside a round badge, as a fraction of the badge's radius (input order badges).
    pub badge_text_ratio: f32,
    /// The widest a notice (#1110) gets, without its frame.
    pub notice_width: f32,
}

const fn rgb(hex: u32) -> Color32 {
    let [_, r, g, b] = hex.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

const fn rgba(hex: u32, alpha: u8) -> Color32 {
    let [_, r, g, b] = hex.to_be_bytes();
    Color32::from_rgba_unmultiplied_const(r, g, b, alpha)
}

/// A tight shadow and a wide one below it, in black at the given strengths.
const fn shadows(near: (i8, u8, u8), far: (i8, u8, u8)) -> [Shadow; 2] {
    [
        Shadow { offset: [0, near.0], blur: near.1, spread: 0, color: Color32::from_black_alpha(near.2) },
        Shadow { offset: [0, far.0], blur: far.1, spread: 0, color: Color32::from_black_alpha(far.2) },
    ]
}

pub const DARK: Tokens = Tokens {
    canvas_bg: rgb(0x0b0b0d),
    grid_dot: rgb(0x2a2a30),
    panel_fill: rgb(0x26262b),
    panel_stroke: rgb(0x3e3e46),
    hairline: rgb(0x33333a),
    card_fill: rgb(0x202024),
    card_head: rgb(0x19191c),
    card_edge: rgba(0xffffff, 0x0f),
    card_edge_round: false,
    selection_ring: 2.0,
    card_stroke: rgb(0x2d2d31),
    card_stroke_hover: rgb(0x7e7e89),
    card_stroke_selected: rgb(0xf4f0e7),
    text: rgb(0xededf0),
    text_muted: rgb(0xa5a5b0),
    text_off: rgb(0x6e6e78),
    handle_fill: rgb(0x0b0b0d),
    accent: rgb(0xf4f0e7),
    accent_ink: rgb(0x1a1917),
    accent_hover: rgb(0xffffff),
    accent_pressed: rgb(0xd8d4cb),
    accent_text: rgb(0xededf0),
    selection_fill: rgb(0x393940),
    selection_text: rgb(0xededf0),
    marquee_fill: rgba(0xf4f0e7, 0x1a),
    mask_overlay: rgba(0x4cc38a, 0x99),
    danger: rgb(0xfd827b),
    done: rgb(0x72cf8e),
    danger_fill: rgb(0xcf3631),
    danger_fill_hover: rgb(0xd1403b),
    danger_fill_pressed: rgb(0xb6302b),
    danger_ink: rgb(0xffffff),
    current: rgb(0xfffdf6),
    scrim: rgba(0x000000, 0x85),
    chip_fill: rgba(0x0c0c0e, 0xc2),
    chip_text: Color32::WHITE,
    stale: rgb(0xf5b34c),
    wire_text: rgb(0xd6bf7c),
    wire_image: rgb(0x5eb6f8),
    wire_video: rgb(0xc097f5),
    wire_audio: rgb(0xf68e69),
    wire_mesh: rgb(0x56c6a0),
    wire_document: rgb(0xaaadbd),
    wire_style: rgb(0xf087b4),
    waveform: rgb(0x7b4c3d),
    presence_colors: [
        Color32::from_rgb(255, 122, 104),
        Color32::from_rgb(255, 184, 77),
        Color32::from_rgb(120, 214, 120),
        Color32::from_rgb(77, 208, 225),
        Color32::from_rgb(130, 160, 255),
        Color32::from_rgb(200, 130, 255),
        Color32::from_rgb(255, 128, 196),
        Color32::from_rgb(220, 220, 110),
    ],
    presence_ink: rgb(0x16161a),
    presence_pointer: 20.0,
    presence_ring: 2.0,
    presence_gap: 5.0,
    presence_outline: 1.0,
    presence_avatar: 20.0,
    tag_colors: [
        Color32::from_rgb(240, 132, 141),
        Color32::from_rgb(235, 162, 94),
        Color32::from_rgb(224, 201, 102),
        Color32::from_rgb(126, 199, 131),
        Color32::from_rgb(96, 198, 190),
        Color32::from_rgb(118, 170, 240),
        Color32::from_rgb(183, 148, 231),
        Color32::from_rgb(225, 142, 194),
    ],
    tag_marker_width: 5.0,
    tag_panel_width: 280.0,
    tag_panel_height: 320.0,
    tag_row_height: 24.0,
    field_header_height: 32.0,
    field_padding: 32.0,
    field_min_width: 160.0,
    field_min_height: 96.0,
    field_fill_opacity: 0.10,
    batch_review_width: 520.0,
    batch_review_cell: 96.0,
    search_width: 420.0,
    search_height: 72.0,
    file_menu_width: 260.0,
    project_menu_width: 272.0,
    choice_menu_width: 180.0,
    comments_height: 500.0,
    shader_editor_width: 560.0,
    shader_editor_height: 240.0,
    shader_name_width: 90.0,
    shader_message_height: 96.0,
    comment_marker_size: 30.0,
    comment_marker_tail: 6.0,
    comment_marker_ring: 3.0,
    comment_marker_gap: 12.0,
    comment_marker_radius: 6,
    agent_width: 360.0,
    agent_min_width: 280.0,
    agent_max_fraction: 0.5,
    agent_roomy_height: 560.0,
    minimap_hide_width: 720.0,
    minimap_hide_height: 480.0,
    minimap_width: 200.0,
    minimap_height: 120.0,
    zoom_pill_width: 160.0,
    zoom_pill_height: 36.0,
    navigation_toolbar_height: 30.0,
    navigation_margin: 12.0,
    navigation_gap: 6.0,
    layout_gap: 64.0,
    fit_padding: 24.0,
    minimap_node_min: 2.0,
    grid_spacing: 20.0,
    grid_dot_radius: 1.0,
    card_radius: 16,
    key_radius: 4,
    tile_radius: 6,
    control_radius: 8,
    panel_radius: 12,
    space_xs: 4.0,
    space_s: 8.0,
    space_m: 12.0,
    space_l: 16.0,
    space_xl: 24.0,
    dialog_padding: 20.0,
    button_padding_y: 7.0,
    check_size: 18.0,
    check_mark_size: 10.0,
    button_padding_x: [10.0, 12.0, 14.0],
    switch_width: 32.0,
    switch_height: 20.0,
    check_radius: 5,
    key_cap_height: 18.0,
    key_cap_size: 11.0,
    object_row_height: 56.0,
    object_row_low: 52.0,
    object_picture: 40.0,
    side_panel_width: 360.0,
    dock_min_width: 320.0,
    dock_max_width: 480.0,
    dock_canvas_width: 200.0,
    chart_height: 148.0,
    chart_bar_width: 24.0,
    tooltip_width: 320.0,
    icon_button_height: 24.0,
    card_row_height: 28.0,
    control_height: 32.0,
    rail_height: 36.0,
    bar_height: 44.0,
    bar_height_small: 36.0,
    rail_width: 48.0,
    rail_width_small: 40.0,
    tiny_width: 480.0,
    tiny_height: 320.0,
    shadow_card: shadows((2, 3, 102), (10, 28, 115)),
    shadow_float: shadows((2, 6, 102), (16, 40, 115)),
    card_lift: 18.0,
    bypass_dash: [1.5, 5.0, 5.0],
    bypass_row: rgb(0x33333a),
    bypass_picture: 0.4,
    bypass_dots: [2.5, 8.0],
    card_tile: 22.0,
    card_head_height: 36.0,
    socket_radius: 9.0,
    tile_tint: 0.16,
    wire_rest: 0.72,
    motion_press: 0.09,
    motion_open: 0.16,
    motion_settle: 0.26,
    current_speed: 160.0,
    panel_cascade: 44.0,
    card_padding: 16.0,
    label_gap: 6.0,
    caps_size: 10.5,
    label_size: 12.0,
    body_size: 13.0,
    title_size: 15.0,
    handle_radius: 10.0,
    card_width: 320.0,
    duplicate_offset: 40.0,
    card_min_height: 220.0,
    composer_body_height: 220.0,
    card_max_height: 720.0,
    card_preview_height: 180.0,
    dialog_width: 440.0,
    palette_width: 552.0,
    model_picker_width: 456.0,
    model_picker_height: 640.0,
    control_row_height: 64.0,
    control_gap: 6.0,
    icon_size: 16.0,
    icon_rail_size: 18.0,
    icon_small_size: 14.0,
    icon_large_size: 24.0,
    icon_stroke: "1.75",
    control_vertical_padding: 2.0,
    title_min_screen_px: 9.5,
    handle_min_screen_radius: 5.0,
    handle_stroke: 1.5,
    preview_chars: 480,
    text_rows: 6,
    wire_width: 2.0,
    wire_width_selected: 3.5,
    port_radius: 5.0,
    port_min_radius: 3.0,
    port_stroke: 2.0,
    min_target: 24.0,
    noodle_hit: 12.0,
    control_min_screen: 16.0,
    control_fill: rgb(0x2d2d33),
    button_stroke: rgb(0x3e3e46),
    control_stroke: rgb(0x7e7e89),
    control_fill_hover: rgb(0x393940),
    control_fill_pressed: rgb(0x45454d),
    wire_width_hover: 3.0,
    wire_halo: 2.0,
    drop_ring_gap: 3.0,
    drop_ring_width: 1.5,
    port_focus_width: 2.5,
    prompt_fill: rgb(0x161619),
    submit_size: 28.0,
    mention_fill: rgb(0x2d2d33),
    toolbar_height: 36.0,
    toolbar_gap: 10.0,
    viewer_width: 720.0,
    reader_thumb_width: 112.0,
    focus_ring_width: 2.0,
    focus_ring_gap: 2.0,
    connected_thumb: 40.0,
    sheet_index_width: 32.0,
    sheet_column_width: 120.0,
    sheet_title_width: 250.0,
    sheet_thumbnail: 160.0,
    sheet_row_height: 56.0,
    layers_panel_width: 250.0,
    editor_settings_width: 280.0,
    layer_snap_distance: 6.0,
    layer_rotate_offset: 24.0,
    app_form_width: 640.0,
    app_thumbnail: 120.0,
    timeline_track_height: 84.0,
    timeline_ruler_height: 22.0,
    timeline_trim_grip: 6.0,
    stroke_hairline: 1.0,
    stroke_medium: 1.5,
    stroke_strong: 2.0,
    heading_size: 20.0,
    display_size: 24.0,
    inset: 2.0,
    dim: 0.6,
    badge_text_ratio: 1.2,
    notice_width: 420.0,
};

pub const LIGHT: Tokens = Tokens {
    canvas_bg: rgb(0xececee),
    grid_dot: rgb(0xcacad0),
    panel_fill: rgb(0xffffff),
    panel_stroke: rgb(0xd9d9de),
    hairline: rgb(0xe2e2e6),
    card_fill: rgb(0xffffff),
    card_head: rgb(0xf7f7f8),
    card_edge: rgba(0x000000, 0x14),
    card_edge_round: true,
    card_stroke: rgb(0xd9d9de),
    card_stroke_hover: rgb(0x82828c),
    card_stroke_selected: rgb(0x1d1c1a),
    text: rgb(0x1a1a1d),
    text_muted: rgb(0x5b5b65),
    text_off: rgb(0x9a9aa3),
    handle_fill: rgb(0xececee),
    accent: rgb(0x1d1c1a),
    accent_ink: rgb(0xfbf8f1),
    accent_hover: rgb(0x38362f),
    accent_pressed: rgb(0x000000),
    accent_text: rgb(0x1a1a1d),
    selection_fill: rgb(0xe2e2e6),
    selection_text: rgb(0x1a1a1d),
    marquee_fill: rgba(0x1d1c1a, 0x1a),
    mask_overlay: rgba(0x1f9d63, 0x99),
    danger: rgb(0xbe2323),
    done: rgb(0x15733c),
    danger_fill: rgb(0xbe2323),
    danger_fill_hover: rgb(0xc12e2e),
    danger_fill_pressed: rgb(0xa71f1f),
    danger_ink: rgb(0xffffff),
    current: rgb(0x0b3f63),
    scrim: rgba(0x1a1a1d, 0x47),
    stale: rgb(0x8d5406),
    wire_text: rgb(0x7c6a2b),
    wire_image: rgb(0x1476b2),
    wire_video: rgb(0x8059b0),
    wire_audio: rgb(0xaf4f2c),
    wire_mesh: rgb(0x007f60),
    wire_document: rgb(0x6a6c7a),
    wire_style: rgb(0xaa4a75),
    waveform: rgb(0xcd9886),
    presence_colors: [
        Color32::from_rgb(196, 52, 40),
        Color32::from_rgb(168, 92, 0),
        Color32::from_rgb(30, 122, 40),
        Color32::from_rgb(0, 112, 132),
        Color32::from_rgb(52, 82, 196),
        Color32::from_rgb(124, 52, 186),
        Color32::from_rgb(178, 36, 120),
        Color32::from_rgb(110, 104, 0),
    ],
    presence_ink: Color32::WHITE,
    tag_colors: [
        Color32::from_rgb(163, 45, 59),
        Color32::from_rgb(151, 79, 20),
        Color32::from_rgb(115, 95, 13),
        Color32::from_rgb(32, 108, 41),
        Color32::from_rgb(16, 104, 98),
        Color32::from_rgb(43, 94, 164),
        Color32::from_rgb(109, 63, 161),
        Color32::from_rgb(154, 53, 120),
    ],
    prompt_fill: rgb(0xf2f2f4),
    mention_fill: rgb(0xe2e2e6),
    control_fill: rgb(0xededf0),
    button_stroke: rgb(0xd9d9de),
    control_stroke: rgb(0x82828c),
    control_fill_hover: rgb(0xe2e2e6),
    control_fill_pressed: rgb(0xd5d5da),
    shadow_card: shadows((2, 3, 26), (10, 28, 31)),
    shadow_float: shadows((2, 6, 26), (16, 40, 31)),
    bypass_row: rgb(0xcacad0),
    tile_tint: 0.12,
    wire_rest: 0.86,
    ..DARK
};

impl Tokens {
    pub fn wire(&self, modality: nodecraft_types::Modality) -> Color32 {
        use nodecraft_types::Modality;
        match modality {
            Modality::Text => self.wire_text,
            Modality::Image => self.wire_image,
            Modality::Video => self.wire_video,
            Modality::Audio => self.wire_audio,
            Modality::Mesh => self.wire_mesh,
            Modality::Document => self.wire_document,
            Modality::Style => self.wire_style,
        }
    }
}

impl ThemeKind {
    pub fn tokens(self) -> &'static Tokens {
        match self {
            ThemeKind::Dark => &DARK,
            ThemeKind::Light => &LIGHT,
        }
    }
}

/// egui visuals for the shell's own widgets (menus, buttons, tooltips), built from the tokens.
pub fn visuals(kind: ThemeKind) -> egui::Visuals {
    let t = kind.tokens();
    let mut v = match kind {
        ThemeKind::Dark => egui::Visuals::dark(),
        ThemeKind::Light => egui::Visuals::light(),
    };
    v.panel_fill = t.canvas_bg;
    v.window_fill = t.panel_fill;
    v.window_stroke = Stroke::new(t.stroke_hairline, t.panel_stroke);
    v.window_corner_radius = CornerRadius::same(t.panel_radius);
    v.menu_corner_radius = CornerRadius::same(t.control_radius);
    // Edges resize a panel, and the pointer says so: no hatched corner.
    v.resize_corner_size = 0.0;
    // egui frames take one shadow, so its own windows get the wide one. A tooltip is one line high,
    // too low for it (see `wide_shadow`); menus ask for it themselves (`stock::menu_rows`).
    let [near, wide] = t.shadow_float;
    v.window_shadow = wide;
    v.popup_shadow = near;
    v.extreme_bg_color = t.prompt_fill;
    v.text_edit_bg_color = Some(t.prompt_fill);
    v.code_bg_color = t.prompt_fill;
    v.faint_bg_color = t.control_fill;
    v.weak_text_color = Some(t.text_muted);
    // The chosen one of several, and selected text. A text field with the keyboard is outlined in
    // the selection's stroke, which is also the colour of a chosen label.
    v.selection.bg_fill = t.control_fill_pressed;
    v.selection.stroke = Stroke::new(t.focus_ring_width, t.accent);
    v.text_cursor.stroke = Stroke::new(v.text_cursor.stroke.width, t.text);
    v.hyperlink_color = t.accent_text;
    v.warn_fg_color = t.stale;
    v.error_fg_color = t.danger;
    craft_ui::theme::WidgetPalette {
        noninteractive: t.panel_fill,
        inactive: t.control_fill,
        hovered: t.control_fill_hover,
        active: t.control_fill_pressed,
        open: t.control_fill_hover,
    }
    .apply_to(&mut v.widgets, CornerRadius::same(t.control_radius), Stroke::new(t.stroke_hairline, t.text));
    v.widgets.noninteractive.bg_stroke = Stroke::new(t.stroke_hairline, t.hairline);
    for widget in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        // A button is told by its fill; the outline only settles its edge (#1112, revised in
        // docs/decisions/2026-12-22-one-warm-accent-and-filled-buttons.md). What takes a value gets the strong outline
        // from `crate::stock`. Nothing grows under the pointer.
        widget.bg_stroke = Stroke::new(t.stroke_hairline, t.button_stroke);
        widget.expansion = 0.0;
    }
    // Slider rails and scroll bars, which egui paints with this fill and no outline.
    v.widgets.inactive.bg_fill = t.control_fill_pressed;
    v.widgets.hovered.bg_fill = t.control_stroke;
    v.widgets.active.bg_fill = t.text_muted;
    v
}

/// How a custom-painted control looks in its current state (#1112): the shell's own widgets get
/// this from egui; badges, the submit arrow, thumbnails and noodles ask here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Rest,
    Hovered,
    Pressed,
}

impl State {
    pub fn of(response: &egui::Response) -> Self {
        if response.is_pointer_button_down_on() {
            State::Pressed
        } else if response.hovered() {
            State::Hovered
        } else {
            State::Rest
        }
    }

    /// `base` lifted toward `toward` when hovered, further when pressed: a painted fill that
    /// keeps its meaning (a badge's warning colour) but answers the pointer.
    pub fn tint(self, base: Color32, toward: Color32) -> Color32 {
        match self {
            State::Rest => base,
            State::Hovered => base.lerp_to_gamma(toward, 0.18),
            State::Pressed => base.lerp_to_gamma(toward, 0.36),
        }
    }
}

/// Install the theme on a context. [`NodeCraftApp`](crate::NodeCraftApp) calls it for its own
/// window, at startup and in its frame when the theme changes.
pub fn apply(ctx: &egui::Context, kind: ThemeKind) {
    // egui keeps a style per light and dark mode, and follows the system between them unless told.
    ctx.set_theme(match kind {
        ThemeKind::Dark => egui::Theme::Dark,
        ThemeKind::Light => egui::Theme::Light,
    });
    crate::fonts::install(ctx);
    ctx.set_visuals(visuals(kind));
    let less = reduced_motion(ctx);
    ctx.all_styles_mut(|style| style_metrics(style, kind.tokens(), less));
    ctx.data_mut(|data| data.insert_temp(applied_id(), kind));
}

fn applied_id() -> egui::Id {
    egui::Id::new("nodecraft.theme.applied")
}

/// The theme [`apply`] last installed on `ctx`, if any.
pub fn applied(ctx: &egui::Context) -> Option<ThemeKind> {
    ctx.data(|data| data.get_temp(applied_id()))
}

fn motion_id() -> egui::Id {
    egui::Id::new("nodecraft.theme.less_motion")
}

/// Whether `ctx` was told to move as little as it can ([`set_reduced_motion`]).
pub fn reduced_motion(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp(motion_id())).unwrap_or(false)
}

/// Less motion on `ctx`: the next [`apply`] sets every animation time to 0, and anything that moves
/// by itself asks [`reduced_motion`] first.
pub fn set_reduced_motion(ctx: &egui::Context, less: bool) {
    ctx.data_mut(|data| data.insert_temp(motion_id(), less));
}

/// How long a control's colour takes to follow the pointer: no time at all with less motion.
pub fn press_time(ctx: &egui::Context) -> f32 {
    if reduced_motion(ctx) { 0.0 } else { applied(ctx).unwrap_or(ThemeKind::Dark).tokens().motion_press }
}

/// Text sizes, spacing and motion of egui's own widgets, so one the shell hasn't replaced still
/// belongs. egui's `Small` text (`.small()`, 9 pt by default) is never smaller than a label (#1124).
fn style_metrics(style: &mut egui::Style, t: &Tokens, less: bool) {
    use egui::{FontId, TextStyle, vec2};
    style.text_styles.extend([
        (TextStyle::Small, FontId::proportional(t.label_size)),
        (TextStyle::Body, FontId::proportional(t.body_size)),
        (TextStyle::Button, FontId::proportional(t.body_size)),
        (TextStyle::Heading, FontId::proportional(t.title_size)),
        (TextStyle::Monospace, FontId::monospace(t.label_size)),
    ]);
    // What egui fades by itself is mostly a menu or a panel that opens. The shell's own controls answer
    // the pointer in `press_time`.
    style.animation_time = if less { 0.0 } else { t.motion_open };
    style.scroll_animation = if less { egui::style::ScrollAnimation::none() } else { Default::default() };
    let spacing = &mut style.spacing;
    spacing.item_spacing = vec2(t.space_s, t.space_s);
    spacing.button_padding = vec2(t.space_m, t.button_padding_y);
    spacing.interact_size.y = t.control_height;
    spacing.window_margin = egui::Margin::from(t.space_l);
    // A tooltip's: menus have their own (`stock::menu_rows`).
    spacing.menu_margin = egui::Margin::symmetric(10, 6);
    spacing.menu_spacing = t.space_xs;
    spacing.icon_width = t.check_size;
    spacing.icon_width_inner = t.check_mark_size;
    spacing.icon_spacing = t.space_s;
    spacing.slider_rail_height = t.space_xs;
    spacing.tooltip_width = t.tooltip_width;
    // A thin handle that floats over the content and widens under the pointer, with no trough.
    spacing.scroll = egui::style::ScrollStyle {
        bar_width: t.space_s,
        floating_width: t.space_xs,
        floating_allocated_width: t.space_s,
        bar_inner_margin: t.space_xs / 2.0,
        bar_outer_margin: t.space_xs / 2.0,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        dormant_handle_opacity: 1.0,
        active_handle_opacity: 1.0,
        interact_handle_opacity: 1.0,
        ..egui::style::ScrollStyle::thin()
    };
}

/// A floating surface over the canvas, the one recipe for all of them: `panel_fill`, a hairline
/// `panel_stroke` edge, `panel_radius` corners, the float shadow and `card_padding` inside.
pub fn panel_frame(t: &Tokens) -> egui::Frame {
    // A frame takes one shadow: the wide one lifts it, the outline does the work of the tight one.
    let [_, wide] = t.shadow_float;
    egui::Frame::NONE
        .inner_margin(t.card_padding)
        .fill(t.panel_fill)
        .stroke(Stroke::new(t.stroke_hairline, t.panel_stroke))
        .corner_radius(t.panel_radius)
        .shadow(wide)
}

/// [`panel_frame`] for one row of controls, with the tight shadow: the wide one is broader than
/// such a bar is high. A bar that lies over panels paints that one with [`lift`].
pub fn bar_frame(t: &Tokens) -> egui::Frame {
    let [near, _] = t.shadow_float;
    panel_frame(t).shadow(near)
}

/// [`panel_frame`] painted at `rect`, for a surface that lays out its own content. The shadow
/// reaches outside `rect`, so the painter's clip has to allow it.
pub fn paint_panel(painter: &egui::Painter, rect: egui::Rect, t: &Tokens) {
    painter.add(wide_shadow(rect, t));
    paint_bar(painter, rect, t);
}

/// [`bar_frame`] painted at `rect`.
pub fn paint_bar(painter: &egui::Painter, rect: egui::Rect, t: &Tokens) {
    let corners = CornerRadius::same(t.panel_radius);
    let [near, _] = t.shadow_float;
    painter.add(near.as_shape(rect, corners));
    painter.rect(rect, corners, t.panel_fill, Stroke::new(t.stroke_hairline, t.panel_stroke), egui::StrokeKind::Inside);
}

/// The wide shadow of a bar or map that lies over panels, painted on the canvas rather than in the
/// bar's own layer: it lifts the bar off the canvas and never darkens a panel beside it.
pub fn lift(canvas: &egui::Painter, rect: egui::Rect, t: &Tokens) {
    canvas.add(wide_shadow(rect, t));
}

/// The wide float shadow of `rect`. egui rounds a shadow's corners by half its blur more than the
/// surface's, and draws a cross of lines through one whose corners then don't fit its height, so
/// the blur is no more than fits, and a surface too low for half of it has none.
pub fn wide_shadow(rect: egui::Rect, t: &Tokens) -> egui::Shape {
    let [_, wide] = t.shadow_float;
    let room = rect.width().min(rect.height()) - 2.0 * f32::from(t.panel_radius);
    if !(room.is_finite() && room >= f32::from(wide.blur) / 2.0) {
        return egui::Shape::Noop;
    }
    // A float cast to an integer keeps to its range.
    let blur = wide.blur.min(room as u8);
    Shadow { blur, ..wide }.as_shape(rect, CornerRadius::same(t.panel_radius)).into()
}

/// A group inside a panel or window (#1124): set off by a hairline, lying on the panel rather than
/// floating over it.
pub fn group_frame(t: &Tokens) -> egui::Frame {
    egui::Frame::NONE.inner_margin(t.space_m).stroke(Stroke::new(t.stroke_hairline, t.hairline)).corner_radius(t.control_radius)
}

/// `rect` grown, about its centre, to at least `side` × `side`: a hit rect for a small painted
/// shape (#1114). A rect already as large is returned unchanged.
pub fn at_least(rect: egui::Rect, side: f32) -> egui::Rect {
    let side = if side.is_finite() { side.max(0.0) } else { 0.0 };
    let grow = egui::vec2((side - rect.width()).max(0.0), (side - rect.height()).max(0.0)) * 0.5;
    rect.expand2(grow)
}

impl Tokens {
    pub fn marquee_stroke(&self) -> Stroke {
        Stroke::new(self.stroke_hairline, self.accent)
    }

    pub fn tag_color(&self, color: Option<&str>) -> Color32 {
        crate::tags::PALETTE.iter().position(|(id, _)| Some(*id) == color).and_then(|i| self.tag_colors.get(i)).copied().unwrap_or(self.text_muted)
    }
}

/// The crate's source files without their tests, for the tests that keep a rule over all of them.
#[cfg(test)]
pub(crate) fn shell_sources() -> Vec<(std::path::PathBuf, String)> {
    let mut stack = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    let mut sources = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if path.is_dir() {
                stack.push(path);
            } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") && !path.components().any(|c| c.as_os_str() == "tests") {
                let text = std::fs::read_to_string(&path).unwrap();
                sources.push((path, non_test_code(&text).to_string()));
            }
        }
    }
    sources
}

/// `text` without its inline test modules (`#[cfg(test)] mod x { … }` to the end of the file),
/// for source guards. A `#[cfg(test)] mod x_tests;` declaration doesn't end the code.
#[cfg(test)]
pub(crate) fn non_test_code(text: &str) -> &str {
    let mut from = 0;
    while let Some(at) = text.get(from..).and_then(|rest| rest.find("#[cfg(test)]")).map(|found| found + from) {
        let after = text.get(at + "#[cfg(test)]".len()..).unwrap_or_default().trim_start();
        let line = after.lines().next().unwrap_or_default();
        if line.contains("mod ") && line.trim_end().ends_with('{') {
            return text.get(..at).unwrap_or_default();
        }
        from = at + 1;
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG relative luminance contrast ratio.
    fn contrast(a: Color32, b: Color32) -> f32 {
        fn lum(c: Color32) -> f32 {
            let ch = |v: u8| {
                let s = f32::from(v) / 255.0;
                if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
        }
        let (hi, lo) = {
            let (x, y) = (lum(a), lum(b));
            if x > y { (x, y) } else { (y, x) }
        };
        (hi + 0.05) / (lo + 0.05)
    }

    /// The design's contrast table: every pair the shell draws, and the least it may be. Text and
    /// words want 4.5:1; controls, wires, focus and state icons 3:1.
    #[test]
    fn the_contrast_table_holds_in_both_themes() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            let surfaces = [
                ("canvas", t.canvas_bg),
                ("card", t.card_fill),
                ("card head", t.card_head),
                ("field", t.prompt_fill),
                ("panel", t.panel_fill),
                ("control", t.control_fill),
                ("hovered control", t.control_fill_hover),
            ];
            let mut wrong = Vec::new();
            let mut check = |what: String, front: Color32, back: Color32, least: f32| {
                let ratio = contrast(front, back);
                if ratio < least {
                    wrong.push(format!("{what}: {ratio:.2} < {least}"));
                }
            };
            for (name, back) in surfaces {
                check(format!("text on {name}"), t.text, back, 7.0);
                check(format!("muted text on {name}"), t.text_muted, back, 4.5);
                check(format!("accent on {name}"), t.accent, back, 3.0);
                check(format!("done on {name}"), t.done, back, 4.5);
                check(format!("stale on {name}"), t.stale, back, 4.5);
                check(format!("danger on {name}"), t.danger, back, 4.5);
            }
            check("text on a pressed control".into(), t.text, t.control_fill_pressed, 7.0);
            for (name, back) in surfaces.into_iter().filter(|(name, _)| *name != "hovered control") {
                check(format!("control outline on {name}"), t.control_stroke, back, 3.0);
            }
            for (name, back) in [("accent", t.accent), ("hovered accent", t.accent_hover), ("pressed accent", t.accent_pressed)] {
                check(format!("accent ink on {name}"), t.accent_ink, back, 7.0);
            }
            for (name, back) in [("danger", t.danger_fill), ("hovered danger", t.danger_fill_hover), ("pressed danger", t.danger_fill_pressed)] {
                check(format!("text on the {name} fill"), t.danger_ink, back, 4.5);
            }
            for (name, picture) in [("a white picture", Color32::WHITE), ("a black picture", Color32::BLACK)] {
                check(format!("chip text on {name}"), t.chip_text, picture.blend(t.chip_fill), 7.0);
            }
            for modality in modalities() {
                let color = t.wire(modality);
                check(format!("{modality:?} wire on the canvas"), color, t.canvas_bg, 4.0);
                check(format!("{modality:?} icon on a card"), color, t.card_fill, 4.5);
                check(format!("{modality:?} icon on its tile"), color, t.card_fill.lerp_to_gamma(color, t.tile_tint), 3.0);
                check(format!("{modality:?} wire at rest beside a selection"), t.canvas_bg.lerp_to_gamma(color, t.wire_rest), t.canvas_bg, 3.0);
            }
            assert!(wrong.is_empty(), "{kind:?}: {wrong:#?}");
        }
    }

    /// Surfaces are told apart, a dialog's scrim leaves the canvas recognisable, and only what is
    /// switched off is under the reading contrast.
    #[test]
    fn surfaces_step_up_from_the_canvas() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            assert!(contrast(t.card_fill, t.canvas_bg) >= 1.15, "{kind:?} a card leaves the canvas");
            assert!(contrast(t.panel_fill, t.canvas_bg) >= 1.15, "{kind:?} a panel leaves the canvas");
            assert!((2.0..4.5).contains(&contrast(t.text_off, t.panel_fill)), "{kind:?} switched off");
            assert!((64..192).contains(&t.scrim.a()), "{kind:?} scrim");
            for [near, far] in [t.shadow_card, t.shadow_float] {
                assert!(near.blur < far.blur && near.offset[1] < far.offset[1], "{kind:?} a tight shadow, then a wide one");
                assert!(near.color.a() > 0 && far.color.a() > 0, "{kind:?}");
            }
        }
        let radii = [DARK.key_radius, DARK.tile_radius, DARK.control_radius, DARK.panel_radius, DARK.card_radius];
        assert_eq!(radii, [4, 6, 8, 12, 16]);
        assert_eq!([DARK.space_xs, DARK.space_s, DARK.space_m, DARK.space_l, DARK.space_xl], [4.0, 8.0, 12.0, 16.0, 24.0]);
    }

    fn modalities() -> [nodecraft_types::Modality; 7] {
        use nodecraft_types::Modality;
        [Modality::Text, Modality::Image, Modality::Video, Modality::Audio, Modality::Mesh, Modality::Document, Modality::Style]
    }

    #[test]
    fn text_is_readable_on_cards_and_canvas() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            assert!(contrast(t.text, t.card_fill) >= 7.0, "{kind:?} body text");
            assert!(contrast(t.text_muted, t.canvas_bg) >= 4.5, "{kind:?} card label");
            assert!(contrast(t.text, t.control_fill) >= 7.0, "{kind:?} handle");
            assert!(contrast(t.text, t.prompt_fill) >= 7.0, "{kind:?} prompt");
            assert!(contrast(t.text_muted, t.prompt_fill) >= 4.5, "{kind:?} prompt hint");
            assert!(contrast(t.text, t.mention_fill) >= 7.0, "{kind:?} mention chip");
        }
    }

    #[test]
    fn selection_accent_text_and_hints_meet_wcag_aa() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            assert!(contrast(t.selection_text, t.selection_fill) >= 4.5, "{kind:?} selection: {}", contrast(t.selection_text, t.selection_fill));
            assert!(contrast(t.text, t.selection_fill) >= 4.5, "{kind:?} selected text in a field");
            for bg in [t.canvas_bg, t.panel_fill, t.card_fill] {
                assert!(contrast(t.accent_text, bg) >= 4.5, "{kind:?} accent text on {bg:?}: {}", contrast(t.accent_text, bg));
            }
            assert!(contrast(t.text_muted, t.control_fill_hover) >= 4.5, "{kind:?} hint on a hovered widget: {}", contrast(t.text_muted, t.control_fill_hover));
            assert!(contrast(t.text_muted, t.panel_fill) >= 4.5, "{kind:?} hint on a panel");
            assert!(contrast(t.text_muted, t.card_fill) >= 4.5, "{kind:?} hint on a card");
        }
    }

    #[test]
    fn no_egui_default_colour_is_left_unthemed() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            let v = visuals(kind);
            assert_eq!(v.selection.bg_fill, t.control_fill_pressed, "{kind:?}");
            assert!(contrast(v.selection.stroke.color, v.selection.bg_fill) >= 4.5, "{kind:?} the words of a chosen label");
            assert_eq!(v.text_edit_bg_color, Some(t.prompt_fill), "{kind:?}");
            assert_eq!(v.widgets.noninteractive.bg_stroke.color, t.hairline, "{kind:?} dividers");
            assert!(v.popup_shadow == t.shadow_float[0] && v.window_shadow == t.shadow_float[1], "{kind:?} shadows");
            assert_eq!(v.hyperlink_color, t.accent_text, "{kind:?}");
            assert_eq!(v.warn_fg_color, t.stale, "{kind:?}");
            assert_eq!(v.error_fg_color, t.danger, "{kind:?}");
            assert_eq!(v.text_cursor.stroke.color, t.text, "{kind:?}");
            for bg in [t.panel_fill, t.canvas_bg] {
                assert!(contrast(v.warn_fg_color, bg) >= 4.5, "{kind:?} warning text");
                assert!(contrast(v.error_fg_color, bg) >= 4.5, "{kind:?} error text");
            }
        }
    }

    /// egui's own widgets take their size, spacing and motion from the tokens too, in the style of
    /// either theme.
    #[test]
    fn stock_widgets_get_the_shells_sizes() {
        use egui::TextStyle;
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            let ctx = egui::Context::default();
            apply(&ctx, kind);
            let style = ctx.global_style();
            let size = |of: TextStyle| style.text_styles.get(&of).map(|font| font.size);
            assert_eq!((size(TextStyle::Body), size(TextStyle::Button), size(TextStyle::Heading)), (Some(13.0), Some(13.0), Some(15.0)), "{kind:?}");
            assert_eq!(style.spacing.interact_size.y, 32.0, "{kind:?}");
            assert_eq!(style.spacing.button_padding, egui::vec2(12.0, 7.0), "{kind:?}");
            assert_eq!(style.spacing.item_spacing, egui::vec2(8.0, 8.0), "{kind:?}");
            assert_eq!((style.animation_time, press_time(&ctx)), (t.motion_open, t.motion_press), "{kind:?}");
            assert_eq!(style.visuals, visuals(kind), "{kind:?}");
            let w = &style.visuals.widgets;
            assert!([w.inactive, w.hovered, w.active, w.open].iter().all(|widget| widget.expansion == 0.0), "{kind:?} nothing grows under the pointer");
        }
    }

    #[test]
    fn small_text_is_never_below_the_label_size() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let ctx = egui::Context::default();
            apply(&ctx, kind);
            let small = ctx.global_style().text_styles.get(&egui::TextStyle::Small).map(|font| font.size);
            assert_eq!(small, Some(kind.tokens().label_size), "{kind:?}");
        }
    }

    #[test]
    fn the_source_guards_skip_only_inline_test_modules() {
        let text = "#[cfg(test)]\nmod a_tests;\nfn real() {}\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n";
        assert_eq!(non_test_code(text), "#[cfg(test)]\nmod a_tests;\nfn real() {}\n");
        assert_eq!(non_test_code("fn only() {}"), "fn only() {}");
    }

    #[test]
    fn the_panel_frame_is_the_shared_recipe() {
        let t = &DARK;
        let frame = panel_frame(t);
        assert_eq!(frame.fill, t.panel_fill);
        assert_eq!(frame.stroke, Stroke::new(t.stroke_hairline, t.panel_stroke));
        assert_eq!(frame.corner_radius, CornerRadius::same(t.panel_radius));
        assert_eq!(frame.inner_margin, egui::Margin::same(16));
        assert_eq!(frame.shadow, t.shadow_float[1], "it floats");
        assert_eq!(group_frame(t).shadow, Shadow::NONE, "a group inside a panel lies on it");
        assert_eq!(bar_frame(t), frame.shadow(t.shadow_float[0]), "a bar has the tight one");
    }

    /// A shadow's corners, half its blur rounder than the surface's, fit the surface at any height.
    #[test]
    fn a_wide_shadow_is_never_broader_than_its_surface_allows() {
        for t in [&DARK, &LIGHT] {
            let mut last = 0.0;
            for height in (10..=200).map(|height| height as f32) {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, height));
                let egui::Shape::Rect(shadow) = wide_shadow(rect, t) else {
                    assert!(last == 0.0 && height < 48.0, "only a low surface goes without: {height}");
                    continue;
                };
                assert!(f32::from(shadow.corner_radius.nw) + shadow.blur_width / 2.0 <= height / 2.0, "{height}: {}", shadow.blur_width);
                assert!(shadow.blur_width >= last, "it only grows with the surface");
                last = shadow.blur_width;
            }
            assert_eq!(last, 40.0, "a panel has all of it");
            assert_eq!(wide_shadow(egui::Rect::NOTHING, t), egui::Shape::Noop);
            assert_eq!(wide_shadow(egui::Rect::NAN, t), egui::Shape::Noop);
        }
    }

    /// #1124: stroke widths come from tokens; a literal `Stroke::new(<number>, …)` outside this
    /// file and tests fails here.
    #[test]
    fn no_literal_stroke_widths_outside_the_theme() {
        let mut found = Vec::new();
        for (path, code) in crate::theme::shell_sources() {
            if path.ends_with("theme.rs") {
                continue;
            }
            for (n, line) in code.lines().enumerate() {
                if let Some(at) = line.find("Stroke::new(")
                    && line[at + "Stroke::new(".len()..].starts_with(|c: char| c.is_ascii_digit())
                {
                    found.push(format!("{}:{}", path.display(), n + 1));
                }
            }
        }
        assert!(found.is_empty(), "literal stroke widths: {found:#?}");
    }

    #[test]
    fn small_targets_grow_to_the_minimum_and_large_ones_stay() {
        let small = egui::Rect::from_center_size(egui::pos2(10.0, 10.0), egui::vec2(40.0, 19.0));
        let hit = at_least(small, DARK.min_target);
        assert_eq!(hit.center(), small.center());
        assert_eq!(hit.size(), egui::vec2(40.0, 24.0));
        let big = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(30.0, 30.0));
        assert_eq!(at_least(big, 24.0), big);
        assert_eq!(at_least(big, f32::NAN), big, "a hostile side changes nothing");
        const { assert!(DARK.min_target >= 24.0 && DARK.noodle_hit >= 10.0) };
    }

    #[test]
    fn a_button_is_filled_at_rest_and_each_state_differs() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            assert!(contrast(t.text, t.control_fill_pressed) >= 7.0, "{kind:?} text on a pressed button");
            let v = visuals(kind);
            assert_eq!(v.widgets.inactive.bg_stroke, Stroke::new(1.0, t.button_stroke));
            let fills = [v.widgets.inactive.weak_bg_fill, v.widgets.hovered.weak_bg_fill, v.widgets.active.weak_bg_fill];
            assert!(fills[0] != fills[1] && fills[1] != fills[2] && fills[0] != fills[2], "{kind:?} rest, hover and press differ");
            assert_ne!(v.widgets.inactive.weak_bg_fill, t.panel_fill, "{kind:?} a resting button isn't the panel");
        }
        assert_eq!(State::Rest.tint(DARK.stale, DARK.text), DARK.stale);
        assert_ne!(State::Hovered.tint(DARK.stale, DARK.text), State::Pressed.tint(DARK.stale, DARK.text));
    }

    #[test]
    fn the_focus_ring_stands_out_from_canvas_and_card() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            for bg in [t.canvas_bg, t.card_fill] {
                assert!(contrast(t.accent, bg) >= 3.0, "{kind:?} focus ring on {bg:?}: {}", contrast(t.accent, bg));
            }
            assert!(t.focus_ring_width >= 2.0, "{kind:?} WCAG 2.4.11 wants a ring at least 2 pt wide");
            assert!(t.focus_ring_gap >= 2.0, "{kind:?} it stands off, so it never looks like a selection");
            assert!(t.focus_ring_gap + t.focus_ring_width < t.presence_gap, "{kind:?} a gap stays before the presence ring");
        }
    }

    #[test]
    fn a_waveform_shows_on_its_ground_and_what_played_stands_out() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            // Its ground on a card.
            assert!(contrast(t.waveform, t.prompt_fill) >= 2.0, "{kind:?} waveform: {}", contrast(t.waveform, t.prompt_fill));
            assert!(contrast(t.wire_audio, t.canvas_bg) >= 3.0, "{kind:?} played");
            assert_ne!(t.waveform, t.wire_audio);
        }
    }

    #[test]
    fn tag_labels_contrast_on_every_surface() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            for color in t.tag_colors {
                for bg in [t.card_fill, visuals(kind).widgets.hovered.weak_bg_fill, t.panel_fill, t.canvas_bg] {
                    assert!(contrast(color, bg) >= 4.5, "{kind:?} {color:?} on {bg:?}: {}", contrast(color, bg));
                }
            }
        }
    }

    #[test]
    fn grid_and_card_edges_are_visible_but_quiet() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            let dots = contrast(t.grid_dot, t.canvas_bg);
            assert!((1.2..3.0).contains(&dots), "{kind:?} grid contrast {dots}");
            assert!(contrast(t.card_stroke_selected, t.canvas_bg) > contrast(t.card_stroke, t.canvas_bg), "{kind:?}");
        }
    }

    #[test]
    fn noodles_stand_out_and_modalities_differ() {
        let all = modalities();
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            for (i, a) in all.iter().enumerate() {
                // WCAG non-text contrast against both the canvas and card fill.
                assert!(contrast(t.wire(*a), t.canvas_bg) >= 3.0, "{kind:?} {a:?}");
                assert!(contrast(t.wire(*a), t.card_fill) >= 3.0, "{kind:?} {a:?} on card");
                for b in all.iter().skip(i + 1) {
                    assert_ne!(t.wire(*a), t.wire(*b), "{kind:?} {a:?} {b:?}");
                }
            }
        }
    }
}
