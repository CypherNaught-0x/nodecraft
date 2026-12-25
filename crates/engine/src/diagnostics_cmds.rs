//! What a bug report needs (rec-6): `app.diagnostics` reads NodeCraft's version, the system, the
//! graphics card, whether FFmpeg was found and the latest warnings as one text, and
//! `app.open_log_folder` shows the log's files.
//!
//! The desktop app [`install`]s the [`Diagnostics`] it logs to; without one (the CLI, a headless
//! session, the browser) the report still says what it can. The text has no keys, prompts, links
//! or file paths in it ([`crate::diagnostics::redact`]). It goes nowhere by itself: the app shows
//! it, and a person copies it.
use crate::commands::{CommandSpec, Context, Effect, Phase, params};
use crate::diagnostics::Diagnostics;
use crate::session::Session;
use nodecraft_types::{Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value, json};

/// The host service that shows the log in the system's file manager.
pub const SERVICE: &str = "app.log_folder";
pub const REPORT: &str = "app.diagnostics";
pub const OPEN_FOLDER: &str = "app.open_log_folder";

/// Gives `session` the log the app writes, for both commands to read.
pub fn install(session: &mut Session, diagnostics: Diagnostics) {
    session.swap_resource(Some(diagnostics));
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

fn report(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let Empty {} = params(value)?;
    // Availability checks (the palette's, every frame) don't build the report.
    if c.phase == Phase::Preview {
        return Ok(Effect::None { result: Value::Null });
    }
    let own = Diagnostics::default();
    let diagnostics = c.resources.get::<Diagnostics>().unwrap_or(&own);
    Ok(Effect::None { result: diagnostics.report(c.perf.renderer()) })
}

fn open_folder(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let Empty {} = params(value)?;
    let diagnostics = c
        .resources
        .get::<Diagnostics>()
        .filter(|_| c.services.contains(SERVICE))
        .ok_or_else(|| Error::new(ErrorKind::Unsupported, "only the desktop app has a log folder to open"))?;
    diagnostics.log_file()?;
    // The host knows where it is; the path isn't put into the request or the answer.
    Ok(Effect::Service { capability: SERVICE, request: json!({}) })
}

fn schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "properties": {}, "required": [], "additionalProperties": false})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: REPORT,
            label: "Copy diagnostics",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "{} -> {text, version, system, graphics, ffmpeg, log: {written, problem}, warnings: [{time, severity, source, message, times}] | null, earlier: {closed_normally, last_line, warnings} | null}; what a bug report about NodeCraft needs. `text` is the whole report for people; `warnings` are the latest of this session (null outside the desktop app, where none are collected) and `earlier` is how the one before ended, or of several the one that crashed. Keys, prompts, links and file paths are left out. Copies and sends nothing. Read-only.",
            enabled: |c, v| report(c, v).map(|_| ()),
            run: report,
        },
        CommandSpec {
            id: OPEN_FOLDER,
            label: "Open log folder",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "{} -> {opened: true}; shows the desktop app's log file in the system's file manager. Desktop app only.",
            enabled: |c, v| open_folder(c, v).map(|_| ()),
            run: open_folder,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::Severity;
    use crate::impact::Impact;

    fn session() -> Session {
        let project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([6; 16]), "Diagnostics").unwrap();
        Session::new(project).unwrap()
    }

    #[test]
    fn the_report_is_there_without_a_log_and_the_folder_isn_t() {
        let mut session = session();
        let report = session.dispatch(REPORT, &json!({})).unwrap();
        assert!(report["text"].as_str().unwrap().starts_with(&format!("NodeCraft {}", crate::build_info::VERSION)));
        assert_eq!((report["warnings"].clone(), report["earlier"].clone()), (Value::Null, Value::Null));
        assert_eq!(session.enabled(OPEN_FOLDER, &json!({})).unwrap_err().kind, ErrorKind::Unsupported);
        for bad in [json!({"path": "/etc"}), json!(3), json!("x")] {
            for id in [REPORT, OPEN_FOLDER] {
                assert_eq!(session.dispatch(id, &bad).unwrap_err().kind, ErrorKind::InvalidInput, "{id} {bad}");
            }
        }
    }

    #[test]
    fn the_commands_read_the_app_s_log_and_change_nothing() {
        let mut session = session();
        let folder = tempfile::tempdir().unwrap();
        let log = Diagnostics::default();
        install(&mut session, log.clone());
        session.register_host_service(SERVICE, |request| Ok(json!({"opened": true, "request": request}))).unwrap();
        // Settings kept in memory: there is no folder, and the reason is given.
        let refused = session.enabled(OPEN_FOLDER, &json!({})).unwrap_err();
        assert!(refused.message.contains("no settings folder"), "{}", refused.message);
        log.keep_files(Some(folder.path()));
        log.record(Severity::Warning, "nodecraft_test", "can't open /Users/maria/fox.ncraft");
        let before = (session.document().clone(), session.revision(), session.can_undo());
        let report = session.dispatch(REPORT, &json!({})).unwrap();
        assert_eq!(report["warnings"][0]["message"], "can't open <path>");
        assert_eq!(report["log"], json!({"written": true, "problem": null}));
        assert_eq!(session.dispatch(OPEN_FOLDER, &json!({})).unwrap(), json!({"opened": true, "request": {}}));
        assert_eq!((session.document().clone(), session.revision(), session.can_undo()), before);
        // An agent that asks before it acts asks before it reads the log.
        let Impact::Host(effects) = session.impact(REPORT, &json!({})).unwrap() else { panic!("asks first") };
        let said = effects.lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("; ");
        for part in ["the agent's model", "what computer", "latest warnings", "session before ended"] {
            assert!(said.contains(part), "{part}: {said}");
        }
        assert_eq!(session.impact("perf.report", &json!({})).unwrap(), Impact::Read);
    }
}
