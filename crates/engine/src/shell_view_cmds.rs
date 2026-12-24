//! What a person opens in the shell: the quick-add palette (`view.palette`), the list of keyboard
//! shortcuts (`view.shortcuts`), the project menu and every panel of the window (`view.queue`,
//! `view.budgets`, ...), so that all of them can be found by name in the palette.
//!
//! They change only what is on screen, never the document. A frontend [`install`]s an [`Opened`]
//! for the views it has and opens what it holds on its next frame. Each view is a host service of
//! its own, named after its command: one a host doesn't have (`nodecraft-cli` and a headless
//! session have none, the browser has no ComfyUI servers) is refused as unsupported.
use std::cell::Cell;
use std::rc::Rc;

use crate::commands::{CommandSpec, Context, Effect, params};
use crate::session::Session;
use nodecraft_types::{Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value, json};

pub const PALETTE: &str = "view.palette";
pub const SHORTCUTS: &str = "view.shortcuts";

/// The views, with the command that opens each, its label and what its documentation adds.
macro_rules! views {
    ($($view:ident $id:literal $label:literal $shortcut:expr, $doc:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum View {
            $($view,)*
        }

        impl View {
            pub const ALL: &[Self] = &[$(Self::$view,)*];

            /// The command that opens it, which is also the host service it asks.
            pub const fn id(self) -> &'static str {
                match self {
                    $(Self::$view => $id,)*
                }
            }
        }

        pub fn specs() -> Vec<CommandSpec> {
            vec![$(CommandSpec {
                id: $id,
                label: $label,
                shortcut: $shortcut,
                alternate_shortcuts: &[],
                input_schema: empty_schema,
                params_doc: concat!("{} -> {accepted: true}; opens ", $doc, ". In the app only. No document change."),
                enabled: |c, v| open(c, v, View::$view).map(|_| ()),
                run: |c, v| open(c, v, View::$view),
            },)*]
        }
    };
}

views! {
    Palette "view.palette" "Add a card or run a command" Some("Command+K"), "the quick-add palette in the middle of the open canvas";
    Shortcuts "view.shortcuts" "Keyboard shortcuts" None, "the list of keyboard shortcuts";
    ProjectMenu "view.project_menu" "File menu" None, "the project menu";
    Sheets "view.sheets" "Canvases" None, "the list of this project's canvases and Batch Generate sheets";
    Techniques "view.techniques" "Techniques" None, "the Techniques panel";
    Elements "view.elements" "Elements" None, "the Elements panel";
    App "view.app" "Open as app" None, "the selected Technique as a form";
    Queue "view.queue" "Queue" None, "the queue of jobs";
    Share "view.share" "Share" None, "the live sharing panel";
    Budgets "view.budgets" "Budgets" None, "the spending limits";
    Spending "view.spending" "Spending" None, "what jobs cost by day, model, provider and project";
    Versions "view.versions" "Versions" None, "the versions kept of the project and its earlier saves";
    Details "view.details" "Result details" None, "what the selected card's result was made with: prompt, model, settings, seed, inputs, time and cost";
    Viewer "view.viewer" "View or compare pictures" None, "the picture of the selected card large, or those of two selected cards side by side";
    ApiKeys "view.api_keys" "API keys" None, "the provider keys panel; it shows no key";
    Comfy "view.comfyui" "ComfyUI" None, "the ComfyUI servers panel";
    Providers "view.providers" "Providers" None, "this site's provider server addresses";
    Automation "view.automation" "Automation" None, "the built-in MCP server's panel";
    Settings "view.settings" "Settings" Some("Command+,"), "the settings of this installation";
    Plugins "view.plugins" "Plugins" None, "the plugin packages panel";
    Agent "view.agent" "Agent" None, "the agent beside the canvas";
}

/// What was asked for and isn't open yet, shared between the frontend and the session.
#[derive(Clone, Debug, Default)]
pub struct Opened(Rc<Cell<Option<View>>>);

impl Opened {
    pub fn take(&self) -> Option<View> {
        self.0.take()
    }
}

/// Gives `session` a frontend that opens `view` when it is put in `opened`.
pub fn install(session: &mut Session, opened: &Opened, view: View) -> Result<(), Error> {
    let opened = opened.clone();
    session.register_host_service(view.id(), move |_: &Value| {
        opened.0.set(Some(view));
        Ok(json!({"accepted": true}))
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

fn open(c: &Context<'_>, value: &Value, view: View) -> Result<Effect, Error> {
    let Empty {} = params(value)?;
    if !c.services.contains(view.id()) {
        return Err(Error::new(ErrorKind::Unsupported, "this host has no window to open it in"));
    }
    Ok(Effect::Service { capability: view.id(), request: json!({}) })
}

fn empty_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "properties": {}, "required": []})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frontend_gets_what_was_asked_for_once_and_a_host_without_the_view_refuses() {
        let mut session = Session::new(nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([11; 16]), "Views").unwrap()).unwrap();
        let opened = Opened::default();
        for view in View::ALL.iter().copied() {
            assert_eq!(session.dispatch(view.id(), &json!({})).unwrap_err().kind, ErrorKind::Unsupported, "{view:?}");
            install(&mut session, &opened, view).unwrap();
            assert!(session.dispatch(view.id(), &json!({"x": 1})).is_err());
            assert_eq!(opened.take(), None);
            session.dispatch(view.id(), &json!({})).unwrap();
            assert_eq!((opened.take(), opened.take()), (Some(view), None));
        }
        assert_eq!((View::Palette.id(), View::Shortcuts.id()), (PALETTE, SHORTCUTS));
        assert!(!session.can_undo());
    }
}
