//! The settings a person finds in the Settings panel, described once: the panel's rows and what
//! `settings.get` and `settings.set` take come from [`SETTINGS`].
//!
//! Every key of `config.toml` has a decision, and a test fails for one without: agents may set it
//! ([`AGENTS_MAY_SET`]), only a person may ([`PERSON_ONLY`]), or it isn't one of these settings and
//! is changed somewhere else ([`ELSEWHERE`]). What costs money, holds or names a key, lets others
//! in, names a program to run or decides about updates never goes on the first list.
use super::{CanvasSettings, InterfaceSize, NodeCraftSettings, RunSettings};
use nodecraft_types::{Error, ErrorKind};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// The panel's parts, in its order. One without settings isn't shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Appearance,
    Canvas,
    /// What a run asks before it starts.
    Runs,
    Exports,
    /// When NodeCraft speaks up by itself.
    Notices,
    Updates,
    MediaTools,
}

impl Section {
    pub const ALL: [Self; 7] = [Self::Appearance, Self::Canvas, Self::Runs, Self::Exports, Self::Notices, Self::Updates, Self::MediaTools];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Canvas => "Canvas",
            Self::Runs => "Runs",
            Self::Exports => "Exports",
            Self::Notices => "Notices",
            Self::Updates => "Updates",
            Self::MediaTools => "Media tools",
        }
    }
}

/// What a setting holds, and so which control it gets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    /// One of these values, each with the word a person reads.
    Choice(&'static [(&'static str, &'static str)]),
    /// A number from `min` to `max`, changed by `step` and kept to that many `digits`.
    Number {
        min: f64,
        max: f64,
        step: f64,
        digits: i32,
        unit: &'static str,
    },
    Switch,
    /// A program on this computer, by its absolute path, or `null` to look for it.
    Program,
}

/// One setting.
#[derive(Debug)]
pub struct Setting {
    /// The key in `config.toml`, as `section.key`.
    pub name: &'static str,
    pub section: Section,
    pub label: &'static str,
    /// One plain sentence.
    pub about: &'static str,
    pub control: Control,
    /// Whether it does something in the browser too.
    pub web: bool,
    get: fn(&NodeCraftSettings) -> Value,
    put: fn(&mut NodeCraftSettings, Value) -> Option<()>,
}

/// What an agent, an MCP client and the control channel may set.
pub const AGENTS_MAY_SET: &[&str] = &["appearance.theme", "appearance.motion", "appearance.interface_size", "canvas.scroll", "canvas.zoom_speed"];

/// What only a person may set, in the panel, and why.
pub const PERSON_ONLY: &[(&str, &str)] = &[
    ("runs.start_without_asking", "it lets runs start, and cost money, without a question"),
    ("runs.at_most_usd_cents", "it is how much a run may cost without a question"),
    ("export.include_recipe", "it decides what an exported image says about how it was made"),
    ("notices.runs", "it decides whether you hear of a run that ended or waits for you"),
    ("updates.check", "it decides whether NodeCraft looks for updates"),
    ("updates.channel", "it decides which updates NodeCraft offers"),
    ("media.ffmpeg", "it names a program NodeCraft runs"),
    ("media.ffprobe", "it names a program NodeCraft runs"),
];

/// The other keys of `config.toml`, and where a person changes each. No `settings.*` command reads
/// or sets them.
pub const ELSEWHERE: &[(&str, &str)] = &[
    ("canvas.minimap", "the map's own button"),
    ("keys.accounts", "the API keys panel"),
    ("keys.changed", "noted by NodeCraft"),
    ("providers.comfyui", "the ComfyUI panel"),
    ("providers.comfyui_default", "the ComfyUI panel"),
    ("providers.litellm_url", "the API keys panel"),
    ("providers.azure_openai_url", "the settings file"),
    ("providers.bedrock_region", "the settings file"),
    ("providers.google_cloud_location", "the settings file"),
    ("providers.base_urls", "the API keys panel"),
    ("providers.keys", "the API keys panel"),
    ("providers.install_salt", "made once by NodeCraft"),
    ("projects.recent", "Open recent"),
    ("updates.dismissed", "the update banner"),
    ("agent.endpoint", "the agent's own settings"),
    ("agent.model", "the agent's own settings"),
    ("agent.base_url", "the agent's own settings"),
    ("agent.mode", "the agent's own settings"),
    ("agent.budget_usd_cents", "the agent's own settings"),
    ("agent.open", "the agent's own button"),
    ("share.relay", "the Share panel"),
    ("share.name", "the Share panel"),
    ("budgets.per_call_usd_cents", "the Budgets panel"),
    ("budgets.session_usd_cents", "the Budgets panel"),
    ("budgets.project_usd_cents", "the Budgets panel"),
    ("budgets.total_usd_cents", "the Budgets panel"),
    ("automation.mcp_server", "the Automation panel"),
    ("automation.mcp_port", "the settings file"),
];

/// The unit of an amount of money, which a person reads in dollars.
pub const USD_CENTS: &str = " US cents";

/// The longest path a program may have.
const MAX_PATH: usize = 4096;

pub const FFMPEG: &str = "media.ffmpeg";
pub const FFPROBE: &str = "media.ffprobe";

/// Every setting, in the panel's order.
pub const SETTINGS: &[Setting] = &[
    Setting {
        name: "appearance.theme",
        section: Section::Appearance,
        label: "Theme",
        about: "The colours of the whole window.",
        control: Control::Choice(&[("dark", "Dark"), ("light", "Light")]),
        web: true,
        get: |s| word(&s.appearance.theme),
        put: |s, v| set(&mut s.appearance.theme, v),
    },
    Setting {
        name: "appearance.interface_size",
        section: Section::Appearance,
        label: "Interface size",
        about: "How large panels, menus and cards are drawn.",
        control: Control::Number { min: InterfaceSize::MIN as f64, max: InterfaceSize::MAX as f64, step: InterfaceSize::STEP as f64, digits: 0, unit: " %" },
        web: true,
        get: |s| json!(s.appearance.interface_size.percent()),
        put: |s, v| {
            s.appearance.interface_size = InterfaceSize::from_percent(v.as_f64()?)?;
            Some(())
        },
    },
    Setting {
        name: "appearance.motion",
        section: Section::Appearance,
        label: "Motion",
        about: "Less leaves out fades and moving parts.",
        control: Control::Choice(&[("full", "Full"), ("less", "Less")]),
        web: true,
        get: |s| word(&s.appearance.motion),
        put: |s, v| set(&mut s.appearance.motion, v),
    },
    Setting {
        name: "canvas.scroll",
        section: Section::Canvas,
        label: "Scrolling",
        about: "What the wheel or two fingers do on the canvas; pinching always zooms.",
        control: Control::Choice(&[("pan", "Moves"), ("zoom", "Zooms")]),
        web: true,
        get: |s| word(&s.canvas.scroll),
        put: |s, v| set(&mut s.canvas.scroll, v),
    },
    Setting {
        name: "canvas.zoom_speed",
        section: Section::Canvas,
        label: "Zoom speed",
        about: "How far each pinch or scroll zooms.",
        control: Control::Number { min: CanvasSettings::MIN_ZOOM_SPEED as f64, max: CanvasSettings::MAX_ZOOM_SPEED as f64, step: 0.25, digits: 2, unit: "×" },
        web: true,
        get: |s| json!(rounded(f64::from(s.canvas.zoom_speed()), 2)),
        put: |s, v| set(&mut s.canvas.zoom_speed, v),
    },
    Setting {
        name: "runs.start_without_asking",
        section: Section::Runs,
        label: "Start without asking",
        about: "Runs you start yourself begin at once if their price is known and small enough.",
        control: Control::Switch,
        web: true,
        get: |s| json!(s.runs.start_without_asking),
        put: |s, v| set(&mut s.runs.start_without_asking, v),
    },
    Setting {
        name: "runs.at_most_usd_cents",
        section: Section::Runs,
        label: "Amount per run",
        about: "The most a run may cost to start without asking. At 0.00 USD, only free runs do.",
        control: Control::Number { min: 0.0, max: RunSettings::MAX_USD_CENTS as f64, step: 5.0, digits: 0, unit: USD_CENTS },
        web: true,
        get: |s| json!(s.runs.at_most_usd_cents.min(RunSettings::MAX_USD_CENTS)),
        put: |s, v| {
            // Whole and in range already.
            s.runs.at_most_usd_cents = v.as_u64().or_else(|| v.as_f64().map(|cents| cents.clamp(0.0, RunSettings::MAX_USD_CENTS as f64) as u64))?;
            Some(())
        },
    },
    Setting {
        name: "export.include_recipe",
        section: Section::Exports,
        label: "Include recipe",
        about: "Stores how an image was made with it: the model, its settings and the prompt.",
        control: Control::Switch,
        web: true,
        get: |s| json!(s.export.include_recipe),
        put: |s, v| set(&mut s.export.include_recipe, v),
    },
    Setting {
        name: "notices.runs",
        section: Section::Notices,
        label: "Call for attention",
        about: "At the dock or taskbar, when a run ends, fails or needs a decision in the background.",
        control: Control::Switch,
        web: false,
        get: |s| json!(s.notices.runs),
        put: |s, v| set(&mut s.notices.runs, v),
    },
    Setting {
        name: "updates.check",
        section: Section::Updates,
        label: "Check at startup",
        about: "Looks for a newer release when NodeCraft starts; nothing is installed by itself.",
        control: Control::Switch,
        web: false,
        get: |s| json!(s.updates.check),
        put: |s, v| set(&mut s.updates.check, v),
    },
    Setting {
        name: "updates.channel",
        section: Section::Updates,
        label: "Releases",
        about: "Early releases bring new features sooner, with more rough edges.",
        control: Control::Choice(&[("stable", "Finished"), ("prerelease", "Early too")]),
        web: false,
        get: |s| word(&s.updates.channel),
        put: |s, v| set(&mut s.updates.channel, v),
    },
    Setting {
        name: FFMPEG,
        section: Section::MediaTools,
        label: "FFmpeg",
        about: "Plays, cuts and renders video and sound.",
        control: Control::Program,
        web: false,
        get: |s| path(s.media.ffmpeg.as_deref()),
        put: |s, v| set(&mut s.media.ffmpeg, v),
    },
    Setting {
        name: FFPROBE,
        section: Section::MediaTools,
        label: "FFprobe",
        about: "Reads what is in a media file; it comes with FFmpeg.",
        control: Control::Program,
        web: false,
        get: |s| path(s.media.ffprobe.as_deref()),
        put: |s, v| set(&mut s.media.ffprobe, v),
    },
];

/// The setting called `name`.
pub fn find(name: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|setting| setting.name == name)
}

impl Setting {
    pub fn get(&self, settings: &NodeCraftSettings) -> Value {
        (self.get)(settings)
    }

    /// The value it has when nobody changed it.
    pub fn default(&self) -> Value {
        self.get(&NodeCraftSettings::default())
    }

    /// `value` as this setting takes it: a number is brought into range, anything of another kind
    /// is refused, saying what would do.
    pub fn check(&self, value: &Value) -> Result<Value, Error> {
        let good = match self.control {
            Control::Choice(words) => value.as_str().filter(|value| words.iter().any(|(word, _)| word == value)).map(Value::from),
            Control::Number { min, max, digits, .. } => {
                value.as_f64().filter(|number| number.is_finite()).map(|number| json!(rounded(number.clamp(min, max), digits)))
            }
            Control::Switch => value.as_bool().map(Value::from),
            Control::Program => match value {
                Value::Null => Some(Value::Null),
                Value::String(path) if path.len() <= MAX_PATH && !path.contains('\0') && std::path::Path::new(path).is_absolute() => Some(json!(path)),
                _ => None,
            },
        };
        good.ok_or_else(|| Error::new(ErrorKind::InvalidInput, format!("{} takes {}", self.name, self.takes())))
    }

    /// Puts `value` in `settings`, checked as [`Self::check`] does, and returns it as it was put.
    pub fn set(&self, settings: &mut NodeCraftSettings, value: &Value) -> Result<Value, Error> {
        let value = self.check(value)?;
        (self.put)(settings, value).ok_or_else(|| Error::new(ErrorKind::InvalidInput, format!("{} takes {}", self.name, self.takes())))?;
        Ok(self.get(settings))
    }

    /// What it takes, for an error and for an agent.
    pub fn takes(&self) -> String {
        match self.control {
            Control::Choice(words) => words.iter().map(|(word, _)| format!("\"{word}\"")).collect::<Vec<_>>().join(" or "),
            Control::Number { min, max, .. } => format!("a number from {min} to {max}"),
            Control::Switch => "true or false".to_owned(),
            Control::Program => "the absolute path of a program, or null to look for it".to_owned(),
        }
    }

    /// Why only a person may set it; `None` when an agent may. One without a decision is the person's.
    pub fn person_only(&self) -> Option<&'static str> {
        if AGENTS_MAY_SET.contains(&self.name) {
            return None;
        }
        Some(PERSON_ONLY.iter().find(|(name, _)| *name == self.name).map_or("nobody decided that agents may", |(_, why)| why))
    }
}

fn word(value: &impl Serialize) -> Value {
    serde_json::to_value(value).unwrap_or_default()
}

fn path(path: Option<&std::path::Path>) -> Value {
    path.map_or(Value::Null, |path| json!(path.to_string_lossy()))
}

fn set<T: DeserializeOwned>(place: &mut T, value: Value) -> Option<()> {
    *place = serde_json::from_value(value).ok()?;
    Some(())
}

fn rounded(number: f64, digits: i32) -> f64 {
    let scale = 10f64.powi(digits);
    (number * scale).round() / scale
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
