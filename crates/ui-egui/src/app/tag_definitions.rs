//! Deliberate tag definition edits through the existing persistent commands.
use super::*;
use crate::controls::{self, Look, MenuRow};
use nodecraft_graph::Tag;
use nodecraft_types::TagId;

pub(super) struct Editor {
    canvas: CanvasId,
    original: Tag,
    title: String,
    deleting: bool,
    identity: Arc<()>,
    focus: bool,
    error: Option<String>,
}

impl Editor {
    pub(super) fn new(canvas: CanvasId, original: Tag, deleting: bool, identity: Arc<()>) -> Self {
        Self { canvas, title: original.title.clone(), original, deleting, identity, focus: true, error: None }
    }
}

/// What the row of a tag says: its title, and its whole identity to a screen reader.
pub(super) struct Words {
    title: String,
    say: String,
    detail: String,
}

impl Words {
    /// `order` lists the tags by title, so one that reads the same as `order[at]` stands beside it: only
    /// then does the row show the end of its id too. `state` is what else there is to know.
    pub(super) fn of(canvas: &Canvas, order: &[TagId], at: usize, tag: &Tag, state: &str) -> Self {
        let beside = [at.checked_sub(1), at.checked_add(1)];
        let title = crate::tags::label(&tag.title);
        let twin = beside.into_iter().flatten().filter_map(|at| canvas.tags().get(order.get(at)?)).any(|other| crate::tags::label(&other.title) == title);
        let id = tag.id.to_string();
        let end: String = if twin { id.chars().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect() } else { String::new() };
        // The state is last, where the rows' numbers stand below each other.
        let detail = [end.as_str(), state].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
        Self { say: format!("{id}\n{title}"), title, detail }
    }

    pub(super) fn row(&self, t: &theme::Tokens, tag: &Tag) -> MenuRow<'_> {
        MenuRow {
            dot: Some(t.tag_color(tag.color.as_deref())),
            name: &self.title,
            say: Some(&self.say),
            detail: (!self.detail.is_empty()).then_some(self.detail.as_str()),
            ..Default::default()
        }
    }
}

pub(super) fn match_cue(ui: &mut egui::Ui, painter: &egui::Painter, view: &CanvasView, viewport: Rect, rect: Rect, id: NodeId, t: &theme::Tokens) {
    // Fixed-length inset corners stay on the card, separate from the selected border.
    // Their allocation is bounded by theme lengths, never by a hostile card perimeter.
    let inner = rect.shrink(t.navigation_gap);
    let leg = t.tag_row_height.min(inner.width() * 0.5).min(inner.height() * 0.5);
    if leg <= 0.0 {
        return;
    }
    for (corner, dx, dy) in [(inner.left_top(), 1.0, 1.0), (inner.right_top(), -1.0, 1.0), (inner.right_bottom(), -1.0, -1.0), (inner.left_bottom(), 1.0, -1.0)]
    {
        let path = [corner + Vec2::new(dx * leg, 0.0), corner, corner + Vec2::new(0.0, dy * leg)];
        painter.extend(egui::Shape::dashed_line(&path, egui::Stroke::new(t.handle_stroke, t.accent), t.control_gap, t.control_gap));
    }
    let cue = Rect::from_center_size(inner.left_top(), Vec2::splat(t.tag_marker_width));
    ui.interact(view.rect_to_screen(viewport.min, cue), ui.id().with(("tag_match", id)), Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Tag filter match"));
}

impl NodeCraftApp {
    pub(super) fn tag_definition_overlay(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(mut editor) = self.tag_definition.take() else { return false };
        if editor.canvas != self.canvas || !Arc::ptr_eq(&editor.identity, &self.session.view_identity()) {
            return false;
        }
        let current = self.session.document().canvases().get(&editor.canvas).and_then(|c| c.tags().get(&editor.original.id));
        if current != Some(&editor.original) {
            self.notice = self.notices.warning("The tag changed or was removed. Open its controls again.");
            return false;
        }
        let namesake = self
            .session
            .document()
            .canvases()
            .get(&editor.canvas)
            .is_some_and(|canvas| canvas.tags().values().any(|tag| tag.id != editor.original.id && tag.title == editor.original.title));
        let t = self.theme.tokens();
        let mut submit = false;
        let mut cancel = false;
        let title = if editor.deleting { "Delete tag?" } else { "Rename tag" };
        let modal = crate::floating::ask(ui.ctx(), egui::Id::new("tag_definition"), title, t, |ui| {
            crate::floating::facts(ui, t, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = t.icon_size;
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(t.icon_size), Sense::hover());
                    ui.painter().circle_filled(dot.center(), t.space_xs, t.tag_color(editor.original.color.as_deref()));
                    let name = ui.add(egui::Label::new(crate::type_roles::Role::Name.text(crate::tags::label(&editor.original.title), t.text)).wrap());
                    name.on_hover_text(editor.original.id.to_string());
                });
                // Another tag here is called the same: only this tells them apart.
                if namesake {
                    ui.label(crate::type_roles::Role::Hint.text(editor.original.id.to_string(), t.text_muted));
                }
            });
            if editor.deleting {
                ui.label("This removes the tag from every card in this canvas.");
                ui.label("Undo restores the tag and its cards. Select it again to restore its filter choice.");
            } else {
                let response = ui.add_field(egui::TextEdit::singleline(&mut editor.title).hint_text("Tag name").char_limit(4096));
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Tag name"));
                if editor.focus {
                    response.request_focus();
                    editor.focus = false;
                }
                if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && editor.title.len() <= 4096 {
                    submit = true;
                }
                if editor.title.len() > 4096 {
                    ui.label("Use a name of at most 4096 UTF-8 bytes.");
                }
            }
            if let Some(error) = &editor.error {
                crate::feedback::inline_error(ui, t, error);
            }
            crate::floating::answers(ui, t, |ui| {
                let (words, look) = if editor.deleting { ("Delete tag", Look::DangerFinal) } else { ("Save tag name", Look::Primary) };
                let why_not = (!editor.deleting && editor.title.len() > 4096).then_some("The name is too long");
                submit |= controls::button(words).look(look).enabled(why_not).show(ui, t).clicked();
                cancel = controls::button("Cancel").name("Cancel tag edit").look(Look::Quiet).show(ui, t).clicked();
            });
        });
        if submit {
            let result = if editor.deleting {
                self.session.dispatch("tag.remove", &json!({"canvas": editor.canvas, "tag": editor.original.id}))
            } else {
                self.session.dispatch(
                    "tag.put",
                    &json!({"canvas": editor.canvas, "tag": {
                        "id": editor.original.id, "title": editor.title, "color": editor.original.color
                    }}),
                )
            };
            match result {
                Ok(_) => return true,
                Err(error) => editor.error = Some(error.message),
            }
        }
        if !cancel && !modal.should_close() {
            self.tag_definition = Some(editor);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};

    const TAG: TagId = TagId::from_bytes([17; 16]);

    fn row(title: &str) -> String {
        format!("{TAG}\n{title}")
    }

    fn harness(theme: ThemeKind) -> Harness<'static, NodeCraftApp> {
        harness_with_render(theme, false)
    }

    fn harness_with_render(theme: ThemeKind, render: bool) -> Harness<'static, NodeCraftApp> {
        let mut app = NodeCraftApp::headless().unwrap();
        app.theme = theme;
        let id = *app.session.document().canvases().get(&app.canvas).unwrap().nodes().keys().next().unwrap();
        app.selection.only(id);
        app.session
            .dispatch(
                "node.tag_set",
                &json!({"canvas":app.canvas,"nodes":[id],"tag":TAG,
            "create":{"id":TAG,"title":"Blue","color":"blue"}}),
            )
            .unwrap();
        app.session
            .dispatch(
                "tag.put",
                &json!({"canvas":app.canvas,"tag":{
                    "id":TagId::from_bytes([18;16]),"title":"Yellow","color":"yellow"
                }}),
            )
            .unwrap();
        let builder = Harness::builder().with_size(Vec2::new(1200.0, 800.0)).with_max_steps(160);
        let builder = if render { builder.wgpu() } else { builder };
        let mut h = builder.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        theme::apply(&h.ctx, theme);
        h.run();
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags":[TAG],"untagged":false})).unwrap();
        h.run();
        h
    }

    fn controls(h: &mut Harness<'static, NodeCraftApp>, title: &str, button: &str) {
        let pos = h.get_by_label(&row(title)).rect().center();
        h.hover_at(pos);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        }
        h.run();
        h.get_by_role_and_label(Role::Button, button).click();
        h.run();
    }

    fn keyboard_controls(h: &mut Harness<'static, NodeCraftApp>, title: &str) {
        for _ in 0..40 {
            if h.get_by_label(&row(title)).is_focused() {
                break;
            }
            h.key_press(egui::Key::Tab);
            h.run();
        }
        assert!(h.get_by_label(&row(title)).is_focused(), "Tab reaches the tag row");
        h.event(egui::Event::Key { key: egui::Key::F10, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::SHIFT });
        h.run();
        assert!(h.get_by_role_and_label(Role::Button, "Rename tag…").is_focused());
    }

    #[test]
    fn keyboard_rename_enter_and_delete_confirmation_keep_selection_and_undo() {
        for theme in [ThemeKind::Dark, ThemeKind::Light] {
            let mut h = harness(theme);
            let original = h.state().session.document().clone();
            let selected = h.state().selection.clone();
            keyboard_controls(&mut h, "Blue");
            h.key_press(egui::Key::Enter);
            h.run();
            assert!(h.get_by_role_and_label(Role::TextInput, "Tag name").is_focused());
            h.event(egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND });
            h.event(egui::Event::Text("Zinc".into()));
            h.run();
            h.key_press(egui::Key::Enter);
            h.run();
            assert!(h.state().tag_definition.is_none());
            h.get_by_label(&row("Zinc"));
            assert_eq!(h.state().selection, selected);
            keyboard_controls(&mut h, "Zinc");
            h.key_press(egui::Key::Tab);
            h.run();
            assert!(h.get_by_role_and_label(Role::Button, "Delete tag…").is_focused());
            h.key_press(egui::Key::Enter);
            h.run();
            assert!(h.state().session.document().canvases().get(&h.state().canvas).unwrap().tags().contains_key(&TAG));
            h.key_press(egui::Key::Escape);
            h.run();
            assert!(h.state().tag_definition.is_none());
            keyboard_controls(&mut h, "Zinc");
            h.key_press(egui::Key::Tab);
            h.run();
            h.key_press(egui::Key::Enter);
            h.run();
            for _ in 0..4 {
                if h.get_by_role_and_label(Role::Button, "Delete tag").is_focused() {
                    break;
                }
                h.key_press(egui::Key::Tab);
                h.run();
            }
            assert!(h.get_by_role_and_label(Role::Button, "Delete tag").is_focused());
            h.key_press(egui::Key::Enter);
            h.run();
            assert!(!h.state().session.document().canvases().get(&h.state().canvas).unwrap().tags().contains_key(&TAG));
            assert_eq!(h.state().selection, selected);
            h.state_mut().session.dispatch("edit.undo", &serde_json::Value::Null).unwrap();
            h.state_mut().session.dispatch("edit.undo", &serde_json::Value::Null).unwrap();
            assert_eq!(h.state().session.document(), &original);
        }
    }

    #[test]
    fn pointer_rename_and_delete_are_deliberate_undoable_and_keep_selection_in_both_themes() {
        for theme in [ThemeKind::Dark, ThemeKind::Light] {
            let mut h = harness(theme);
            let original = h.state().session.document().clone();
            let selected = h.state().selection.clone();
            let revision = h.state().session.revision();
            assert_eq!(h.get_all_by_label("Tag filter match").count(), 1);
            controls(&mut h, "Blue", "Rename tag…");
            assert_eq!(h.state().session.revision(), revision);
            // Replace the actual focused name input with Command+A and text events.
            h.event(egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND });
            h.event(egui::Event::Text("Zinc".into()));
            h.run();
            h.get_by_role_and_label(Role::Button, "Save tag name").click();
            h.run();
            assert_eq!(h.state().session.document().canvases().get(&h.state().canvas).unwrap().tags().get(&TAG).unwrap().title, "Zinc");
            assert_eq!(h.state().session.document().canvases().get(&h.state().canvas).unwrap().tags().get(&TAG).unwrap().color.as_deref(), Some("blue"));
            assert_eq!(h.state().selection, selected);
            let renamed = h.get_by_label(&row("Zinc")).rect();
            let other = h.get_by_label(&format!("{}\nYellow", TagId::from_bytes([18; 16]))).rect();
            assert!(renamed.top() > other.top(), "rename reorders rows while their exact IDs stay stable");
            controls(&mut h, "Zinc", "Delete tag…");
            let named = |h: &Harness<'static, NodeCraftApp>| h.get_by_role(Role::Dialog).query_by_label_contains(&TAG.to_string()).is_some();
            assert!(!named(&h), "its name says which tag it is");
            // Unless another one is called the same.
            let canvas = h.state().canvas;
            let twin = json!({"id": TagId::from_bytes([18; 16]), "title": "Zinc", "color": "yellow"});
            h.state_mut().session.dispatch("tag.put", &json!({"canvas": canvas, "tag": twin})).unwrap();
            h.run();
            assert!(named(&h));
            h.state_mut().session.dispatch("edit.undo", &serde_json::Value::Null).unwrap();
            h.run();
            h.get_by_role_and_label(Role::Button, "Cancel tag edit").click();
            h.run();
            assert!(h.state().session.document().canvases().get(&h.state().canvas).unwrap().tags().contains_key(&TAG));
            controls(&mut h, "Zinc", "Delete tag…");
            h.get_by_role_and_label(Role::Button, "Delete tag").click();
            h.run();
            assert!(!h.state().tag_filter.active());
            assert_eq!(h.state().selection, selected);
            h.state_mut().session.dispatch("edit.undo", &serde_json::Value::Null).unwrap();
            h.run();
            assert!(h.state().session.document().canvases().get(&h.state().canvas).unwrap().tags().contains_key(&TAG));
            assert!(!h.state().tag_filter.active(), "undo restores document state, not the dropped transient filter choice");
            h.state_mut().session.dispatch("edit.undo", &serde_json::Value::Null).unwrap();
            assert_eq!(h.state().session.document(), &original);
        }
    }

    #[test]
    fn escape_and_external_changes_discard_a_definition_draft_without_writing_it() {
        let mut h = harness(ThemeKind::Dark);
        let original = h.state().session.document().clone();
        controls(&mut h, "Blue", "Rename tag…");
        h.event(egui::Event::Text(" draft".into()));
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().tag_definition.is_none());
        assert_eq!(h.state().session.document(), &original);
        controls(&mut h, "Blue", "Rename tag…");
        let c = h.state().canvas;
        h.state_mut().session.dispatch("tag.put", &json!({"canvas":c,"tag":{"id":TAG,"title":"Changed elsewhere","color":"pink"}})).unwrap();
        h.run();
        assert!(h.state().tag_definition.is_none());
        let tag = h.state().session.document().canvases().get(&c).unwrap().tags().get(&TAG).unwrap();
        assert_eq!(tag.title, "Changed elsewhere");
        assert_eq!(tag.color.as_deref(), Some("pink"));
    }

    #[test]
    fn unicode_name_byte_limit_and_equal_document_session_replacement_preserve_the_document() {
        let mut h = harness(ThemeKind::Light);
        let original = h.state().session.document().clone();
        controls(&mut h, "Blue", "Rename tag…");
        h.event(egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND });
        h.event(egui::Event::Text("界".repeat(1400)));
        h.run();
        h.get_by_label("Use a name of at most 4096 UTF-8 bytes.");
        let pos = h.get_by_role_and_label(Role::Button, "Save tag name").rect().center();
        h.hover_at(pos);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.run();
        }
        assert_eq!(h.state().session.document(), &original);
        let c = h.state().canvas;
        h.state_mut().replace_session(Session::new(original.clone()).unwrap(), c).unwrap();
        h.run();
        assert!(h.state().tag_definition.is_none());
        assert_eq!(h.state().session.document(), &original);
    }
    #[test]
    #[ignore = "manual public-safe PR evidence"]
    fn render_tag_definition_evidence() {
        let folder = std::path::PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        let mut h = harness_with_render(ThemeKind::Dark, true);
        let before = h.state().session.document().clone();
        keyboard_controls(&mut h, "Blue");
        h.render().unwrap().save(folder.join("keyboard-menu.png")).unwrap();
        h.key_press(egui::Key::Enter);
        h.run();
        h.render().unwrap().save(folder.join("rename.png")).unwrap();
        h.get_by_role_and_label(Role::Button, "Cancel tag edit").click();
        h.run();
        controls(&mut h, "Blue", "Delete tag…");
        h.render().unwrap().save(folder.join("delete.png")).unwrap();
        assert_eq!(h.state().session.document(), &before, "opening definition controls never edits the document");
    }

    /// Tags that read the same show the end of their id: so do two without a title, whatever stands
    /// where the title should be.
    #[test]
    fn tags_that_read_the_same_are_told_apart() {
        let mut app = NodeCraftApp::headless().unwrap();
        let on = app.canvas;
        let ids: Vec<TagId> = (1..=5).map(|n| TagId::from_bytes([n; 16])).collect();
        for (id, title) in ids.iter().zip(["", " ", "Alike", "Alike", "Other"]) {
            let tag = Tag { id: *id, title: title.into(), color: None };
            app.session.dispatch("tag.put", &serde_json::json!({"canvas": on, "tag": tag})).unwrap();
        }
        let canvas = app.session.document().canvases().get(&on).unwrap();
        for (at, twin) in [(0, true), (1, true), (2, true), (3, true), (4, false)] {
            let tag = canvas.tags().get(&ids[at]).unwrap();
            let words = Words::of(canvas, &ids, at, tag, "");
            let id = ids[at].to_string();
            let end = &id[id.len() - 6..];
            assert_eq!(words.detail, if twin { end } else { "" }, "{:?}", tag.title);
        }
    }
}
