//! Theme tokens: every colour, radius and spacing the shell paints with, in one place.
//!
//! The values and their rationale are documented in `docs/ui-design.md`; change both together.

use egui::{Color32, CornerRadius, Stroke};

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
    /// Floating panels and menus over the canvas (rail, toolbars, zoom badge).
    pub panel_fill: Color32,
    pub panel_stroke: Color32,
    /// Node card body.
    pub card_fill: Color32,
    pub card_stroke: Color32,
    pub card_stroke_hover: Color32,
    pub card_stroke_selected: Color32,
    /// Text inside cards and panels.
    pub text: Color32,
    /// Secondary text: the uppercase label above a card, hints.
    pub text_muted: Color32,
    /// The `+` output handle on a card's edge.
    pub handle_fill: Color32,
    pub handle_glyph: Color32,
    /// Accent for focus and selection outside cards: strokes and fills, where 3:1 is enough.
    pub accent: Color32,
    /// The accent drawn as text (status words, marks): at least 4.5:1 on canvas, panel and card.
    pub accent_text: Color32,
    /// Background of a selected row or entry (`selectable_label`, the palette's highlighted row,
    /// the top bar's open panel) and of selected text.
    pub selection_fill: Color32,
    /// Text on `selection_fill`: at least 4.5:1 against it.
    pub selection_text: Color32,
    /// Translucent fill of the box-select rectangle (outlined with `accent`).
    pub marquee_fill: Color32,
    /// The painted area in the mask editor (#102), at full mask strength.
    pub mask_overlay: Color32,
    /// Errors and failed states in chrome (not the accent, which reads as a highlight).
    pub danger: Color32,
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
    /// The outline round a card another person has selected.
    pub presence_ring: f32,
    /// The outline round another person's pointer, in `presence_ink`.
    pub presence_outline: f32,
    /// The size of a person's initial beside the Share chip.
    pub presence_avatar: f32,
    pub tag_marker_width: f32,
    pub tag_panel_width: f32,
    pub tag_panel_height: f32,
    pub tag_row_height: f32,
    /// Two-line tag definition rows and their exact identity text.
    pub tag_definition_row_height: f32,
    pub tag_identity_size: f32,

    /// Fields (#66): header band, padding round members, smallest resize, and fill alpha.
    pub field_header_height: f32,
    pub field_padding: f32,
    pub field_min_width: f32,
    pub field_min_height: f32,
    pub field_fill_opacity: f32,
    /// ComfyUI servers panel's job-count and new-name text field widths (#874).
    pub comfy_jobs_width: f32,
    pub comfy_name_width: f32,
    /// The batch items review window's width (#92).
    pub batch_review_width: f32,
    /// The width of one result in the batch items review's Cross grid, and its height when the
    /// results are images.
    pub batch_review_cell: f32,
    pub search_width: f32,
    pub search_height: f32,
    pub search_button_width: f32,
    /// The File menu's width (#1123): its entries, their shortcuts and a storage problem's text.
    pub file_menu_width: f32,
    pub comments_width: f32,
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
    pub comments_button_width: f32,
    /// The agent sidebar's width (#114): where it opens, and the narrowest it can be dragged.
    /// It never takes more than `agent_max_fraction` of the window (#1115).
    pub agent_width: f32,
    pub agent_min_width: f32,
    pub agent_max_fraction: f32,
    /// The navigation panel's (minimap and its toolbar) widest, and its narrowest: enough for
    /// the toolbar's labels. Between them it takes `navigation_fraction` of the canvas width,
    /// and the map keeps its `navigation_width` : `minimap_height` shape (#1115).
    pub navigation_width: f32,
    pub navigation_min_width: f32,
    pub navigation_fraction: f32,
    /// Below this canvas width or height the map hides itself, leaving the toolbar (#1115).
    pub minimap_hide_width: f32,
    pub minimap_hide_height: f32,
    pub minimap_height: f32,
    pub navigation_toolbar_height: f32,
    pub navigation_margin: f32,
    pub navigation_gap: f32,
    pub fit_padding: f32,
    pub layout_gap: f32,
    pub layout_button_width: f32,
    pub minimap_node_min: f32,

    /// Distance between grid dots, at 100% zoom.
    pub grid_spacing: f32,
    /// Grid dot radius, in screen points (dots do not scale with zoom).
    pub grid_dot_radius: f32,
    pub card_radius: u8,
    pub panel_radius: u8,
    /// A floating panel's header band, title and close button included: how far a panel that
    /// opens over another steps down so the one beneath keeps its header in view (#957).
    pub panel_cascade: f32,
    /// Inner padding of a card.
    pub card_padding: f32,
    /// Gap between the label and the top of its card.
    pub label_gap: f32,
    pub label_size: f32,
    pub body_size: f32,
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
    /// Starting height of the model picker; its list fills the rest and the window can be resized.
    pub model_picker_height: f32,
    pub control_row_height: f32,
    pub control_gap: f32,
    /// Control icons in screen points; SVG strokes are in their 24-unit view box.
    pub icon_size: f32,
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
    pub sheet_list_height: f32,
    pub sheet_title_width: f32,
    pub sheet_thumbnail: f32,
    /// The Layer Editor (#101): the width of its layers and properties panels, how near (screen
    /// points) an edge or centre snaps to a guide, and how far above a layer its rotate handle sits.
    pub layers_panel_width: f32,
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
    /// A button at rest, under the pointer and held down (#1112): its fill, and an outline at
    /// least 3:1 against `panel_fill` so it never reads as a plain label. Quiet buttons (the top
    /// bar, menus) opt out with `frame_when_inactive(false)`.
    pub control_fill: Color32,
    pub control_stroke: Color32,
    pub control_fill_hover: Color32,
    pub control_fill_pressed: Color32,
    /// A noodle under the pointer is drawn this wide, a little brighter, so it reads as clickable.
    pub wire_width_hover: f32,
    /// The Library's Assets, History and Styles browsers (#96): the side of a listed thumbnail.
    pub library_thumbnail: f32,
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
    /// Width of the coloured edge on a notice (#1110): `danger` for errors, `stale` for warnings,
    /// `accent` for successes and `text_muted` for information, beside the kind's icon.
    pub notice_edge: f32,
}

pub const DARK: Tokens = Tokens {
    canvas_bg: Color32::from_rgb(0x08, 0x08, 0x09),
    grid_dot: Color32::from_rgb(0x2a, 0x2a, 0x2e),
    panel_fill: Color32::from_rgb(0x17, 0x17, 0x19),
    panel_stroke: Color32::from_rgb(0x2c, 0x2c, 0x30),
    card_fill: Color32::from_rgb(0x12, 0x12, 0x14),
    card_stroke: Color32::from_rgb(0x34, 0x34, 0x39),
    card_stroke_hover: Color32::from_rgb(0x5a, 0x5a, 0x61),
    card_stroke_selected: Color32::from_rgb(0xe6, 0xe6, 0xea),
    text: Color32::from_rgb(0xe8, 0xe8, 0xec),
    text_muted: Color32::from_rgb(0x96, 0x96, 0x9f),
    handle_fill: Color32::from_rgb(0x08, 0x08, 0x09),
    handle_glyph: Color32::from_rgb(0xe8, 0xe8, 0xec),
    accent: Color32::from_rgb(0x4c, 0xc3, 0x8a),
    accent_text: Color32::from_rgb(0x4c, 0xc3, 0x8a),
    selection_fill: Color32::from_rgb(0x1d, 0x3a, 0x2c),
    selection_text: Color32::from_rgb(0x4c, 0xc3, 0x8a),
    marquee_fill: Color32::from_rgba_unmultiplied_const(0x4c, 0xc3, 0x8a, 0x24),
    mask_overlay: Color32::from_rgba_unmultiplied_const(0x4c, 0xc3, 0x8a, 0x99),
    danger: Color32::from_rgb(0xf0, 0x6a, 0x5f),
    stale: Color32::from_rgb(0xe0, 0xa8, 0x3a),
    wire_text: Color32::from_rgb(0xd9, 0xb4, 0x5a),
    wire_image: Color32::from_rgb(0x5a, 0xa7, 0xe0),
    wire_video: Color32::from_rgb(0xc6, 0x78, 0xdd),
    wire_audio: Color32::from_rgb(0xe0, 0x7a, 0x5a),
    wire_mesh: Color32::from_rgb(0x8f, 0xc3, 0x5a),
    wire_document: Color32::from_rgb(0xa0, 0xa0, 0xa8),
    wire_style: Color32::from_rgb(0xe0, 0x6f, 0xa8),
    waveform: Color32::from_rgb(0x5c, 0x5c, 0x66),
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
    presence_ink: Color32::from_rgb(0x16, 0x16, 0x1a),
    presence_pointer: 20.0,
    presence_ring: 2.0,
    presence_outline: 1.0,
    presence_avatar: 20.0,
    tag_colors: [
        Color32::from_rgb(238, 112, 122),
        Color32::from_rgb(235, 162, 94),
        Color32::from_rgb(224, 201, 102),
        Color32::from_rgb(126, 199, 131),
        Color32::from_rgb(96, 198, 190),
        Color32::from_rgb(118, 170, 240),
        Color32::from_rgb(181, 145, 230),
        Color32::from_rgb(225, 142, 194),
    ],
    tag_marker_width: 5.0,
    tag_panel_width: 280.0,
    tag_panel_height: 320.0,
    tag_row_height: 24.0,
    tag_definition_row_height: 48.0,
    tag_identity_size: 7.875,
    field_header_height: 32.0,
    field_padding: 32.0,
    field_min_width: 160.0,
    field_min_height: 96.0,
    field_fill_opacity: 0.10,
    comfy_jobs_width: 48.0,
    comfy_name_width: 160.0,
    batch_review_width: 520.0,
    batch_review_cell: 96.0,
    search_width: 420.0,
    search_height: 128.0,
    search_button_width: 130.0,
    file_menu_width: 260.0,
    comments_width: 340.0,
    comments_height: 500.0,
    shader_editor_width: 560.0,
    shader_editor_height: 240.0,
    shader_name_width: 90.0,
    shader_message_height: 72.0,
    comment_marker_size: 30.0,
    comment_marker_tail: 6.0,
    comment_marker_ring: 3.0,
    comment_marker_gap: 12.0,
    comment_marker_radius: 6,
    comments_button_width: 110.0,
    agent_width: 360.0,
    agent_min_width: 280.0,
    agent_max_fraction: 0.5,
    navigation_width: 320.0,
    navigation_min_width: 240.0,
    navigation_fraction: 1.0 / 3.0,
    minimap_hide_width: 720.0,
    minimap_hide_height: 480.0,
    minimap_height: 160.0,
    navigation_toolbar_height: 30.0,
    navigation_margin: 16.0,
    navigation_gap: 6.0,
    layout_gap: 64.0,
    layout_button_width: 150.0,
    fit_padding: 24.0,
    minimap_node_min: 2.0,
    grid_spacing: 20.0,
    grid_dot_radius: 1.0,
    card_radius: 14,
    panel_radius: 12,
    panel_cascade: 44.0,
    card_padding: 16.0,
    label_gap: 6.0,
    label_size: 10.5,
    body_size: 13.0,
    handle_radius: 9.0,
    card_width: 320.0,
    duplicate_offset: 40.0,
    card_min_height: 220.0,
    composer_body_height: 220.0,
    card_max_height: 720.0,
    card_preview_height: 180.0,
    dialog_width: 440.0,
    model_picker_height: 640.0,
    control_row_height: 64.0,
    control_gap: 6.0,
    icon_size: 16.0,
    icon_large_size: 24.0,
    icon_stroke: "2",
    control_vertical_padding: 2.0,
    title_min_screen_px: 9.0,
    handle_min_screen_radius: 5.0,
    handle_stroke: 1.5,
    preview_chars: 256,
    text_rows: 6,
    wire_width: 2.0,
    wire_width_selected: 3.5,
    port_radius: 5.0,
    port_min_radius: 3.0,
    port_stroke: 2.0,
    min_target: 24.0,
    noodle_hit: 12.0,
    control_min_screen: 16.0,
    control_fill: Color32::from_rgb(0x1f, 0x1f, 0x22),
    control_stroke: Color32::from_rgb(0x67, 0x67, 0x6e),
    control_fill_hover: Color32::from_rgb(0x2c, 0x2c, 0x30),
    control_fill_pressed: Color32::from_rgb(0x3c, 0x3c, 0x42),
    wire_width_hover: 3.0,
    wire_halo: 2.0,
    drop_ring_gap: 3.0,
    drop_ring_width: 1.5,
    port_focus_width: 2.5,
    prompt_fill: Color32::from_rgb(0x1a, 0x1a, 0x1d),
    submit_size: 28.0,
    mention_fill: Color32::from_rgb(0x23, 0x36, 0x2d),
    toolbar_height: 32.0,
    toolbar_gap: 10.0,
    viewer_width: 720.0,
    reader_thumb_width: 112.0,
    focus_ring_width: 2.0,
    focus_ring_gap: 1.0,
    connected_thumb: 40.0,
    sheet_index_width: 32.0,
    sheet_column_width: 120.0,
    sheet_list_height: 320.0,
    sheet_title_width: 250.0,
    sheet_thumbnail: 160.0,
    layers_panel_width: 250.0,
    layer_snap_distance: 6.0,
    layer_rotate_offset: 24.0,
    app_form_width: 640.0,
    app_thumbnail: 120.0,
    library_thumbnail: 56.0,
    timeline_track_height: 84.0,
    timeline_ruler_height: 22.0,
    timeline_trim_grip: 6.0,
    stroke_hairline: 1.0,
    stroke_medium: 1.5,
    stroke_strong: 2.0,
    heading_size: 19.5,
    display_size: 24.0,
    inset: 2.0,
    dim: 0.6,
    badge_text_ratio: 1.2,
    notice_edge: 3.0,
};

pub const LIGHT: Tokens = Tokens {
    canvas_bg: Color32::from_rgb(0xf4, 0xf4, 0xf5),
    grid_dot: Color32::from_rgb(0xcf, 0xcf, 0xd4),
    panel_fill: Color32::from_rgb(0xff, 0xff, 0xff),
    panel_stroke: Color32::from_rgb(0xdd, 0xdd, 0xe1),
    card_fill: Color32::from_rgb(0xff, 0xff, 0xff),
    card_stroke: Color32::from_rgb(0xd4, 0xd4, 0xd9),
    card_stroke_hover: Color32::from_rgb(0xa0, 0xa0, 0xa8),
    card_stroke_selected: Color32::from_rgb(0x18, 0x18, 0x1b),
    text: Color32::from_rgb(0x18, 0x18, 0x1b),
    text_muted: Color32::from_rgb(0x5f, 0x5f, 0x68),
    handle_fill: Color32::from_rgb(0xff, 0xff, 0xff),
    handle_glyph: Color32::from_rgb(0x18, 0x18, 0x1b),
    accent: Color32::from_rgb(0x1f, 0x9d, 0x63),
    accent_text: Color32::from_rgb(0x0f, 0x6b, 0x42),
    selection_fill: Color32::from_rgb(0xd5, 0xee, 0xe1),
    selection_text: Color32::from_rgb(0x0f, 0x6b, 0x42),
    marquee_fill: Color32::from_rgba_unmultiplied_const(0x1f, 0x9d, 0x63, 0x1c),
    mask_overlay: Color32::from_rgba_unmultiplied_const(0x1f, 0x9d, 0x63, 0x99),
    danger: Color32::from_rgb(0xc4, 0x37, 0x2b),
    stale: Color32::from_rgb(0x8a, 0x58, 0x00),
    wire_text: Color32::from_rgb(0x9a, 0x74, 0x14),
    wire_image: Color32::from_rgb(0x1f, 0x6f, 0xb0),
    wire_video: Color32::from_rgb(0x8a, 0x3f, 0xb0),
    wire_audio: Color32::from_rgb(0xb0, 0x48, 0x2a),
    wire_mesh: Color32::from_rgb(0x4f, 0x8a, 0x1f),
    wire_document: Color32::from_rgb(0x6b, 0x6b, 0x74),
    wire_style: Color32::from_rgb(0xa8, 0x2f, 0x6c),
    waveform: Color32::from_rgb(0xa8, 0xa8, 0xb2),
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
    presence_pointer: 20.0,
    presence_ring: 2.0,
    presence_outline: 1.0,
    presence_avatar: 20.0,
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
    prompt_fill: Color32::from_rgb(0xf4, 0xf4, 0xf5),
    mention_fill: Color32::from_rgb(0xd5, 0xee, 0xe1),
    control_fill: Color32::from_rgb(0xf6, 0xf6, 0xf7),
    control_stroke: Color32::from_rgb(0x8c, 0x8c, 0x94),
    control_fill_hover: Color32::from_rgb(0xdd, 0xdd, 0xe1),
    control_fill_pressed: Color32::from_rgb(0xc9, 0xc9, 0xcf),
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
    v.menu_corner_radius = CornerRadius::same(t.panel_radius);
    v.extreme_bg_color = t.canvas_bg;
    v.selection.bg_fill = t.selection_fill;
    v.selection.stroke = Stroke::new(t.stroke_hairline, t.selection_text);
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
    .apply_to(&mut v.widgets, CornerRadius::same(8), Stroke::new(1.0, t.text));
    // A visible outline at rest, so a button never reads as a label (#1112).
    // A visible outline at rest, so a button never reads as a label (#1112). Hovered and pressed
    // keep egui's own (no) outline: their fill already answers, and a selectable row or a
    // selection keeps a clean edge.
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, t.control_stroke);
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
    ctx.set_visuals(visuals(kind));
    let label = kind.tokens().label_size;
    ctx.all_styles_mut(|style| style_text(style, label));
    ctx.data_mut(|data| data.insert_temp(applied_id(), kind));
}

fn applied_id() -> egui::Id {
    egui::Id::new("nodecraft.theme.applied")
}

/// The theme [`apply`] last installed on `ctx`, if any.
pub fn applied(ctx: &egui::Context) -> Option<ThemeKind> {
    ctx.data(|data| data.get_temp(applied_id()))
}

/// egui's `Small` text (`.small()`, 9 pt by default) is never smaller than a card label (#1124).
fn style_text(style: &mut egui::Style, label_size: f32) {
    style.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(label_size));
}

/// The framed group used inside panels and windows (#1124): `panel_fill`, a hairline
/// `panel_stroke` edge, `panel_radius` corners and `card_padding` inside.
pub fn panel_frame(t: &Tokens) -> egui::Frame {
    egui::Frame::NONE.inner_margin(t.card_padding).fill(t.panel_fill).stroke(Stroke::new(t.stroke_hairline, t.panel_stroke)).corner_radius(t.panel_radius)
}

/// `rect` grown, about its centre, to at least `side` × `side`: a hit rect for a small painted
/// shape (#1114). A rect already as large is returned unchanged.
pub fn at_least(rect: egui::Rect, side: f32) -> egui::Rect {
    let side = if side.is_finite() { side.max(0.0) } else { 0.0 };
    let grow = egui::vec2((side - rect.width()).max(0.0), (side - rect.height()).max(0.0)) * 0.5;
    rect.expand2(grow)
}

/// A badge's hit rect under a card (#1114): [`at_least`] `side` square, but grown down and sideways
/// only, never above `below` (the card's bottom edge), so it can't take the card's or a port's
/// clicks.
pub fn badge_hit(rect: egui::Rect, side: f32, below: f32) -> egui::Rect {
    let mut hit = at_least(rect, side);
    if below.is_finite() && hit.min.y < below {
        let lift = below - hit.min.y;
        hit.min.y = below;
        hit.max.y += lift;
    }
    hit
}

impl Tokens {
    pub fn marquee_stroke(&self) -> Stroke {
        Stroke::new(self.stroke_hairline, self.accent)
    }

    pub fn tag_color(&self, color: Option<&str>) -> Color32 {
        crate::tags::PALETTE.iter().position(|(id, _)| Some(*id) == color).and_then(|i| self.tag_colors.get(i)).copied().unwrap_or(self.text_muted)
    }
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

    #[test]
    fn text_is_readable_on_cards_and_canvas() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            assert!(contrast(t.text, t.card_fill) >= 7.0, "{kind:?} body text");
            assert!(contrast(t.text_muted, t.canvas_bg) >= 4.5, "{kind:?} card label");
            assert!(contrast(t.handle_glyph, t.handle_fill) >= 7.0, "{kind:?} handle");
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
            assert!(contrast(t.text_muted, t.panel_stroke) >= 4.5, "{kind:?} hint on a hovered widget: {}", contrast(t.text_muted, t.panel_stroke));
            assert!(contrast(t.text_muted, t.panel_fill) >= 4.5, "{kind:?} hint on a panel");
            assert!(contrast(t.text_muted, t.card_fill) >= 4.5, "{kind:?} hint on a card");
        }
    }

    #[test]
    fn no_egui_default_colour_is_left_unthemed() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            let v = visuals(kind);
            assert_eq!(v.selection.bg_fill, t.selection_fill, "{kind:?}");
            assert_eq!(v.selection.stroke.color, t.selection_text, "{kind:?}");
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
    }

    /// #1124: stroke widths come from tokens; a literal `Stroke::new(<number>, …)` outside this
    /// file and tests fails here.
    #[test]
    fn no_literal_stroke_widths_outside_the_theme() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![root];
        let mut found = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                if !name.ends_with(".rs")
                    || name == "theme.rs"
                    || name == "tests.rs"
                    || name.ends_with("_tests.rs")
                    || path.components().any(|c| c.as_os_str() == "tests")
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                // Stop at the file's own test module.
                let code = crate::theme::non_test_code(&text);
                for (n, line) in code.lines().enumerate() {
                    if let Some(at) = line.find("Stroke::new(")
                        && line[at + "Stroke::new(".len()..].starts_with(|c: char| c.is_ascii_digit())
                    {
                        found.push(format!("{}:{}", path.display(), n + 1));
                    }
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
        let under = egui::Rect::from_min_size(egui::pos2(0.0, 103.0), egui::vec2(40.0, 9.5));
        let hit = badge_hit(under, 24.0, 100.0);
        assert_eq!((hit.min.y, hit.height()), (100.0, 24.0), "never above the card, still 24 tall");
        const { assert!(DARK.min_target >= 24.0 && DARK.noodle_hit >= 10.0) };
    }

    #[test]
    fn buttons_are_outlined_at_rest_and_each_state_differs() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            assert!(contrast(t.control_stroke, t.panel_fill) >= 3.0, "{kind:?} control outline: {}", contrast(t.control_stroke, t.panel_fill));
            assert!(contrast(t.text, t.control_fill_pressed) >= 7.0, "{kind:?} text on a pressed button");
            let v = visuals(kind);
            assert_eq!(v.widgets.inactive.bg_stroke, Stroke::new(1.0, t.control_stroke));
            let fills = [v.widgets.inactive.weak_bg_fill, v.widgets.hovered.weak_bg_fill, v.widgets.active.weak_bg_fill];
            assert!(fills[0] != fills[1] && fills[1] != fills[2] && fills[0] != fills[2], "{kind:?} rest, hover and press differ");
            assert_ne!(v.widgets.inactive.weak_bg_fill, t.panel_fill, "{kind:?} a resting button isn't the panel");
            assert_eq!(v.widgets.hovered.bg_fill, t.panel_stroke, "{kind:?} the tag contrast test checks the real hover fill");
            // The pressed submit arrow (card_fill on the tinted accent) stays a readable graphic.
            assert!(contrast(t.card_fill, t.accent.lerp_to_gamma(t.text, 0.3)) >= 3.0, "{kind:?} pressed submit arrow");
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
            // The ring sits clear of the presence ring, which starts `presence_ring * 2` out.
            assert!(t.focus_ring_gap + t.focus_ring_width < t.presence_ring * 2.0, "{kind:?} a gap stays before the presence ring");
        }
    }

    #[test]
    fn a_waveform_shows_on_the_canvas_and_what_played_stands_out() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            assert!(contrast(t.waveform, t.canvas_bg) >= 2.0, "{kind:?} waveform: {}", contrast(t.waveform, t.canvas_bg));
            assert!(contrast(t.wire_audio, t.canvas_bg) >= 3.0, "{kind:?} played");
            assert_ne!(t.waveform, t.wire_audio);
        }
    }

    #[test]
    fn tag_labels_contrast_on_every_surface() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            for color in t.tag_colors {
                for bg in [t.card_fill, visuals(kind).widgets.hovered.bg_fill, t.panel_fill, t.canvas_bg] {
                    assert!(contrast(color, bg) >= 4.5, "{kind:?} {color:?} on {bg:?}: {}", contrast(color, bg));
                }
            }
        }
    }
    #[test]
    fn discussion_checkbox_has_contrasting_unchecked_border_and_checked_glyph() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            let mut v = visuals(kind);
            crate::comments::checkbox_visuals(&mut v, t);
            for widget in [&v.widgets.inactive, &v.widgets.hovered, &v.widgets.active] {
                assert!(widget.bg_stroke.width >= 1.0);
                assert!(contrast(widget.bg_stroke.color, widget.bg_fill) >= 3.0, "{kind:?} unchecked boundary");
                assert!(contrast(widget.fg_stroke.color, widget.bg_fill) >= 4.5, "{kind:?} checked glyph");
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
        use nodecraft_types::Modality;
        let all = [Modality::Text, Modality::Image, Modality::Video, Modality::Audio, Modality::Mesh, Modality::Document, Modality::Style];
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
