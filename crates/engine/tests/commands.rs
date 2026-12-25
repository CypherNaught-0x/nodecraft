use crate::common;

use common::*;
use nodecraft_engine::{
    Session,
    commands::{CommandSpec, Context, Effect, Registry},
    session::{MAX_EVENTS, MAX_HISTORY_STEPS},
};
use nodecraft_graph::{Change, Changeset, Position};
use nodecraft_types::{Error, ErrorKind};
use serde_json::{Value, json};

fn moved(x: i32, gesture: Option<&str>) -> Value {
    json!({"canvas": canvas(), "id": node_id(1), "pos": {"x": x, "y": 0}, "gesture": gesture})
}
fn x(session: &Session) -> f32 {
    session.document().canvases().get(&canvas()).unwrap().nodes().get(&node_id(1)).unwrap().pos.x
}

#[test]
fn every_builtin_edit_undoes_and_redoes_exactly() {
    let original = project();
    for (id, params) in [
        ("node.add", json!({"canvas":canvas(), "node":node(3)})),
        ("node.remove", json!({"canvas":canvas(), "id":node_id(1)})),
        ("node.move", moved(42, None)),
        ("edge.disconnect", json!({"canvas":canvas(), "id":edge().id})),
    ] {
        let mut session = Session::new(original.clone()).unwrap();
        session.enabled(id, &params).unwrap();
        session.dispatch(id, &params).unwrap();
        let edited = session.document().clone();
        assert_ne!(edited, original);
        session.dispatch("edit.undo", &json!({})).unwrap();
        assert_eq!(session.document(), &original, "{id}");
        session.dispatch("edit.redo", &json!({})).unwrap();
        assert_eq!(session.document(), &edited, "{id}");
        let events = session.events_since(0).unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events.last().unwrap().command, "edit.redo");
    }
    let mut disconnected = original;
    Change::Disconnect { canvas: canvas(), id: edge().id }.apply(&mut disconnected).unwrap();
    let mut session = Session::new(disconnected.clone()).unwrap();
    assert_eq!(session.dispatch("edge.connect", &json!({"canvas":canvas(), "edge":edge()})).unwrap(), json!({"id":edge().id}));
    session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(session.document(), &disconnected);
    session.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(session.document(), &project());
}

#[test]
fn disabled_bad_params_and_unknown_commands_preserve_state() {
    let mut session = Session::new(project()).unwrap();
    for (id, params) in [
        ("edit.undo", json!({})),
        ("edit.redo", json!({})),
        ("missing.command", json!({})),
        ("node.remove", json!({"canvas":canvas(), "id":node_id(99)})),
        ("node.add", json!({"canvas":canvas(), "node":node(1)})),
        ("node.move", json!({"canvas":canvas(), "id":node_id(1), "pos":{"x":1e100,"y":0}})),
        ("node.move", moved(3, Some(""))),
        ("node.move", moved(3, Some(&"x".repeat(129)))),
        ("node.move", json!({"secret_key":"do-not-echo"})),
    ] {
        assert!(session.enabled(id, &params).is_err(), "{id}");
        let error = session.dispatch(id, &params).unwrap_err();
        assert!(!error.message.contains("do-not-echo"));
        assert_eq!(session.document(), &project());
        assert_eq!(session.revision(), 0);
        assert!(!session.can_undo());
        assert!(session.events_since(0).unwrap().is_empty());
    }
}

#[test]
fn drag_coalescing_retains_first_inverse_and_latest_redo() {
    let mut session = Session::new(project()).unwrap();
    for value in [10, 20, 30] {
        session.dispatch("node.move", &moved(value, Some("drag-one"))).unwrap();
    }
    assert_eq!(x(&session), 30.0);
    assert_eq!(session.events_since(0).unwrap().len(), 3);
    session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(x(&session), 0.0);
    assert!(!session.can_undo());
    session.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(x(&session), 30.0);
    // Undo/redo breaks the gesture even if a caller incorrectly reuses its old token.
    session.dispatch("node.move", &moved(40, Some("drag-one"))).unwrap();
    session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(x(&session), 30.0);
    // A new edit after undo clears redo.
    session.dispatch("node.move", &moved(50, Some("drag-two"))).unwrap();
    assert!(!session.can_redo());
    session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(x(&session), 30.0);
}

#[test]
fn unrelated_edits_nodes_and_omitted_gestures_never_coalesce() {
    let mut session = Session::new(project()).unwrap();
    session.dispatch("node.move", &moved(10, Some("drag"))).unwrap();
    session.dispatch("node.add", &json!({"canvas":canvas(),"node":node(3)})).unwrap();
    session.dispatch("node.move", &moved(20, Some("drag"))).unwrap();
    session.dispatch("node.move", &json!({"canvas":canvas(),"id":node_id(2),"pos":{"x":20,"y":0},"gesture":"drag"})).unwrap();
    for value in [30, 40] {
        session.dispatch("node.move", &moved(value, None)).unwrap();
    }
    for _ in 0..6 {
        session.dispatch("edit.undo", &json!({})).unwrap();
    }
    assert!(!session.can_undo());
    assert_eq!(session.document(), &project());
}

#[test]
fn bounded_event_log_supports_independent_cursors_and_explicit_resync() {
    let mut session = Session::new(project()).unwrap();
    for i in 1..=MAX_EVENTS + 1 {
        session.dispatch("node.move", &moved(i as i32, Some("drag"))).unwrap();
    }
    assert_eq!(session.events_since(0).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(session.events_since(1).unwrap().len(), MAX_EVENTS);
    assert_eq!(session.events_since(session.revision() - 1).unwrap().len(), 1);
    assert!(session.events_since(session.revision()).unwrap().is_empty());
    assert!(session.events_since(session.revision() + 1).is_err());
    assert_eq!(session.events_since(1).unwrap().len(), MAX_EVENTS); // Reading never drains another subscriber.
}

#[test]
fn undo_history_has_a_bounded_horizon() {
    let mut session = Session::new(project()).unwrap();
    for i in 1..=MAX_HISTORY_STEPS + 2 {
        session.dispatch("node.move", &moved(i as i32, None)).unwrap();
    }
    for _ in 0..MAX_HISTORY_STEPS {
        session.dispatch("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(x(&session), 2.0);
    assert!(!session.can_undo());
    for _ in 0..MAX_HISTORY_STEPS {
        session.dispatch("edit.redo", &json!({})).unwrap();
    }
    assert_eq!(x(&session), (MAX_HISTORY_STEPS + 2) as f32);
}

fn always(_: &Context<'_>, _: &Value) -> Result<(), Error> {
    Ok(())
}
fn fail_after_local_edit(context: &Context<'_>, _: &Value) -> Result<Effect, Error> {
    let mut local = context.document.clone();
    Change::SetProjectTitle { title: "Never published".into() }.apply(&mut local)?;
    panic!("simulated handler failure");
}
fn invalid_suffix(_: &Context<'_>, _: &Value) -> Result<Effect, Error> {
    Ok(Effect::Edit {
        changes: Changeset::new(vec![
            Change::MoveNode { canvas: canvas(), id: node_id(1), pos: Position { x: 9.0, y: 0.0 } },
            Change::RemoveNode { canvas: canvas(), id: node_id(99) },
        ]),
        result: Value::Null,
        gesture: None,
    })
}

#[test]
fn panicking_handlers_and_atomic_graph_failures_preserve_document_history_and_events() {
    let mut registry = Registry::builtins().unwrap();
    for (id, run) in [("test.panic", fail_after_local_edit as fn(&Context<'_>, &Value) -> Result<Effect, Error>), ("test.invalid", invalid_suffix)] {
        registry
            .register(CommandSpec {
                id,
                alternate_shortcuts: &[],
                input_schema: || json!({"type":"object"}),
                label: "Test",
                shortcut: None,
                params_doc: "{}",
                enabled: always,
                run,
            })
            .unwrap();
    }
    let mut session = Session::with_registry(project(), registry).unwrap();
    session.dispatch("node.move", &moved(10, None)).unwrap();
    session.dispatch("edit.undo", &json!({})).unwrap();
    let before = session.document().clone();
    let events = session.events_since(0).unwrap();
    for id in ["test.panic", "test.invalid"] {
        assert!(session.dispatch(id, &json!({})).is_err());
        assert_eq!(session.document(), &before);
        assert_eq!(session.events_since(0).unwrap(), events);
        assert!(session.can_redo());
        assert!(!session.can_undo());
    }
    session.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(x(&session), 10.0);
}

#[test]
fn registration_rejects_invalid_or_duplicate_stable_ids() {
    let mut registry = Registry::builtins().unwrap();
    let navigation = ["canvas.fit_all", "canvas.fit_selection", "canvas.minimap_toggle", "canvas.prompt_overlays_toggle", "canvas.pan_to"];
    assert_eq!(
        nodecraft_engine::navigation_cmds::specs().into_iter().map(|spec| spec.id).collect::<std::collections::BTreeSet<_>>(),
        navigation.into_iter().collect()
    );
    let registered: std::collections::BTreeSet<_> = registry.specs().filter(|spec| navigation.contains(&spec.id)).map(|spec| spec.id).collect();
    assert_eq!(registered, navigation.into_iter().collect());
    for id in navigation {
        let spec = *registry.get(id).unwrap();
        assert_eq!(registry.register(spec).unwrap_err().kind, ErrorKind::Conflict);
    }
    let builtin_ids: std::collections::BTreeSet<_> = [
        "node.add",
        "node.remove",
        "node.move",
        "edge.connect",
        "edge.disconnect",
        "edit.undo",
        "edit.redo",
        "node.title",
        "node.param_set",
        "node.params_set_bulk",
        "node.model_preview",
        "node.set_model",
        "node.prompt_assist",
        "edge.rewire",
        "canvas.delete",
        "keys.set",
        "keys.remove",
        "keys.status",
        "keys.test",
        "library.add",
        "library.list",
        "library.assets",
        "library.history",
        "library.styles",
        "library.attach",
        "library.saved",
        "library.save_assets",
        "library.unsave_assets",
        "library.place_saved",
        "library.repair_saved",
        "template.list",
        "template.add",
        "template.refresh",
        "template.retrieve",
        "templates.update",
        "templates.status",
        "templates.clear_cache",
        "library.place",
        "library.remove",
        "canvas.stale",
        "canvas.create",
        "canvas.rename",
        "canvas.duplicate",
        "canvas.remove",
        "sheet.create",
        "sheet.list",
        "sheet.rows",
        "sheet.rows_add",
        "sheet.rows_duplicate",
        "sheet.rows_remove",
        "skill.create",
        "skill.delete",
        "skill.edit",
        "skill.enable",
        "skill.export",
        "skill.import",
        "skill.list",
        "skill.read",
        "sheet.row_move",
        "sheet.reference_wire",
        "sheet.reference_unwire",
        "sheet.expand",
        "sheet.rows_import",
        "sheet.place",
        "sheet.rename",
        "technique.draft",
        "technique.check",
        "technique.publish",
        "technique.list",
        "technique.show",
        "technique.place",
        "technique.upgrade",
        "technique.upgrade_all",
        "technique.detach",
        "app.form",
        "app.input_set",
        "technique.remove",
        "node.describe",
        "node.options",
        "models.catalog_refresh",
        "models.catalog_status",
        "options.refresh",
        "options.status",
        "comfy.nodes.refresh",
        "comfy.nodes.status",
        "comfy.workflow.import",
        "comfy.workflow.mapping",
        "comfy.workflow.mapping_set",
        "comfy.server.use",
        "provider.key.use",
        "comfy.models.list",
        "comfy.models.preview",
        "comfy.models.use",
        "comfy.models.add",
        "providers.settings_get",
        "providers.settings_set",
        "app.check_updates",
        "app.update_checks_on",
        "app.update_checks_off",
        "app.diagnostics",
        "app.open_log_folder",
        "app.update_status",
        "automation.mcp_server_set",
        "automation.mcp_server_status",
        "view.ui_scale.increase",
        "view.ui_scale.decrease",
        "view.ui_scale.reset",
        "view.ui_scale.set",
        "view.theme.set",
        "view.motion.set",
        "settings.get",
        "settings.set",
        "view.palette",
        "view.shortcuts",
        "view.project_menu",
        "view.sheets",
        "view.techniques",
        "view.elements",
        "view.app",
        "view.queue",
        "view.share",
        "view.budgets",
        "view.spending",
        "view.versions",
        "view.details",
        "view.viewer",
        "view.api_keys",
        "view.comfyui",
        "view.providers",
        "view.automation",
        "view.settings",
        "view.plugins",
        "view.agent",
        "app.install_update",
        "app.restart_to_update",
        "canvas.fit_all",
        "canvas.fit_selection",
        "canvas.minimap_toggle",
        "canvas.prompt_overlays_toggle",
        "canvas.pan_to",
        "node.create",
        "node.create_connected",
        "canvas.paste",
        "canvas.search_open",
        "canvas.search_query",
        "canvas.search_next",
        "canvas.search_previous",
        "canvas.search_close",
        "file.new",
        "file.open",
        "file.save",
        "file.save_as",
        "file.status",
        "file.cancel",
        "file.focus_owner",
        "run.quote",
        "run.changed",
        "run.workflow",
        "run.from_here",
        "run.start",
        "run.record",
        "usage.export_csv",
        "export.local_plan",
        "export.local_run",
        "export.results_plan",
        "export.results_start",
        "export.node_plan",
        "export.node_run",
        "export.results_zip_plan",
        "export.results_zip",
        "export.node_zip_plan",
        "export.node_zip",
        "export.recipe_preview",
        "recipe.read",
        "recipe.rebuild",
        "history.select",
        "history.previous",
        "history.next",
        "history.delete",
        "history.clear",
        "history.extract",
        "history.continue",
        "history.settings",
        "history.compare_settings",
        "history.restore_settings",
        "history.export",
        "history.copy",
        "export.status",
        "export.cancel",
        "tag.put",
        "tag.remove",
        "node.tag_set",
        "field.create",
        "field.update",
        "field.move",
        "field.remove",
        "node.field_set",
        "node.migrate",
        "canvas.tag_filter_open",
        "canvas.tag_filter_close",
        "canvas.tag_filter_set",
        "canvas.tag_filter_next",
        "canvas.tag_filter_previous",
        "canvas.auto_format",
        "comment.create",
        "comment.edit",
        "comment.reply",
        "comment.reply_remove",
        "comment.move",
        "comment.resolve",
        "comment.remove",
        "comment.compose",
        "comment.open",
        "canvas.comments_toggle",
        "edge.reorder",
        "perf.start",
        "perf.stop",
        "run.reuse",
        "node.cache_set",
        "node.variations_set",
        "node.bypass_set",
        "canvas.set_variation_cards",
        "canvas.set_card_layout",
        "node.shader_set",
        "shader.write",
        "shader.apply",
        "shader.save",
        "shader.place",
        "shader.update",
        "library.shaders",
        "library.remove_shader",
        "node.mask_set",
        "mask.create",
        "mask.margins_set",
        "mesh.capture",
        "mesh.view_set",
        "document.use_pages",
        "document.extract_page",
        "document.extract_text",
        "mask.edit",
        "image.tools",
        "image.tool",
        "mask.refit",
        "mask.status",
        "layers.list",
        "node.layers_set",
        "layers.add",
        "layers.update",
        "layers.remove",
        "layers.reorder",
        "layers.align",
        "layers.font_add",
        "layers.font_remove",
        "deck.create",
        "deck.list",
        "deck.set",
        "deck.slide_add",
        "deck.slide_update",
        "deck.slide_remove",
        "deck.slide_move",
        "deck.layer_update",
        "deck.export",
        "file.save_copy",
        "deck.export_images",
        "deck.font_add",
        "deck.font_remove",
        "timeline.list",
        "timeline.interchange",
        "timeline.export_interchange",
        "node.timeline_set",
        "timeline.update",
        "timeline.move",
        "timeline.split",
        "timeline.remove",
        "timeline.track_add",
        "timeline.track_remove",
        "timeline.caption_add",
        "timeline.caption_update",
        "timeline.caption_remove",
        "timeline.font_add",
        "timeline.font_remove",
        "plugins.list",
        "plugins.import",
        "plugins.update",
        "plugins.reload",
        "plugins.enable",
        "plugins.disable",
        "plugins.rollback",
        "plugins.uninstall",
        "plugins.grant",
        "plugins.revoke",
        "plugins.rights",
        "plugins.prune",
        "plugins.result",
        "plugins.forget",
        "perf.report",
        "perf.clear",
        "project.storage",
        "project.remove_unused_media",
        "file.versions",
        "file.restore_version",
        "file.forget_versions",
        "recovery.list",
        "recovery.open_copy",
        "recovery.delete",
        "backup.create",
        "backup.inspect",
        "backup.restore",
        "version.list",
        "version.save",
        "version.compare",
        "version.restore",
        "version.open",
        "version.rename",
        "version.delete",
        "usage.ownership",
        "usage.summary",
        "usage.reconcile_ownership",
        "usage.resolve_charge",
        "usage.unsettled",
        "usage.unresolved",
        "usage.resolve_unresolved",
        "run.estimate",
        "run.held",
        "run.held_retry",
        "run.held_place",
        "run.held_place_all",
        "run.held_discard",
        "run.jobs",
        "run.cancel",
        "run.cancel_all",
        "share.links",
        "share.link_create",
        "share.link_update",
        "share.link_revoke",
        "canvas.set_private",
        "share.start",
        "share.resume",
        "share.join",
        "share.set_name",
        "share.stop",
        "share.status",
        "element.create",
        "element.sheet",
        "element.list",
        "element.save",
        "element.place",
        "element.update",
        "library.elements",
        "library.remove_element",
        "library.rename_element",
        "library.share_element",
        "library.export_element",
        "library.import_element",
        "style.list",
        "style.use",
        "style.card",
        "folder.fill",
        "image.use_profile",
        "image.reduce",
        "video.convert",
    ]
    .into_iter()
    .collect();
    assert_eq!(registry.specs().map(|spec| spec.id).collect::<std::collections::BTreeSet<_>>(), builtin_ids);
    let spec = *registry.get("node.move").unwrap();
    assert_eq!(registry.register(spec).unwrap_err().kind, ErrorKind::Conflict);
    for id in ["nodot", ".empty", "Upper.case", "two..dots", "with space.name"] {
        assert_eq!(registry.register(CommandSpec { id, ..spec }).unwrap_err().kind, ErrorKind::InvalidInput);
    }
    assert_eq!(registry.specs().map(|spec| spec.id).collect::<std::collections::BTreeSet<_>>(), builtin_ids);
}

fn oversized_redo(_: &Context<'_>, _: &Value) -> Result<Effect, Error> {
    let changes = (0..17_u8)
        .map(|n| Change::PutComment {
            canvas: canvas(),
            comment: nodecraft_graph::Comment {
                id: nodecraft_types::CommentId::from_bytes([n; 16]),
                text: "x".repeat(1024 * 1024),
                pos: Position::default(),
                node: None,
                replies: vec![],
                resolved: false,
                author: None,
            },
        })
        .collect();
    Ok(Effect::Edit { changes: Changeset::new(changes), result: Value::Null, gesture: None })
}

#[test]
fn edits_with_small_undo_but_oversized_redo_are_rejected_atomically() {
    let mut registry = Registry::builtins().unwrap();
    registry
        .register(CommandSpec {
            id: "test.large",
            alternate_shortcuts: &[],
            input_schema: || json!({"type":"object"}),
            label: "Large",
            shortcut: None,
            params_doc: "{}",
            enabled: always,
            run: oversized_redo,
        })
        .unwrap();
    let mut session = Session::with_registry(project(), registry).unwrap();
    assert!(session.dispatch("test.large", &json!({})).is_err());
    assert_eq!(session.document(), &project());
    assert!(!session.can_undo());
    assert_eq!(session.revision(), 0);
}

#[test]
fn keys_commands_go_through_the_host_service_and_never_echo_keys() {
    use nodecraft_engine::commands::Services;
    use nodecraft_engine::secrets::{MemoryStore, register_key_service};
    use std::sync::Arc;
    let mut services = Services::default();
    register_key_service(&mut services, Arc::new(MemoryStore::default())).unwrap();
    let project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([3; 16]), "Keys").unwrap();
    let mut session = Session::new(project).unwrap().with_services(services);
    let set = session.dispatch("keys.set", &serde_json::json!({"account": "anthropic", "key": "sk-ant-abcdefghijk9876"})).unwrap();
    assert_eq!(set, serde_json::json!({"stored": true, "masked": "…9876"}));
    let status = session.dispatch("keys.status", &serde_json::json!({"account": "anthropic"})).unwrap();
    assert_eq!(status["stored"], true);
    // A headless host has no async HTTP to send a check on: unsupported at once, never blocking (#237).
    let test = session.dispatch("keys.test", &serde_json::json!({"account": "anthropic"})).unwrap_err();
    assert_eq!(test.kind, nodecraft_types::ErrorKind::Unsupported);
    assert!(!session.can_undo(), "keys never enter the document or its history");
    let err = session.dispatch("keys.set", &serde_json::json!({"account": "Bad Name", "key": "sk-leak-me-123456"})).unwrap_err();
    assert!(!err.to_string().contains("sk-leak"), "{err}");
    assert!(session.dispatch("keys.set", &serde_json::json!({"account": "openai"})).is_err(), "the key is required");
    assert_eq!(session.dispatch("keys.remove", &serde_json::json!({"account": "anthropic"})).unwrap(), serde_json::json!({"removed": true}));
    // A Google Cloud key is a service-account key file, checked and kept compact; one that isn't
    // is refused without being quoted (#742).
    let err = session
        .dispatch("keys.set", &serde_json::json!({"account": "google-cloud", "key": "{\"type\": \"service_account\", \"private_key\": \"leak-me\"}"}))
        .unwrap_err();
    assert_eq!(err.kind, nodecraft_types::ErrorKind::InvalidInput);
    assert!(!err.to_string().contains("leak-me") && err.to_string().contains("key file"), "{err}");
    assert_eq!(session.dispatch("keys.status", &serde_json::json!({"account": "google-cloud"})).unwrap()["stored"], false);
}
