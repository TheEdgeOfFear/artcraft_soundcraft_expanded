//! SoundCraft / Setup › Preferences: the complete settings surface, with every control wired
//! to persistent per-machine storage, staged draft edits (OK / Cancel), commands, and runtime hooks.

use crate::SoundApp;
use crate::theme::{ThemeMode, Tokens};
use egui::{Key, Modifiers, RichText, Stroke, vec2};
use serde_json::json;
use std::collections::BTreeMap;

/// Persistent key-value store for all Preferences controls (`UiState::prefs_values`).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PreferencesValues(pub BTreeMap<String, String>);

impl PreferencesValues {
    pub fn get_opt(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    pub fn get_str<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.0.get(key).map_or(default, String::as_str)
    }

    pub fn set_str(&mut self, key: &str, val: &str) {
        self.0.insert(key.to_string(), val.to_string());
    }

    pub fn get_bool(&self, key: &str, default: bool) -> bool {
        self.0.get(key).map_or(default, |s| s == "true")
    }

    pub fn set_bool(&mut self, key: &str, val: bool) {
        self.0.insert(key.to_string(), val.to_string());
    }

    pub fn get_usize(&self, key: &str, default: usize) -> usize {
        self.0.get(key).and_then(|s| s.split_whitespace().next()).and_then(|s| s.parse::<usize>().ok()).unwrap_or(default)
    }

    pub fn get_f32(&self, key: &str, default: f32) -> f32 {
        self.0.get(key).and_then(|s| s.split_whitespace().next()).and_then(|s| s.replace('−', "-").parse::<f32>().ok()).unwrap_or(default)
    }
}

/// Stable, collision-free key for a preference control.
pub fn pref_key(page: PreferencesPage, section: &str, label: &str) -> String {
    let slug = |s: &str| -> String {
        let mut out = String::with_capacity(s.len());
        let mut prev_us = false;
        for c in s.chars() {
            if c.is_ascii_alphanumeric() {
                out.push(c.to_ascii_lowercase());
                prev_us = false;
            } else if !prev_us && !out.is_empty() {
                out.push('_');
                prev_us = true;
            }
        }
        while out.ends_with('_') {
            out.pop();
        }
        out
    };
    format!("{}.{}.{}", slug(page.label()), slug(section), slug(label))
}

/// Syncs live engine/UI behaviors when a preference value changes.
pub(crate) fn sync_live_preference(app: &mut SoundApp, key: &str, value: &str) {
    if key == pref_key(PreferencesPage::Operation, "Transport", "Timeline Insertion and Play Start Follow Playback") {
        let on = value == "true";
        let _ = app.engine.execute("options.insertion_follows_playback", &json!({"value": on}));
    }
}

const PREFERENCES_WINDOW_WIDTH: f32 = 900.0;
const PREFERENCES_WINDOW_HEIGHT: f32 = 945.0;
const PREFERENCES_BODY_HEIGHT: f32 = 800.0;
const PREFERENCES_SCREEN_MARGIN: f32 = 24.0;
const PREFERENCES_MIN_HEIGHT: f32 = 320.0;

/// One of the pages exposed by the Preferences window, in shortcut order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferencesPage {
    #[default]
    Display,
    Operation,
    Editing,
    Mixing,
    Metering,
    Processing,
    Midi,
    Collaboration,
    Synchronization,
    /// AI Agents: the shared Agents page of the Craft apps, listed after the reference pages while
    /// this window takes agents. With the suite's `AI-MCP` flag the ArtCraft Launcher's switch
    /// decides; without it the page's *Let AI agents use this window* lets agents in. Not in [`Self::ALL`]: it has
    /// no page shortcut.
    Agents,
}

/// Controls when optional interface animation and decoration are reduced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReduceVisualEffects {
    #[default]
    Never,
    Playback,
    Always,
}

impl ReduceVisualEffects {
    pub const ALL: [Self; 3] = [Self::Never, Self::Playback, Self::Always];

    /// Returns the text shown for this mode in preference selectors.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Never => "Never",
            Self::Playback => "Only During Playback",
            Self::Always => "Always",
        }
    }

    /// Returns the stable command and persistence identifier for this mode.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::Playback => "playback",
            Self::Always => "always",
        }
    }

    /// Parses a command or persistence identifier into a visual-effects mode.
    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "never" => Some(Self::Never),
            "playback" => Some(Self::Playback),
            "always" => Some(Self::Always),
            _ => None,
        }
    }
}

/// The level a send made in the Mix window starts at (Mixing › Sends Default to).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SendsDefault {
    // Stored and set (`ui.set`) with the same ids as `ui.sends_default` takes.
    #[default]
    #[serde(rename = "-inf")]
    NegativeInfinity,
    #[serde(rename = "0")]
    Unity,
}

impl SendsDefault {
    pub const ALL: [Self; 2] = [Self::NegativeInfinity, Self::Unity];

    /// Returns the text shown for this level in the preference selector.
    pub const fn label(self) -> &'static str {
        match self {
            Self::NegativeInfinity => "−∞ dB",
            Self::Unity => "0 dB",
        }
    }

    /// Returns the stable command and persistence identifier for this level.
    pub const fn id(self) -> &'static str {
        match self {
            Self::NegativeInfinity => "-inf",
            Self::Unity => "0",
        }
    }

    /// Parses a command or persistence identifier into a default send level.
    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "-inf" => Some(Self::NegativeInfinity),
            "0" => Some(Self::Unity),
            _ => None,
        }
    }

    /// The send level in dB; −∞ is the mixer's -144 dB floor.
    pub const fn level_db(self) -> f32 {
        match self {
            Self::NegativeInfinity => -144.0,
            Self::Unity => 0.0,
        }
    }
}

impl PreferencesPage {
    pub const ALL: [Self; 9] = [
        Self::Display,
        Self::Operation,
        Self::Editing,
        Self::Mixing,
        Self::Metering,
        Self::Processing,
        Self::Midi,
        Self::Collaboration,
        Self::Synchronization,
    ];

    /// Returns the page title shown in the tab strip.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Display => "Display",
            Self::Operation => "Operation",
            Self::Editing => "Editing",
            Self::Mixing => "Mixing",
            Self::Metering => "Metering",
            Self::Processing => "Processing",
            Self::Midi => "MIDI",
            Self::Collaboration => "Collaboration",
            Self::Synchronization => "Synchronization",
            Self::Agents => "AI Agents",
        }
    }

    /// Returns the static section catalog belonging to this page.
    const fn sections(self) -> &'static [Section] {
        match self {
            Self::Display => DISPLAY,
            Self::Operation => OPERATION,
            Self::Editing => EDITING,
            Self::Mixing => MIXING,
            Self::Metering => METERING,
            Self::Processing => PROCESSING,
            Self::Midi => MIDI,
            Self::Collaboration => COLLABORATION,
            Self::Synchronization => SYNCHRONIZATION,
            // Drawn whole by the shared Agents page (`agents_page`).
            Self::Agents => &[],
        }
    }
}

/// Values edited in the window before the user applies or cancels them.
#[derive(Debug, Clone)]
struct PreferencesDraft {
    theme: ThemeMode,
    reduce_visual_effects: ReduceVisualEffects,
    undo_levels: usize,
    sends_default: SendsDefault,
    language: crate::localization::Language,
    values: PreferencesValues,
    theme_edited: bool,
    reduce_visual_effects_edited: bool,
    undo_levels_edited: bool,
    sends_default_edited: bool,
    language_edited: bool,
    values_edited: bool,
}

impl PreferencesDraft {
    /// Starts a clean draft from the current live, per-machine settings.
    fn from_live(app: &SoundApp) -> Self {
        Self {
            theme: app.ui.theme,
            reduce_visual_effects: app.ui.reduce_visual_effects,
            undo_levels: app.ui.undo_levels,
            sends_default: app.ui.sends_default,
            language: app.ui.language,
            values: app.ui.prefs_values.clone(),
            theme_edited: false,
            reduce_visual_effects_edited: false,
            undo_levels_edited: false,
            sends_default_edited: false,
            language_edited: false,
            values_edited: false,
        }
    }

    /// Pulls in scripted setting changes while retaining fields edited in this window.
    fn sync_unedited_from_live(&mut self, app: &SoundApp) {
        if !self.theme_edited {
            self.theme = app.ui.theme;
        }
        if !self.reduce_visual_effects_edited {
            self.reduce_visual_effects = app.ui.reduce_visual_effects;
        }
        if !self.undo_levels_edited {
            self.undo_levels = app.ui.undo_levels;
        }
        if !self.sends_default_edited {
            self.sends_default = app.ui.sends_default;
        }
        if !self.language_edited {
            self.language = app.ui.language;
        }
        if !self.values_edited {
            self.values = app.ui.prefs_values.clone();
        }
    }

    /// Remembers which values the user changed during the current UI frame.
    fn remember_user_edits(&mut self, before: &Self) {
        self.theme_edited |= self.theme != before.theme;
        self.reduce_visual_effects_edited |= self.reduce_visual_effects != before.reduce_visual_effects;
        self.undo_levels_edited |= self.undo_levels != before.undo_levels;
        self.sends_default_edited |= self.sends_default != before.sends_default;
        self.language_edited |= self.language != before.language;
        self.values_edited |= self.values != before.values;
    }
}

/// Immediate actions queued by preference buttons.
enum PrefButtonAction {
    ResetWarnings,
    PickLocation(String),
    SaveLogs,
    ResetLogging,
}

/// Selectable options for each `Control::Choice`.
fn choice_options(label: &str) -> &'static [&'static str] {
    match label {
        "Organize Plugin Menus By" => &["Flat List", "Category", "Manufacturer", "Category & Manufacturer"],
        "Organize Track I/O Menus By" => &["Type", "Width", "Port Order"],
        "Default Track Color Coding" => &["None", "Track Type", "Track Number", "Channel Strip Color"],
        "Default Clip Color Coding" => &["None", "Track Color", "Clip List Color", "Marker Color", "Channel Color"],
        "Original Track Height While Pinned" => &["Micro", "Mini", "Small", "Medium", "Large", "Jumbo", "Extreme"],
        "Back/Forward Time Scale" => &["Bars|Beats", "Min:Secs", "Timecode", "Feet+Frames", "Samples"],
        "Record Enable Buttons" => &["Latch Audio Tracks", "Cancels Previous on Audio Tracks", "Latch All Tracks"],
        "Play Start Latency" => &["1 — Shortest", "2", "3", "4", "5 — Longest"],
        "Slewing" => &["Enabled", "Disabled While Looping", "Disabled"],
        "Number Keys 1–5 Control" => &["Zoom Presets", "Memory Locations", "Track Heights"],
        "Double-Clicking an Audio Clip Opens" => &["Name Dialog", "AudioSuite", "Clip Effects", "Nothing"],
        "Smart Tool Fade Adjustment" => &["Always On", "Drag Only", "Disabled"],
        "Add New Playlists" => &["At Bottom", "At Top", "After Selected"],
        "Vertical MIDI Zoom" => &["Selection", "Last Used", "Fit All Notes"],
        "Horizontal Zoom" => &["Selection", "Last Used"],
        "Track Height" => &["Micro", "Mini", "Small", "Medium", "Large", "Fit to Window", "No Change"],
        "Track View" => &["No Change", "Waveform", "Volume", "Blocks", "Analysis"],
        "Default EQ" => &["None", "7-Band EQ", "1-Band EQ", "Channel Strip"],
        "Default EQ Insert Slot" | "Default Dynamics Insert Slot" => &["None", "Slot A", "Slot B", "Slot C", "Slot D", "Slot E"],
        "Default Dynamics" => &["None", "Compressor/Limiter", "Expander/Gate", "Tight Metal Gate", "Channel Strip"],
        "EQ and Dynamics Cycling Starts at Insert" => &["None", "Insert 1", "Insert 2", "Insert 3", "Insert 4", "Insert 5"],
        "Degree of Thinning" => &["None", "Some", "More", "Most"],
        "Time Mode" => &["Samples", "Milliseconds"],
        "New Session Fold Down" | "Current Session Fold Down" => &["Modern", "Legacy", "ITU-R BS.775"],
        "New Session 5.x to 7.x/9.x" | "Current Session 5.x to 7.x/9.x" => &["Direct to Rear Surrounds", "Phantom Center", "Equal Power"],
        "New Session 7.x/9.x to 5.x" | "Current Session 7.x/9.x to 5.x" => &["Downmix to Surrounds", "Drop Rear Surrounds"],
        "Meter Type" => METER_TYPES,
        "Processor" => &["Time Stretch", "Pitch Shift", "Spectral"],
        "Default Settings" => &["Factory Default", "Rhythmic", "Polyphonic", "Monophonic"],
        "Sample Rate Conversion Quality" => &["Low", "Good", "Better", "Best", "Highest"],
        "Default Plugin" => &["Polyphonic", "Rhythmic", "Monophonic", "Varispeed", "Rendered (High Quality)"],
        "Parallel Task Optimization" => &["Low", "Medium", "High"],
        "Double-Clicking a MIDI Clip Opens" => &["Docked MIDI Editor", "Floating MIDI Editor", "MIDI Event List", "Score Editor"],
        "MIDI Merge Release Mode" => &["Latch Until Next Event", "Send Note Off Immediately", "All Notes Off on Stop"],
        "Lock File Extension" => &[".lock", ".lck", ".scraft.lock"],
        "Controlled Device Type" => &["Non-Linear Device", "Linear Transport", "MMC Device"],
        _ => &[],
    }
}

/// Transient Preferences-window state that is never stored in a session.
#[derive(Debug, Default)]
pub struct PreferencesState {
    search: String,
    draft: Option<PreferencesDraft>,
    popup_open: bool,
}

impl PreferencesState {
    /// Drops unapplied values and search text when the window is closed by any route.
    pub(crate) fn discard_draft(&mut self) {
        self.draft = None;
        self.search.clear();
        self.popup_open = false;
    }
}

/// A declarative preference control, including disabled placeholders without a backend yet.
#[derive(Clone, Copy)]
enum Control {
    Check(&'static str),
    Choice(&'static str, &'static str),
    ChoiceOptions(&'static str, &'static str, &'static [&'static str]),
    Value(&'static str, &'static str),
    Button(&'static str),
    Radios(&'static str, &'static [&'static str]),
    Theme,
    ReduceVisualEffects,
    UndoLevels,
    SendsDefault,
}

impl Control {
    /// Returns the user-facing name used by the control and search index.
    const fn label(self) -> &'static str {
        match self {
            Self::Check(label)
            | Self::Button(label)
            | Self::Choice(label, _)
            | Self::ChoiceOptions(label, _, _)
            | Self::Value(label, _)
            | Self::Radios(label, _) => label,
            Self::Theme => "UI Theme",
            Self::ReduceVisualEffects => "Reduce Visual Effects",
            Self::UndoLevels => "Levels of Undo",
            Self::SendsDefault => "Sends Default to",
        }
    }

    /// Builds the searchable text from a control's label, value and available choices.
    fn search_text(self) -> String {
        let both = bilingual;
        match self {
            Self::Choice(label, value) | Self::Value(label, value) => format!("{} {}", both(label), both(value)),
            Self::ChoiceOptions(label, value, values) => {
                format!("{} {} {}", both(label), both(value), values.iter().map(|value| both(value)).collect::<Vec<_>>().join(" "))
            }
            Self::Radios(label, values) => format!("{} {}", both(label), values.iter().map(|value| both(value)).collect::<Vec<_>>().join(" ")),
            Self::ReduceVisualEffects => {
                let modes = ReduceVisualEffects::ALL.map(|mode| both(mode.label())).join(" ");
                format!("{} {modes}", both(self.label()))
            }
            Self::SendsDefault => {
                let levels = SendsDefault::ALL.map(|level| both(level.label())).join(" ");
                format!("{} {levels}", both(self.label()))
            }
            _ => both(self.label()),
        }
    }
}

/// A titled group of controls within a preference page.
#[derive(Clone, Copy)]
struct Section {
    title: &'static str,
    controls: &'static [Control],
}

const DISPLAY: &[Section] = &[
    Section {
        title: "Basics",
        controls: &[
            Control::Check("Track Position Numbers Stay with Hidden Tracks"),
            Control::Check("Function Tool Tips"),
            Control::Check("Detailed Tool Tips"),
            Control::Value("Edit Window Default Length", "00:00:00:00"),
            Control::Choice("Organize Plugin Menus By", "Category & Manufacturer"),
            Control::Choice("Organize Track I/O Menus By", "Type"),
            Control::Check("Auto-Switch Input Language"),
            Control::Choice("Language", "English"),
            Control::Check("Default Automatic Naming to English"),
            Control::Theme,
            Control::ReduceVisualEffects,
        ],
    },
    Section {
        title: "General Color",
        controls: &[
            Control::Check("MIDI Note Color Shows Velocity"),
            Control::Choice("Default Track Color Coding", "Track Type"),
            Control::Choice("Default Clip Color Coding", "Track Color"),
        ],
    },
    Section {
        title: "Warnings & Dialogs",
        controls: &[
            Control::Button("Reset “Don’t Show This Again” Settings"),
            Control::Check("Show Dashboard Window at Startup"),
            Control::Check("Show Dashboard After Closing a Session"),
        ],
    },
    Section {
        title: "Marker Colors",
        controls: &[
            Control::Check("Randomize Marker Color Upon Creation"),
            Control::Check("Show Marker Lane Colors in Timeline Rulers"),
            Control::Check("Show Marker Lane Colors in Tracks"),
        ],
    },
    Section {
        title: "Pinned Tracks",
        controls: &[
            Control::Check("Auto-Adjust Pinned Area for Tracks"),
            Control::Check("Adjusting Pinned Area Resizes Tracks"),
            Control::Choice("Original Track Height While Pinned", "Small"),
        ],
    },
];

const OPERATION: &[Section] = &[
    Section {
        title: "Transport",
        controls: &[
            Control::Check("Timeline Insertion and Play Start Follow Playback"),
            Control::Check("Edit Insertion Follows Scrub and Shuttle"),
            Control::Check("Audio During Fast Forward and Rewind"),
            Control::Check("Latch Fast Forward and Rewind"),
            Control::Check("Play Start Follows Timeline Selection"),
            Control::Check("Dynamic Transport Follows Selection During Playback"),
            Control::Check("Reserve Voices for Preview in Context"),
            Control::Value("Custom Shuttle Lock Speed", "800 %"),
            Control::Value("Custom Fast Forward/Rewind Speed", "300 %"),
            Control::Value("Back/Forward Amount", "2|0|000"),
            Control::Choice("Back/Forward Time Scale", "Bars|Beats"),
            Control::Radios("Numeric Keypad", &["Classic", "Transport", "Shuttle"]),
            Control::Check("Use Separate Play and Stop Keys"),
        ],
    },
    Section {
        title: "Record",
        controls: &[
            Control::Choice("Record Enable Buttons", "Latch Audio Tracks"),
            Control::Check("Enable Automation in Record"),
            Control::Check("Link Record and Play Faders"),
            Control::Check("Audio Track Record Lock"),
            Control::Check("Transport Record Lock"),
            Control::Check("Disable Input Monitoring when Disarming a Stopped Track"),
            Control::Check("Mute Record-Armed Tracks While Stopped"),
            Control::Check("Enable DSP Mode for Record-Armed or Input-Monitored Tracks"),
            Control::Check("Disable DSP Mode when Disabling Record and Input"),
            Control::Check("Console-Style Input Monitoring Indicators"),
            Control::Check("Create New Playlists when Loop Recording"),
            Control::Radios("Online Recording Starts", &["At Timecode Lock", "At Insertion or Selection"]),
            Control::Value("Destructive Punch File Length", "25 minutes"),
        ],
    },
    Section {
        title: "Auto Backup",
        controls: &[
            Control::Check("Enable Session File Auto Backup"),
            Control::Value("Keep Most Recent Session Backups", "10"),
            Control::Value("Backup Every", "5 minutes"),
        ],
    },
    Section {
        title: "Miscellaneous",
        controls: &[
            Control::Check("Mouse Wheel Scrolling Snaps to Track"),
            Control::Value("Clip Auto Fade In/Out Length", "0 ms"),
            Control::Value("Local Waveform Cache Versions", "0"),
        ],
    },
    Section {
        title: "User Media and Settings Location",
        controls: &[
            Control::Button("Change Documentation and Settings Location"),
            Control::Button("Change Project Media Cache Location"),
            Control::Button("Change Sound Libraries Location"),
            Control::Check("Show Sound Libraries in Workspace Locations"),
        ],
    },
    Section {
        title: "Video",
        controls: &[
            Control::Check("Enable GPU Processing"),
            Control::Check("Prevent Tearing"),
            Control::Choice("Play Start Latency", "1 — Shortest"),
            Control::Choice("Slewing", "Disabled While Looping"),
        ],
    },
    Section {
        title: "Data Collection and Personalization",
        controls: &[Control::Check("Anonymous Usage Data"), Control::Check("Personalize the Experience")],
    },
    Section {
        title: "Logging",
        controls: &[Control::Button("Save Logs"), Control::Button("Reset Logging"), Control::Check("Advanced Video Logging")],
    },
];

const EDITING: &[Section] = &[
    Section {
        title: "Clips",
        controls: &[
            Control::Check("Clip List Selection Follows Edit Selection"),
            Control::Check("Edit Selection Follows Clip List Selection"),
            Control::Check("Auto-Name Separated Clips"),
            Control::Check("Separate Clip Operates on All Related Takes"),
            Control::Check("Send Fully Overlapped Clips to a Playlist While Editing"),
            Control::Check("Send Fully Overlapped Clips to a Playlist While Recording"),
            Control::Check("Tab Respects Breakpoints in Automation Lanes"),
            Control::Check("Double-Click Selects Automation Breakpoints"),
            Control::Value("Clip Gain Nudge Value", "0.5 dB"),
            Control::Choice("Number Keys 1–5 Control", "Zoom Presets"),
            Control::Choice("Double-Clicking an Audio Clip Opens", "Name Dialog"),
        ],
    },
    Section {
        title: "Fades",
        controls: &[
            Control::Value("Fades Dialog Preview Pre-Roll", "3000 ms"),
            Control::Value("Fades Dialog Preview Post-Roll", "3000 ms"),
            Control::Value("Punch Recording Crossfade Length", "0 ms"),
            Control::Check("Preserve Fades when Editing"),
            Control::Check("Auto Accept Adjust Bounds"),
            Control::Choice("Smart Tool Fade Adjustment", "Always On"),
            Control::Button("Default Fade In"),
            Control::Button("Default Fade Out"),
            Control::Button("Default Crossfade"),
            Control::Button("Default Sliced-Loop Fade"),
        ],
    },
    Section {
        title: "Tracks",
        controls: &[
            Control::Check("New Tracks Default to Tick Timebase"),
            Control::Check("Suppress Name Dialog when Creating New Playlists"),
            Control::Check("Show Target Playlists after Sending a Clip Selection"),
            Control::Choice("Add New Playlists", "At Bottom"),
        ],
    },
    Section {
        title: "Zoom Toggle",
        controls: &[
            Control::Choice("Vertical MIDI Zoom", "Selection"),
            Control::Choice("Horizontal Zoom", "Selection"),
            Control::Check("Remove Range Selection after Zooming In"),
            Control::Choice("Track Height", "Fit to Window"),
            Control::Choice("Track View", "No Change"),
            Control::Check("Separate Grid Settings when Zoomed In"),
            Control::Check("Zoom Toggle Follows Edit Selection"),
        ],
    },
    Section {
        title: "Memory Locations",
        controls: &[
            Control::Check("Auto-Name Memory Locations when Playing"),
            Control::Check("Recall Memory Location at Original Track"),
            Control::Check("Marker Target Follows First Selected Track"),
        ],
    },
    Section { title: "Undo", controls: &[Control::UndoLevels] },
];

const MIXING: &[Section] = &[
    Section {
        title: "Setup",
        controls: &[
            Control::SendsDefault,
            Control::Check("Send Pans Default to Follow Main Pan"),
            Control::Check("Use Absolute Pan Linking"),
            Control::Check("Allow Sends to Persist During Low-Latency Monitoring"),
            Control::Choice("Default EQ", "None"),
            Control::Choice("Default EQ Insert Slot", "None"),
            Control::Choice("Default Dynamics", "None"),
            Control::Choice("Default Dynamics Insert Slot", "None"),
            Control::Check("Auto Insert Default Plugins from Control Surfaces"),
        ],
    },
    Section {
        title: "Controllers",
        controls: &[
            Control::Check("Edit Window Follows Banking"),
            Control::Check("Edit Window Follows Selection"),
            Control::Check("Mix Window Follows Banking"),
            Control::Check("Mix Window Follows Selection"),
            Control::Check("Scroll to Track Banks Controllers"),
            Control::Check("Always Fill Channel Strips when Banking"),
            Control::Check("Always Show Assignable Knob Highlight"),
            Control::Value("Touch Timeout", "1000 ms"),
            Control::Choice("EQ and Dynamics Cycling Starts at Insert", "None"),
        ],
    },
    Section {
        title: "Automation",
        controls: &[
            Control::Check("Smooth and Thin Data after Pass"),
            Control::Choice("Degree of Thinning", "Some"),
            Control::Check("Plugin Controls Default to Auto-Enabled"),
            Control::Check("Suppress Automation Write-To Warnings"),
            Control::Check("Latch Switch Controls in Touch Mode"),
            Control::Check("Allow Latch Prime in Stop"),
            Control::Check("Coalesce when Removing Members from a VCA Group"),
            Control::Check("Standard VCA Logic for Group Attributes"),
            Control::Check("Include Sends in Trim Mode"),
            Control::Check("Include Control Changes in Undo Queue"),
            Control::Check("Link Object and Audio Recording"),
            Control::Radios("After Write Pass, Switch To", &["Touch", "Latch", "No Change"]),
            Control::Radios("Coalesce Trim Automation", &["After Every Pass", "On Exiting Trim Mode", "Manually"]),
            Control::Value("Steep Breakpoint Smoothing Time", "0 ms"),
            Control::Value("Automation Match Time", "250 ms"),
            Control::Value("Automation Glide Time", "1000 ms"),
        ],
    },
    Section {
        title: "Delay Compensation",
        controls: &[Control::Choice("Time Mode", "Samples"), Control::Check("Compensate Side Chains"), Control::Check("Compensate Hardware Inputs")],
    },
    Section {
        title: "Routing Coefficients",
        controls: &[
            Control::Choice("New Session Fold Down", "Modern"),
            Control::Choice("New Session 5.x to 7.x/9.x", "Direct to Rear Surrounds"),
            Control::Choice("New Session 7.x/9.x to 5.x", "Downmix to Surrounds"),
            Control::Value("New Session Surround to Stereo", "−3.0 dB"),
            Control::Check("New Session Includes LFE in Fold Down"),
            Control::Choice("Current Session Fold Down", "Modern"),
            Control::Choice("Current Session 5.x to 7.x/9.x", "Direct to Rear Surrounds"),
            Control::Choice("Current Session 7.x/9.x to 5.x", "Downmix to Surrounds"),
            Control::Value("Current Session Surround to Stereo", "−3.0 dB"),
            Control::Check("Current Session Includes LFE in Fold Down"),
        ],
    },
];

const METER_TYPES: &[&str] = &[
    "Sample Peak",
    "Classic",
    "Linear",
    "Linear Extended",
    "RMS",
    "VU",
    "Digital VU",
    "PPM Digital",
    "PPM BBC",
    "PPM Nordic",
    "PPM EBU",
    "PPM DIN",
    "K-12",
    "K-14",
    "K-20",
    "Live Peak",
    "Live RMS",
];

const METERING: &[Section] = &[
    Section {
        title: "Track and Master Meter Types",
        controls: &[
            Control::Check("Track and Master Meter Types Linked"),
            Control::ChoiceOptions("Track Meters", "Digital VU", METER_TYPES),
            Control::ChoiceOptions("Master Meters", "Linear", METER_TYPES),
        ],
    },
    Section {
        title: "Advanced Meter Type Settings",
        controls: &[
            Control::Choice("Meter Type", "Digital VU"),
            Control::Value("Decay", "100 dB in 1.00 s"),
            Control::Value("0 dB Reference", "0 dBFS"),
            Control::Value("Integration Time", "— ms"),
            Control::Value("Color Break High", "−6 dB"),
            Control::Value("Color Break Low", "−20 dB"),
            Control::Button("Reset Advanced Meter Settings"),
        ],
    },
    Section {
        title: "Peak / Clip",
        controls: &[
            Control::Radios("Peak Hold", &["3 Seconds", "Infinite", "None"]),
            Control::Radios("Clip Indication", &["3 Seconds", "Infinite", "None"]),
            Control::Value("Calibration Reference Level", "−18 dB"),
        ],
    },
    Section {
        title: "Display",
        controls: &[
            Control::Check("Show Send Assignment Level Meter"),
            Control::Check("Show Insert Assignment Gain Reduction Meter"),
            Control::Check("Show Track Gain Reduction Meter"),
            Control::Radios(
                "Gain Reduction Meter Type",
                &["Compressor/Limiter Only", "Expander/Gate Only", "Priority Compressor/Limiter", "Priority Expander/Gate", "All — Summed"],
            ),
        ],
    },
];

const PROCESSING: &[Section] = &[
    Section {
        title: "Offline Processing",
        controls: &[Control::Radios("Default Handle Length", &["Whole File", "Length"]), Control::Value("Handle Length", "2.00 seconds")],
    },
    Section {
        title: "Time Compression / Expansion",
        controls: &[Control::Choice("Processor", "Time Stretch"), Control::Choice("Default Settings", "Factory Default")],
    },
    Section {
        title: "Import",
        controls: &[
            Control::Check("Convert Imported WAV Files to Broadcast Wave"),
            Control::Check("Automatically Copy Files on Import"),
            Control::Check("Convert Copied Files to Session Format"),
            Control::Check("Do Not Convert Sample Rate on Import"),
            Control::Check("Import Sliced Loops as Clip Groups"),
            Control::Check("Automatically Create Fades"),
            Control::Radios("Desktop Drag-and-Drop Conforms to Session Tempo", &["No Files", "Tagged Loop Files Only", "All Files"]),
            Control::Choice("Sample Rate Conversion Quality", "Highest"),
        ],
    },
    Section {
        title: "Elastic Audio",
        controls: &[
            Control::Choice("Default Plugin", "Polyphonic"),
            Control::Value("Default Input Gain", "0.0 dB"),
            Control::Check("Enable Elastic Audio on New Tracks"),
        ],
    },
    Section { title: "Commit", controls: &[Control::Radios("Rendered File Bit Depth", &["Always Use 32-bit", "Follow Session Settings"])] },
    Section {
        title: "DSP Management",
        controls: &[Control::Check("Open Unresourced DSP Plugins as Native"), Control::Check("Enable Analog Console Processing in New Sessions")],
    },
    Section { title: "ARA", controls: &[Control::Check("Automatic Analysis on Tick-Based Tracks")] },
    Section {
        title: "Miscellaneous",
        controls: &[
            Control::Choice("Parallel Task Optimization", "High"),
            Control::Check("Display Waveforms in Low Resolution While Loading"),
            Control::Check("Noise Burst Peak Protection"),
        ],
    },
];

const MIDI: &[Section] = &[
    Section {
        title: "Basics",
        controls: &[
            Control::Check("Remove Range Selection after Opening a MIDI or Score Editor"),
            Control::Check("Use MIDI to Tap Tempo"),
            Control::Check("Display Events as Modified by Real-Time Properties"),
            Control::Check("Use F11 for Wait for Note"),
            Control::Check("Automatically Create Click Track in New Sessions"),
            Control::Check("MIDI Input Monitoring Follows Selected Track"),
            Control::Value("Pencil Resolution for Controller Data", "30 ms"),
            Control::Value("Global MIDI Playback Offset", "0 samples"),
            Control::Choice("Double-Clicking a MIDI Clip Opens", "Docked MIDI Editor"),
            Control::Choice("MIDI Merge Release Mode", "Latch Until Next Event"),
        ],
    },
    Section { title: "Note Display", controls: &[Control::Radios("Middle C", &["C3", "C4", "MIDI Note 60"])] },
    Section {
        title: "Delay Compensation for External Devices",
        controls: &[Control::Check("MIDI Beat Clock"), Control::Check("MIDI Timecode"), Control::Check("MIDI Notes and Controllers")],
    },
    Section { title: "MIDI / Score Editor Display", controls: &[Control::Value("Additional Empty Bars in the Score Editor", "8")] },
];

const COLLABORATION: &[Section] = &[
    Section {
        title: "Track Collaboration",
        controls: &[
            Control::Check("New Tracks Are Shared"),
            Control::Check("First Invite Shares All Tracks"),
            Control::Check("Joining a Project Downloads All Shared Tracks"),
            Control::Check("Enable Track Notes Dialog"),
            Control::Check("Automatically Download New Shared Tracks"),
        ],
    },
    Section {
        title: "Cloud Storage Services",
        controls: &[
            Control::Check("Prevent Others from Overwriting an Open Session"),
            Control::Choice("Lock File Extension", ".lock"),
            Control::Check("Keep Unused Folders on Session Close"),
        ],
    },
];

const SYNCHRONIZATION: &[Section] = &[
    Section {
        title: "Machine Control",
        controls: &[
            Control::Check("Machine Chases Memory Location"),
            Control::Check("Machine Follows Edit Insertion and Scrub"),
            Control::Choice("Controlled Device Type", "Non-Linear Device"),
            Control::Check("Machine Cues Intelligently"),
            Control::Check("Stop at Shuttle Speed Zero"),
            Control::Check("Non-Linear Transport Error Suppression"),
        ],
    },
    Section {
        title: "Remote Mode",
        controls: &[
            Control::Check("Ignore Track Arming"),
            Control::Check("Set Servo Lock at Play"),
            Control::Check("Allow External Track-Arm Commands in Local Mode"),
            Control::Check("Allow External Transport Commands in Local Mode"),
            Control::Value("Punch In Frame Offset", "0 frames"),
            Control::Value("Punch Out Frame Offset", "0 frames"),
            Control::Value("Delay after Play Command", "0 frames"),
        ],
    },
    Section {
        title: "Synchronization",
        controls: &[
            Control::Value("Minimum Sync Delay", "30 frames"),
            Control::Value("Delay before Locking to Longitudinal Timecode", "0 frames"),
            Control::Value("Delay before Locking to Serial Timecode", "0 frames"),
        ],
    },
    Section {
        title: "Linked Systems",
        controls: &[
            Control::Check("Transmit Solos"),
            Control::Check("Receive Solos"),
            Control::Check("Solo Independent of Linked State"),
            Control::Check("Audio Engine Errors Stop All Linked Systems"),
            Control::Check("Transmit Play Selections"),
            Control::Check("Receive Play Selections"),
        ],
    },
];

enum Action {
    Apply,
    Cancel,
}

/// Draws the modal Preferences window and applies or discards its staged values.
pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_preferences;
    if !open {
        discard_drafts(app);
        return;
    }

    let mut draft = app.preferences.draft.clone().unwrap_or_else(|| PreferencesDraft::from_live(app));
    draft.sync_unedited_from_live(app);
    let draft_before_ui = draft.clone();
    let mut button_actions: Vec<PrefButtonAction> = Vec::new();
    let mut search = std::mem::take(&mut app.preferences.search);
    let agents_shown = agents_page_shown(app);
    let mut page = app.ui.preferences_page;
    // A saved AI Agents page while the window doesn't list it shows the first page.
    if page == PreferencesPage::Agents && !agents_shown {
        page = PreferencesPage::Display;
    }
    let mut action = None;
    select_page_from_keyboard(ctx, &mut page);
    // A single-line text edit releases focus on Enter in the frame that receives the key. Capture
    // ownership before drawing so Enter in Search cannot also apply and close the window.
    let typing = crate::framework::widget_has_keyboard(ctx);
    // egui closes a ComboBox before this window observes Escape, so preserve the previous frame's
    // popup state to keep the same key from also canceling the complete Preferences window.
    let popup_was_open = app.preferences.popup_open;

    // A transparent middle-layer area makes this a modal window without borrowing the app while
    // the window body is drawn. The Preferences window itself is on the foreground layer.
    let screen = ctx.content_rect();
    let window_height = preferences_window_height(screen.height());
    let body_height = (PREFERENCES_BODY_HEIGHT - (PREFERENCES_WINDOW_HEIGHT - window_height)).max(160.0);
    egui::Area::new(egui::Id::unique("preferences_modal_blocker")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
        ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
    });

    let mut window = egui::Window::new(crate::localization::text("SoundCraft Preferences"))
        .id(egui::Id::unique("preferences_window"))
        .open(&mut open)
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .fixed_size(vec2(PREFERENCES_WINDOW_WIDTH, window_height));
    if let Some([x, y]) = app.ui.preferences_window_pos {
        window = window.default_pos(egui::pos2(x, y));
    }

    let shown = window.show(ctx, |ui| {
        ui.horizontal(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::hover());
            crate::icons::draw(ui.painter(), icon_rect.shrink(1.0), "zoom", Tokens::current().text_dim);
            let search_label = ui.label(crate::localization::text("Search"));
            let edit = egui::TextEdit::singleline(&mut search)
                .id(egui::Id::unique("preferences_search"))
                .hint_text(crate::localization::text("Type to search preferences"))
                .desired_width(f32::INFINITY);
            ui.add(edit).labelled_by(search_label.id);
            if !search.is_empty() && ui.small_button(crate::localization::text("Clear")).clicked() {
                search.clear();
            }
        });
        ui.add_space(4.0);
        tabs(ui, &mut page, &search, agents_shown);
        ui.separator();

        // Reserve the same body height on every page. Only screens shorter than the normal window
        // get an emergency scroll area, keeping the footer reachable without changing tall-screen
        // layout or making the window resizable.
        let body_top = ui.cursor().top();
        if page == PreferencesPage::Agents {
            // The shared page has no scroller of its own: keep the footer reachable on short screens.
            egui::ScrollArea::vertical()
                .id_salt("preferences_agents_body")
                .max_height(body_height)
                .min_scrolled_height(body_height)
                .auto_shrink([false, false])
                .show(ui, |ui| agents_page(app, ui));
        } else if window_height < PREFERENCES_WINDOW_HEIGHT || page == PreferencesPage::Operation {
            egui::ScrollArea::vertical()
                .id_salt("preferences_body")
                .max_height(body_height)
                .min_scrolled_height(body_height)
                .auto_shrink([false, false])
                .show(ui, |ui| page_body(app, ui, page, &search, &mut draft, &mut button_actions));
        } else {
            page_body(app, ui, page, &search, &mut draft, &mut button_actions);
        }
        let used_height = ui.cursor().top() - body_top;
        ui.add_space((body_height - used_height).max(0.0));

        ui.separator();
        ui.horizontal(|ui| {
            ui.add_space(ui.available_width() - 176.0);
            if ui.add_sized([80.0, 24.0], egui::Button::new(crate::localization::text("Cancel"))).clicked() {
                action = Some(Action::Cancel);
            }
            if ui.add_sized([80.0, 24.0], egui::Button::new(crate::localization::text("OK")).fill(Tokens::current().accent_dark)).clicked() {
                action = Some(Action::Apply);
            }
        });
    });
    if let Some(shown) = shown {
        let rect = shown.response.rect;
        if rect.min.x.is_finite() && rect.min.y.is_finite() {
            app.ui.preferences_window_pos = Some([rect.min.x, rect.min.y]);
        }
    }
    for act in button_actions {
        match act {
            PrefButtonAction::ResetWarnings => {
                draft.values.0.retain(|k, _| !k.contains("dont_show_again"));
                app.ui.status = crate::localization::text("Reset all “Don’t Show This Again” prompts.").to_owned();
            }
            PrefButtonAction::PickLocation(key) => {
                if let Some(pick) = &app.services.pick_folder {
                    let cur = draft.values.get_str(&key, "");
                    if let Some(dir) = pick(std::path::Path::new(cur)) {
                        let s = dir.to_string_lossy().into_owned();
                        draft.values.set_str(&key, &s);
                        app.ui.status = crate::localized_format!("Location set to {path}", path = s);
                    }
                } else {
                    app.ui.status = crate::localization::text("Folder picker is not available in this host.").to_owned();
                }
            }
            PrefButtonAction::SaveLogs => {
                let target = std::env::temp_dir().join("soundcraft-diagnostics.log");
                let summary = format!(
                    "SoundCraft {}\nSession: {}\nAudio system: {:?}\nPreferences count: {}\n",
                    crate::build_version(),
                    app.engine.session().name,
                    app.ui.audio.system,
                    draft.values.0.len()
                );
                match std::fs::write(&target, summary) {
                    Ok(()) => app.ui.status = crate::localized_format!("Saved logs to {path}", path = target.display()),
                    Err(e) => app.ui.status = crate::localized_format!("Could not save logs: {e}", e = e),
                }
            }
            PrefButtonAction::ResetLogging => {
                let key = pref_key(PreferencesPage::Operation, "Logging", "Advanced Video Logging");
                draft.values.set_bool(&key, false);
                app.ui.status = crate::localization::text("Logging settings reset.").to_owned();
            }
        }
    }
    draft.remember_user_edits(&draft_before_ui);
    app.preferences.popup_open = ctx.any_popup_open();

    if crate::framework::escape_pressed(ctx) && !popup_was_open {
        action = Some(Action::Cancel);
    } else if action.is_none() && ctx.input(|i| i.key_pressed(Key::Enter)) && !typing {
        action = Some(Action::Apply);
    }

    if !open && action.is_none() {
        action = Some(Action::Cancel);
    }
    match action {
        #[cfg(any(unix, windows))]
        Some(Action::Apply) if !crate::media_catalog::apply_draft(app) => {
            open = true;
            app.preferences.draft = Some(draft);
            app.preferences.search = search;
        }
        Some(Action::Apply) => {
            let _ = app.run("ui.theme", json!({"mode": draft.theme.id()}));
            let _ = app.run("ui.reduce_visual_effects", json!({"mode": draft.reduce_visual_effects.id()}));
            let _ = app.run("ui.undo_levels", json!({"levels": draft.undo_levels}));
            let _ = app.run("ui.sends_default", json!({"level": draft.sends_default.id()}));
            let _ = app.run("ui.language", json!({"language": draft.language.id()}));
            let changed_keys: Vec<(String, String)> = draft
                .values
                .0
                .iter()
                .filter(|(k, v)| app.ui.prefs_values.get_opt(k) != Some(v.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            app.ui.prefs_values = draft.values;
            for (k, v) in changed_keys {
                sync_live_preference(app, &k, &v);
            }
            open = false;
            discard_drafts(app);
        }
        Some(Action::Cancel) => {
            open = false;
            discard_drafts(app);
        }
        None => {
            app.preferences.draft = Some(draft);
            app.preferences.search = search;
        }
    }
    app.ui.preferences_page = page;
    app.ui.show_preferences = open;
}

/// Drops what was edited and not applied.
pub(crate) fn discard_drafts(app: &mut SoundApp) {
    app.preferences.discard_draft();
    #[cfg(any(unix, windows))]
    app.media.discard_draft();
}

/// Caps the normal fixed window height so its frame and footer remain inside short screens.
fn preferences_window_height(screen_height: f32) -> f32 {
    (screen_height - PREFERENCES_SCREEN_MARGIN).clamp(PREFERENCES_MIN_HEIGHT, PREFERENCES_WINDOW_HEIGHT)
}

/// Whether Preferences lists the AI Agents page: this window takes agents. With the suite's
/// `AI-MCP` flag the page names the launcher's switch; without it, it has *Let AI agents use this window* (the
/// consent), Allow Agent Control and the Control Port.
#[cfg(not(target_arch = "wasm32"))]
fn agents_page_shown(app: &SoundApp) -> bool {
    app.agents().is_some()
}

#[cfg(target_arch = "wasm32")]
fn agents_page_shown(_: &SoundApp) -> bool {
    false
}

/// The AI Agents page over the saved agent settings. A change runs `ui.agent_settings`, which saves
/// it where `soundcraft-cli mcp` reads it, at once: OK and Cancel don't apply to it, and the page
/// says so.
#[cfg(not(target_arch = "wasm32"))]
fn agents_page(app: &mut SoundApp, ui: &mut egui::Ui) {
    use craft_automation::agents::AgentSettings;
    use craft_automation::ui::agents::AgentsPage;
    use craft_ui::patterns::preferences::SettingsDraft;
    const KEY: &str = "agents";
    let Some(agents) = app.agents() else { return };
    let (settings, status, mcp_flag) = (agents.settings().clone(), agents.status().clone(), agents.mcp_flag());
    let connect_agents = agents.connect_agents();
    ui.label(
        RichText::new(crate::localization::text("These settings are saved as you change them; Cancel doesn't undo them."))
            .color(Tokens::current().text_dim),
    );
    ui.add_space(4.0);
    if !mcp_flag {
        // SoundCraft's own consent (`connectAgents`, off by default): without the `AI-MCP` flag it
        // lets agents into this window, on the Control Port below (0 picks a free one).
        let mut on = connect_agents;
        if ui.checkbox(&mut on, crate::localization::text("Let AI agents use this window")).changed()
            && let Err(e) = app.run(crate::agents::SETTINGS_COMMAND, json!({"connectAgents": on}))
        {
            app.ui.status = e;
            return;
        }
        ui.add_space(4.0);
    }
    let mut draft = SettingsDraft::default();
    if draft.replace(&json!({ KEY: &settings })).is_err() {
        return;
    }
    let out = AgentsPage::new(KEY, &mut draft, &status).mcp_flag(mcp_flag).show(ui);
    // The shared page says where the link stands only with the flag; without it, a link that can't
    // serve (a Control Port another program holds, a token file that can't be written) is named
    // here, in the shared page's words, rather than leaving agents refused without a word.
    if !mcp_flag
        && !status.launch_flags
        && let Some(problem) = status.problem.as_ref().filter(|p| !matches!(p, craft_automation::agents::LinkProblem::NotAllowed))
    {
        let words = craft_ui::runtime::env::Env::of(ui).words::<craft_automation::ui::agents::AgentsWords>();
        ui.label(RichText::new(words.problem(problem, "SoundCraft")).color(Tokens::current().text));
    }
    if out.browsing.is_some() {
        // SoundCraft gives the shared page no file service: say so rather than do nothing.
        app.ui.status = crate::localization::text("Browse… isn't available on this page yet: type the folder's path.").to_owned();
    }
    if !out.changed {
        return;
    }
    let Some(next) = draft.get::<AgentSettings>(KEY).filter(|next| *next != settings) else { return };
    let params = json!({
        "allowAgentControl": next.allow_agent_control,
        "controlPort": next.control_port,
        "readRoot": next.read_root,
        "writeRoot": next.write_root,
        "whenAppClosed": next.when_app_closed,
    });
    if let Err(e) = app.run(crate::agents::SETTINGS_COMMAND, params) {
        app.ui.status = e;
    }
}

#[cfg(target_arch = "wasm32")]
fn agents_page(_: &mut SoundApp, _: &mut egui::Ui) {}

/// Draws the fixed-order page tabs and highlights pages containing a search match; the AI Agents
/// page follows them when `agents` is set.
fn tabs(ui: &mut egui::Ui, page: &mut PreferencesPage, search: &str, agents: bool) {
    let t = Tokens::current();
    egui::ScrollArea::horizontal().id_salt("preferences_tabs").show(ui, |ui| {
        ui.horizontal(|ui| {
            for candidate in PreferencesPage::ALL.into_iter().chain(agents.then_some(PreferencesPage::Agents)) {
                let hit = page_matches(candidate, search);
                let text = if !search.is_empty() && hit {
                    RichText::new(crate::localization::text(candidate.label())).color(t.meter_yellow)
                } else {
                    RichText::new(crate::localization::text(candidate.label()))
                };
                if ui.selectable_label(*page == candidate, text).clicked() {
                    *page = candidate;
                }
            }
        });
    });
}

/// Draws one page using its standard two-column section layout.
fn page_body(
    app: &mut SoundApp,
    ui: &mut egui::Ui,
    page: PreferencesPage,
    search: &str,
    draft: &mut PreferencesDraft,
    actions: &mut Vec<PrefButtonAction>,
) {
    #[cfg(not(any(unix, windows)))]
    let _ = app;
    if page == PreferencesPage::Mixing {
        mixing_page_body(ui, search, draft, actions);
        return;
    }

    let sections = page.sections();
    ui.columns(2, |columns| {
        for (index, section) in sections.iter().enumerate() {
            let column = index % 2;
            section_ui(&mut columns[column], page, *section, search, draft, actions);
            columns[column].add_space(6.0);
        }
        #[cfg(any(unix, windows))]
        if page == PreferencesPage::Display {
            let section = Section { title: "High-DPI & UI Scale", controls: &[] };
            let shorter = usize::from(columns[1].cursor().top() < columns[0].cursor().top());
            section_frame(&mut columns[shorter], section, search, |ui| display_scale_ui(app, ui));
        }
        #[cfg(any(unix, windows))]
        if page == PreferencesPage::Operation {
            let section = Section { title: "Media Catalog", controls: &[] };
            // At the end of the shorter column.
            let shorter = usize::from(columns[1].cursor().top() < columns[0].cursor().top());
            section_frame(&mut columns[shorter], section, search, |ui| crate::media_catalog::preferences(app, ui));
        }
        #[cfg(any(unix, windows))]
        if page == PreferencesPage::Processing {
            let section = Section { title: "VST3 Plugin Folders", controls: &[] };
            let shorter = usize::from(columns[1].cursor().top() < columns[0].cursor().top());
            section_frame(&mut columns[shorter], section, search, |ui| vst3_folders_ui(app, ui));
        }
        #[cfg(any(unix, windows))]
        if page == PreferencesPage::Midi {
            let section = Section { title: "Control Surface (Behringer X-Touch One / MCU)", controls: &[] };
            let shorter = usize::from(columns[1].cursor().top() < columns[0].cursor().top());
            section_frame(&mut columns[shorter], section, search, |ui| crate::control_surface::preferences(app, ui));

            let midi_dev_section = Section { title: "MIDI Input & Output Devices", controls: &[] };
            let shorter = usize::from(columns[1].cursor().top() < columns[0].cursor().top());
            section_frame(&mut columns[shorter], midi_dev_section, search, |ui| {
                crate::panels::windows::midi_inputs(app, ui);
                ui.add_space(6.0);
                ui.separator();
                ui.horizontal(|ui| {
                    let lbl = ui.label(crate::localization::text("External MIDI Output:"));
                    let cur = app.ui.audio.midi_out_port.as_deref().unwrap_or("None");
                    let combo = egui::ComboBox::from_id_salt("pref-midi-out").selected_text(cur).show_ui(ui, |ui| {
                        if ui.selectable_label(app.ui.audio.midi_out_port.is_none(), "None").clicked() {
                            let mut cfg = app.ui.audio.clone();
                            cfg.midi_out_port = None;
                            let _ = app.apply_audio_config(cfg);
                        }
                        for port in soundcraft_playback::midi_out::MidiOutHub::list_ports() {
                            let sel = app.ui.audio.midi_out_port.as_deref() == Some(port.as_str());
                            if ui.selectable_label(sel, &port).clicked() {
                                let mut cfg = app.ui.audio.clone();
                                cfg.midi_out_port = Some(port);
                                let _ = app.apply_audio_config(cfg);
                            }
                        }
                    });
                    combo.response.labelled_by(lbl.id);
                });
                let mut clock = app.ui.audio.midi_clock_out;
                if crate::widgets::checkbox(ui, &mut clock, crate::localization::text("Send MIDI Clock (24 PPQN)")).changed() {
                    let mut cfg = app.ui.audio.clone();
                    cfg.midi_clock_out = clock;
                    let _ = app.apply_audio_config(cfg);
                }
            });
        }
    });
}

#[cfg(any(unix, windows))]
fn display_scale_ui(app: &mut SoundApp, ui: &mut egui::Ui) {
    let t = Tokens::current();
    ui.label(
        RichText::new(crate::localization::text("Scale interface crisp vector graphics for 2K, 4K and 8K displays (saved across sessions)."))
            .small()
            .color(t.text_dim),
    );
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        for pct in [75u32, 100, 125, 150, 175, 200] {
            let factor = pct as f32 / 100.0;
            let selected = (app.extra.ui_scale - factor).abs() < 0.03;
            if ui.selectable_label(selected, format!("{pct}%")).clicked() {
                app.extra.ui_scale = factor;
                app.ui.ui_scale = factor;
                ui.ctx().set_zoom_factor(factor);
            }
        }
    });
}

#[cfg(any(unix, windows))]
fn vst3_folders_ui(app: &mut SoundApp, ui: &mut egui::Ui) {
    let t = Tokens::current();
    ui.label(
        RichText::new(crate::localization::text(
            "Add custom folders containing .vst3 plugins (SoundCraft hosts VST3 and CLAP plugins; VST2 is not supported).",
        ))
        .small()
        .color(t.text_dim),
    );
    ui.add_space(4.0);
    let mut remove_idx = None;
    for (i, path) in app.ui.vst3_paths.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(path).small());
            if ui.small_button(crate::localization::text("Remove")).clicked() {
                remove_idx = Some(i);
            }
        });
    }
    if let Some(i) = remove_idx {
        app.ui.vst3_paths.remove(i);
        soundcraft_vst3_host::set_extra_search_dirs(app.ui.vst3_paths.iter().map(std::path::PathBuf::from).collect());
        let _ = soundcraft_vst3_host::rescan_in_background();
    }
    if app.ui.vst3_paths.is_empty() {
        ui.label(RichText::new(crate::localization::text("No custom VST3 folders added.")).small().color(t.text_dim));
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if let Some(pick) = &app.services.pick_folder
            && ui.button(crate::localization::text("Add VST3 Folder…")).clicked()
            && let Some(dir) = pick(std::path::Path::new(""))
        {
            let s = dir.to_string_lossy().into_owned();
            if !app.ui.vst3_paths.iter().any(|p| p.eq_ignore_ascii_case(&s)) {
                app.ui.vst3_paths.push(s);
                soundcraft_vst3_host::set_extra_search_dirs(app.ui.vst3_paths.iter().map(std::path::PathBuf::from).collect());
                let _ = soundcraft_vst3_host::rescan_in_background();
            }
        }
        if ui.button(crate::localization::text("Rescan VST3 Plugins")).clicked() {
            soundcraft_vst3_host::set_extra_search_dirs(app.ui.vst3_paths.iter().map(std::path::PathBuf::from).collect());
            let _ = soundcraft_vst3_host::rescan_in_background();
        }
        if ui.button(crate::localization::text("Open Plugin Portal (SWTDR34MZ)...")).clicked() {
            app.studio_tools.show_utilities = true;
            app.studio_tools.active_tab = crate::studio_tools::UtilityTab::PluginPortal;
        }
    });
    ui.add_space(4.0);
    match soundcraft_vst3_host::scan_in_background() {
        soundcraft_vst3_host::ScanState::Ready(list) => {
            ui.label(RichText::new(format!("{} VST3 plugins found", list.len())).small().color(t.text_dim));
        }
        soundcraft_vst3_host::ScanState::Scanning { done, total } => {
            let status = if total == 0 { "Scanning VST3 plugins…".to_string() } else { format!("Scanning VST3 plugins… {done} / {total}") };
            ui.label(RichText::new(status).small().color(t.meter_yellow));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
    ui.add_space(4.0);
    ui.collapsing(crate::localization::text("Default VST3 Locations"), |ui| {
        for p in soundcraft_vst3_host::scan::default_search_paths() {
            ui.label(RichText::new(p.display().to_string()).small().color(t.text_dim));
        }
    });
}

/// Draws the Mixing page whose larger sections use explicit column splits.
fn mixing_page_body(ui: &mut egui::Ui, search: &str, draft: &mut PreferencesDraft, actions: &mut Vec<PrefButtonAction>) {
    ui.columns(2, |columns| {
        section_ui(&mut columns[0], PreferencesPage::Mixing, MIXING[0], search, draft, actions);
        section_ui(&mut columns[1], PreferencesPage::Mixing, MIXING[1], search, draft, actions);
    });
    ui.add_space(6.0);
    section_ui_columns(ui, PreferencesPage::Mixing, MIXING[2], 11, search, draft, actions);
    ui.add_space(6.0);
    section_ui_columns(ui, PreferencesPage::Mixing, MIXING[3], 1, search, draft, actions);
    ui.add_space(6.0);
    section_ui_columns(ui, PreferencesPage::Mixing, MIXING[4], 5, search, draft, actions);
}

/// Draws every control in one section inside its shared frame.
fn section_ui(
    ui: &mut egui::Ui,
    page: PreferencesPage,
    section: Section,
    search: &str,
    draft: &mut PreferencesDraft,
    actions: &mut Vec<PrefButtonAction>,
) {
    section_frame(ui, section, search, |ui| {
        for (index, control) in section.controls.iter().copied().enumerate() {
            control_ui(ui, (page, section.title, index), control, search, draft, actions);
        }
    });
}

/// Draws a section's title and border, including search-match highlighting.
fn section_frame(ui: &mut egui::Ui, section: Section, search: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let t = Tokens::current();
    let section_hit = text_matches(&bilingual(section.title), search);
    let stroke = if !search.is_empty() && section_hit { Stroke::new(1.5, t.meter_yellow) } else { Stroke::new(1.0, t.border) };
    egui::Frame::new().fill(t.panel_bg2).stroke(stroke).corner_radius(3.0).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
        ui.set_min_width((ui.available_width() - 12.0).max(280.0));
        egui::Frame::new().fill(t.toolbar_group).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
            let title = if !search.is_empty() && section_hit {
                RichText::new(crate::localization::text(section.title)).strong().color(t.meter_yellow)
            } else {
                RichText::new(crate::localization::text(section.title)).strong()
            };
            ui.label(title);
        });
        ui.add_space(3.0);
        add_contents(ui);
    });
}

/// Draws one long section in two columns at a stable catalog index.
fn section_ui_columns(
    ui: &mut egui::Ui,
    page: PreferencesPage,
    section: Section,
    split_at: usize,
    search: &str,
    draft: &mut PreferencesDraft,
    actions: &mut Vec<PrefButtonAction>,
) {
    section_frame(ui, section, search, |ui| {
        let split_at = split_at.min(section.controls.len());
        ui.columns(2, |columns| {
            for (index, control) in section.controls[..split_at].iter().copied().enumerate() {
                control_ui(&mut columns[0], (page, section.title, index), control, search, draft, actions);
            }
            for (offset, control) in section.controls[split_at..].iter().copied().enumerate() {
                control_ui(&mut columns[1], (page, section.title, split_at + offset), control, search, draft, actions);
            }
        });
    });
}

/// Draws a live preference control bound to `draft`.
fn control_ui(
    ui: &mut egui::Ui,
    slot: (PreferencesPage, &str, usize),
    control: Control,
    search: &str,
    draft: &mut PreferencesDraft,
    actions: &mut Vec<PrefButtonAction>,
) {
    let (page, section, index) = slot;
    let t = Tokens::current();
    let hit = text_matches(&control.search_text(), search);
    let label = |text: &'static str| {
        let text = crate::localization::text(text);
        if !search.is_empty() && hit { RichText::new(text).color(t.meter_yellow) } else { RichText::new(text) }
    };
    let id = ("preference", page, section, index);
    match control {
        Control::Theme => {
            egui::ComboBox::new(id, label("UI Theme")).selected_text(crate::localization::text(draft.theme.label())).show_ui(ui, |ui| {
                for mode in ThemeMode::ALL {
                    ui.selectable_value(&mut draft.theme, mode, crate::localization::text(mode.label()));
                }
            });
        }
        Control::ReduceVisualEffects => {
            egui::ComboBox::new(id, label("Reduce Visual Effects"))
                .selected_text(crate::localization::text(draft.reduce_visual_effects.label()))
                .show_ui(ui, |ui| {
                    for mode in ReduceVisualEffects::ALL {
                        ui.selectable_value(&mut draft.reduce_visual_effects, mode, crate::localization::text(mode.label()));
                    }
                });
        }
        Control::UndoLevels => {
            ui.horizontal(|ui| {
                ui.label(label("Levels of Undo"));
                ui.add(egui::DragValue::new(&mut draft.undo_levels).range(1..=64));
            });
        }
        Control::SendsDefault => {
            egui::ComboBox::new(id, label("Sends Default to")).selected_text(crate::localization::text(draft.sends_default.label())).show_ui(
                ui,
                |ui| {
                    for level in SendsDefault::ALL {
                        ui.selectable_value(&mut draft.sends_default, level, crate::localization::text(level.label()));
                    }
                },
            );
        }
        Control::Check(text) => {
            let key = pref_key(page, section, text);
            let mut value = draft.values.get_bool(&key, false);
            if ui.checkbox(&mut value, label(text)).changed() {
                draft.values.set_bool(&key, value);
            }
        }
        Control::Choice("Language", _) => {
            egui::ComboBox::new(id, label("Language")).selected_text(crate::localization::text(draft.language.native_name())).show_ui(ui, |ui| {
                for lang in crate::localization::Language::ALL {
                    ui.selectable_value(&mut draft.language, lang, crate::localization::text(lang.native_name()));
                }
            });
        }
        Control::Choice(text, default) => {
            let key = pref_key(page, section, text);
            let options = choice_options(text);
            let fallback = [default];
            let options = if options.is_empty() { &fallback[..] } else { options };
            let mut current = draft.values.get_str(&key, default).to_string();
            egui::ComboBox::new(id, label(text)).selected_text(crate::localization::text(&current)).show_ui(ui, |ui| {
                for &opt in options {
                    ui.selectable_value(&mut current, opt.to_string(), crate::localization::text(opt));
                }
            });
            if current != draft.values.get_str(&key, default) {
                draft.values.set_str(&key, &current);
            }
        }
        Control::ChoiceOptions(text, default, options) => {
            let key = pref_key(page, section, text);
            let mut current = draft.values.get_str(&key, default).to_string();
            egui::ComboBox::new(id, label(text)).selected_text(crate::localization::text(&current)).show_ui(ui, |ui| {
                for &opt in options {
                    ui.selectable_value(&mut current, opt.to_string(), crate::localization::text(opt));
                }
            });
            if current != draft.values.get_str(&key, default) {
                draft.values.set_str(&key, &current);
            }
        }
        Control::Value(text, default) => {
            let key = pref_key(page, section, text);
            let initial = draft.values.get_opt(&key).map_or_else(|| crate::localization::text(default).to_string(), str::to_string);
            let mut shown = initial.clone();
            ui.horizontal(|ui| {
                let caption = ui.label(label(text));
                ui.add(egui::TextEdit::singleline(&mut shown).desired_width(96.0)).labelled_by(caption.id);
            });
            if shown != initial {
                draft.values.set_str(&key, &shown);
            }
        }
        Control::Button(text) => {
            let key = pref_key(page, section, text);
            let is_fade = matches!(text, "Default Fade In" | "Default Fade Out" | "Default Crossfade" | "Default Sliced-Loop Fade");
            let is_loc = matches!(
                text,
                "Change Documentation and Settings Location" | "Change Project Media Cache Location" | "Change Sound Libraries Location"
            );
            let button_text = if is_fade {
                let shape = draft.values.get_str(&key, "Equal Power");
                format!("{}: {}", crate::localization::text(text), crate::localization::text(shape))
            } else {
                crate::localization::text(text).to_string()
            };
            let mut resp =
                ui.button(if !search.is_empty() && hit { RichText::new(button_text).color(t.meter_yellow) } else { RichText::new(button_text) });
            if is_loc {
                let loc = draft.values.get_str(&key, "Default");
                resp = resp.on_hover_text(loc);
            }
            if resp.clicked() {
                match text {
                    "Reset “Don’t Show This Again” Settings" => actions.push(PrefButtonAction::ResetWarnings),
                    "Change Documentation and Settings Location" | "Change Project Media Cache Location" | "Change Sound Libraries Location" => {
                        actions.push(PrefButtonAction::PickLocation(key))
                    }
                    "Save Logs" => actions.push(PrefButtonAction::SaveLogs),
                    "Reset Logging" => actions.push(PrefButtonAction::ResetLogging),
                    "Default Fade In" | "Default Fade Out" | "Default Crossfade" | "Default Sliced-Loop Fade" => {
                        const SHAPES: [&str; 4] = ["Equal Power", "Equal Gain", "Linear", "S-Curve"];
                        let cur = draft.values.get_str(&key, "Equal Power");
                        let next_idx = SHAPES.iter().position(|&s| s == cur).map_or(0, |i| (i + 1) % SHAPES.len());
                        draft.values.set_str(&key, SHAPES[next_idx]);
                    }
                    "Reset Advanced Meter Settings" => {
                        for (lbl, def) in [
                            ("Meter Type", "Digital VU"),
                            ("Decay", "100 dB in 1.00 s"),
                            ("0 dB Reference", "0 dBFS"),
                            ("Integration Time", "— ms"),
                            ("Color Break High", "−6 dB"),
                            ("Color Break Low", "−20 dB"),
                        ] {
                            draft.values.set_str(&pref_key(PreferencesPage::Metering, "Advanced Meter Type Settings", lbl), def);
                        }
                    }
                    _ => {}
                }
            }
        }
        Control::Radios(text, values) => {
            let key = pref_key(page, section, text);
            let default = values.first().copied().unwrap_or("");
            let current = draft.values.get_str(&key, default);
            let mut selected = values.iter().position(|&v| v == current).unwrap_or(0);
            ui.label(label(text));
            ui.indent(id, |ui| {
                for (value_index, value) in values.iter().enumerate() {
                    if ui.radio_value(&mut selected, value_index, crate::localization::text(value)).clicked()
                        && let Some(&chosen) = values.get(selected)
                    {
                        draft.values.set_str(&key, chosen);
                    }
                }
            });
        }
    }
}

/// Selects a page from the platform's primary-modifier plus number shortcuts.
fn select_page_from_keyboard(ctx: &egui::Context, page: &mut PreferencesPage) {
    let mac = ctx.os() == egui::os::OperatingSystem::Mac;
    let keys = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
    let selected = ctx.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } if page_modifiers(*modifiers, mac) => {
                keys.iter().position(|candidate| candidate == key)
            }
            _ => None,
        })
    });
    if let Some(index) = selected.and_then(|index| PreferencesPage::ALL.get(index).copied()) {
        *page = index;
    }
}

/// Reports whether modifiers represent the platform-specific page shortcut chord.
fn page_modifiers(modifiers: Modifiers, mac: bool) -> bool {
    !modifiers.alt && !modifiers.shift && if mac { modifiers.command && !modifiers.ctrl } else { modifiers.command && modifiers.ctrl }
}

/// Reports whether a page title, section or control matches the search terms.
fn page_matches(page: PreferencesPage, search: &str) -> bool {
    #[cfg(any(unix, windows))]
    if page == PreferencesPage::Display && text_matches("High-DPI UI Scale 4K 8K zoom", search) {
        return true;
    }
    #[cfg(any(unix, windows))]
    if page == PreferencesPage::Operation && crate::media_catalog::matches(search, |label, search| text_matches(&bilingual(label), search)) {
        return true;
    }
    #[cfg(any(unix, windows))]
    if page == PreferencesPage::Processing && text_matches("VST3 Plugin Folders vst3 rescan", search) {
        return true;
    }
    #[cfg(any(unix, windows))]
    if page == PreferencesPage::Midi && text_matches("Behringer X-Touch One MCU Control Surface", search) {
        return true;
    }
    text_matches(&bilingual(page.label()), search)
        || page.sections().iter().any(|section| {
            text_matches(&bilingual(section.title), search)
                || section.controls.iter().copied().any(|control| text_matches(&control.search_text(), search))
        })
}

/// A source string followed by its translation, so a search finds either language.
fn bilingual(source: &str) -> String {
    let translated = crate::localization::text(source);
    if translated == source { source.to_owned() } else { format!("{source} {translated}") }
}

/// Performs a case-insensitive AND match over whitespace-separated search terms.
fn text_matches(text: &str, search: &str) -> bool {
    let search = search.trim();
    if search.is_empty() {
        return false;
    }
    let text = text.to_lowercase();
    search.split_whitespace().all(|term| text.contains(&term.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use soundcraft_engine::Engine;

    /// Whether a preference value is a plain number or unit amount that needs no translation.
    fn is_numeric(value: &str) -> bool {
        value.chars().next().is_none_or(|c| c.is_ascii_digit() || matches!(c, '−' | '-' | '—' | '.' | ' ' | '|'))
    }

    /// AGENTS.md rule 16: a feature PR adds English only, translations are added in
    /// storytold/craft-i18n, and a string without one shows in English. So a preference text the
    /// pt-BR catalog lacks is reported here, not a failure.
    #[test]
    fn preference_texts_without_a_portuguese_translation_are_reported() {
        let (mut total, mut missing) = (0usize, Vec::new());
        let mut check = |text: &str| {
            if is_numeric(text) {
                return;
            }
            total += 1;
            if !crate::localization::has_pt_br_entry(text) {
                missing.push(text.to_owned());
            }
        };
        for page in PreferencesPage::ALL {
            check(page.label());
            for section in page.sections() {
                check(section.title);
                for control in section.controls {
                    check(control.label());
                    match *control {
                        Control::Choice(_, value) | Control::Value(_, value) => check(value),
                        Control::ChoiceOptions(_, value, values) => {
                            check(value);
                            values.iter().for_each(|v| check(v));
                        }
                        Control::Radios(_, values) => values.iter().for_each(|v| check(v)),
                        _ => {}
                    }
                }
            }
        }
        assert!(missing.len() < total, "the pt-BR catalog translates none of the {total} preference texts");
        if !missing.is_empty() {
            eprintln!("pt-BR: {} of {total} preference texts have no entry and show in English: {missing:?}", missing.len());
        }
    }

    #[test]
    fn preference_search_matches_both_languages() {
        let _scope = crate::localization::enter(crate::localization::Language::PortugueseBrazil);
        let control = Control::Check("Auto Backup");
        assert!(text_matches(&control.search_text(), crate::localization::Language::PortugueseBrazil.text("Auto Backup")));
        assert!(text_matches(&control.search_text(), "auto backup"));
        assert!(!text_matches(&control.search_text(), "mixagem"));
    }

    #[test]
    fn sends_default_is_found_by_its_label_and_levels_in_both_languages() {
        let _scope = crate::localization::enter(crate::localization::Language::PortugueseBrazil);
        let text = Control::SendsDefault.search_text();
        assert!(text_matches(&text, "sends default"), "English label");
        assert!(text_matches(&text, crate::localization::Language::PortugueseBrazil.text("Sends Default to")), "pt-BR label");
        assert!(text_matches(&text, "0 dB"), "a level");
        assert!(!text_matches(&text, "mixagem"));
    }

    /// Creates a complete application harness with Preferences already open.
    fn preferences_harness(size: egui::Vec2) -> Harness<'static, SoundApp> {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        app.ui.show_preferences = true;
        Harness::builder().with_context_setup(crate::framework::install_headless).with_size(size).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        )
    }

    /// Search includes page, section, control, choice and value text.
    #[test]
    fn search_matches_pages_sections_labels_and_values() {
        assert!(page_matches(PreferencesPage::Display, "theme"));
        assert!(page_matches(PreferencesPage::Editing, "zoom selection"));
        assert!(page_matches(PreferencesPage::Metering, "K-20"));
        assert!(page_matches(PreferencesPage::Synchronization, "linked systems"));
        assert!(!page_matches(PreferencesPage::Midi, "waveform cache"));
    }

    /// Implemented preferences use commands without becoming document edits.
    #[test]
    fn applying_live_preferences_uses_ui_commands_without_dirtying_the_session() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        assert_eq!(app.ui.theme, ThemeMode::Dark);
        assert!(app.run("ui.theme", json!({"mode": ThemeMode::Light.id()})).is_ok());
        assert!(app.run("ui.reduce_visual_effects", json!({"mode": "playback"})).is_ok());
        assert!(app.run("ui.undo_levels", json!({"levels": 32})).is_ok());
        assert!(app.run("ui.sends_default", json!({"level": "0"})).is_ok());
        assert_eq!(app.ui.theme, ThemeMode::Light);
        assert_eq!(app.ui.reduce_visual_effects, ReduceVisualEffects::Playback);
        assert_eq!((app.ui.undo_levels, app.engine.history_limit), (32, 32));
        assert_eq!(app.ui.sends_default, SendsDefault::Unity);
        assert!(!app.engine.is_dirty());
    }

    /// An unchanged open draft follows newer scripted values instead of restoring stale ones.
    #[test]
    fn unchanged_draft_tracks_live_commands_before_apply() {
        let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
        harness.run_steps(4);
        {
            let app = harness.state_mut();
            assert!(app.run("ui.theme", json!({"mode": ThemeMode::Light.id()})).is_ok());
            assert!(app.run("ui.reduce_visual_effects", json!({"mode": "always"})).is_ok());
            assert!(app.run("ui.undo_levels", json!({"levels": 17})).is_ok());
            assert!(app.run("ui.sends_default", json!({"level": "0"})).is_ok());
        }
        harness.run_steps(2);
        harness.get_by_label("OK").click();
        harness.run_steps(2);

        let app = harness.state();
        assert_eq!(app.ui.theme, ThemeMode::Light);
        assert_eq!(app.ui.reduce_visual_effects, ReduceVisualEffects::Always);
        assert_eq!((app.ui.undo_levels, app.engine.history_limit), (17, 17));
        assert_eq!(app.ui.sends_default, SendsDefault::Unity);
        assert!(!app.ui.show_preferences);
    }

    /// Fields edited in the window win over later live changes while untouched fields follow them.
    #[test]
    fn draft_sync_preserves_only_user_edited_fields() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        let mut draft = PreferencesDraft::from_live(&app);
        let before = draft.clone();
        draft.theme = ThemeMode::Light;
        draft.remember_user_edits(&before);

        app.ui.theme = ThemeMode::System;
        app.ui.reduce_visual_effects = ReduceVisualEffects::Always;
        app.ui.undo_levels = 17;
        app.ui.sends_default = SendsDefault::Unity;
        draft.sync_unedited_from_live(&app);

        assert_eq!(draft.theme, ThemeMode::Light);
        assert_eq!(draft.reduce_visual_effects, ReduceVisualEffects::Always);
        assert_eq!(draft.undo_levels, 17);
        assert_eq!(draft.sends_default, SendsDefault::Unity);
    }

    /// Command inputs reject unknown modes and bound undo depth safely.
    #[test]
    fn live_preferences_reject_or_clamp_hostile_values() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        assert!(app.run("ui.reduce_visual_effects", json!({"mode": "sometimes"})).is_err());
        assert_eq!(app.run("ui.undo_levels", json!({"levels": 10_000})).unwrap()["levels"], 64);
    }

    /// The Setup menu maps to the same scriptable command as every other entry point.
    #[test]
    fn setup_menu_opens_preferences_through_the_catalog_command() {
        let aliases = crate::menus::ui_aliases();
        assert_eq!(crate::menus::command_for_path("Setup > Preferences...", &aliases).as_deref(), Some("setup.preferences"));
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        assert_eq!(app.run("setup.preferences", json!({"value": true})), Ok(json!({"value": true})));
        assert!(app.ui.show_preferences);
    }

    /// Closing by command cannot leak staged values into a later window instance.
    #[test]
    fn command_closes_discard_staged_preferences_before_a_reopen() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        app.ui.show_preferences = true;
        app.preferences.search = "theme".into();
        let mut draft = PreferencesDraft::from_live(&app);
        draft.theme = ThemeMode::Light;
        draft.reduce_visual_effects = ReduceVisualEffects::Always;
        draft.undo_levels = 1;
        app.preferences.draft = Some(draft.clone());

        assert_eq!(app.run("setup.preferences", json!({})), Ok(json!({"value": false})));
        assert!(app.preferences.draft.is_none());
        assert!(app.preferences.search.is_empty());
        assert_eq!(app.run("setup.preferences", json!({})), Ok(json!({"value": true})));

        app.preferences.search = "undo".into();
        app.preferences.draft = Some(draft.clone());
        assert!(app.run("window.close", json!({})).is_ok());
        assert!(app.preferences.draft.is_none());
        assert!(app.preferences.search.is_empty());
    }

    /// A broad scripted UI-state replacement also discards the closed window before another
    /// command can reopen it, even when no UI frame runs between the two commands.
    #[test]
    fn ui_set_close_then_immediate_reopen_starts_without_the_canceled_draft() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        app.ui.show_preferences = true;
        app.preferences.search = "undo".into();
        let mut draft = PreferencesDraft::from_live(&app);
        draft.theme = ThemeMode::Light;
        draft.undo_levels = 1;
        app.preferences.draft = Some(draft.clone());

        assert!(app.run("ui.set", json!({"show_preferences": false})).is_ok());
        assert_eq!(app.run("setup.preferences", json!({"value": true})), Ok(json!({"value": true})));

        assert!(app.ui.show_preferences);
        assert!(app.preferences.draft.is_none());
        assert!(app.preferences.search.is_empty());
        assert_eq!(app.ui.theme, ThemeMode::Dark);
        assert_eq!(app.ui.undo_levels, 64);
    }

    /// Window-layout recall preserves live preferences and drafts, including with legacy snapshots.
    #[test]
    fn configuration_recall_preserves_live_preferences_and_draft() {
        for open in [false, true] {
            for legacy in [false, true] {
                let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
                app.ui.show_preferences = !open;
                app.ui.preferences_page = PreferencesPage::Midi;
                app.ui.preferences_window_pos = Some([600.0, 100.0]);
                app.ui.theme = ThemeMode::Light;
                app.ui.undo_levels = 1;
                app.ui.narrow_mix = true;
                app.run("window.config_new", json!({})).unwrap();
                let mut saved = app.ui.configurations[0].1.clone();
                if legacy {
                    let fields = saved.as_object_mut().unwrap();
                    for key in ["show_preferences", "preferences_page", "preferences_window_pos", "reduce_visual_effects", "undo_levels"] {
                        fields.remove(key);
                    }
                }

                app.ui.show_preferences = open;
                app.ui.preferences_page = PreferencesPage::Editing;
                app.ui.preferences_window_pos = Some([123.0, 45.0]);
                app.ui.theme = ThemeMode::System;
                app.ui.reduce_visual_effects = ReduceVisualEffects::Always;
                app.ui.undo_levels = 3;
                app.ui.narrow_mix = false;
                if open {
                    let mut draft = PreferencesDraft::from_live(&app);
                    draft.theme = ThemeMode::Dark;
                    draft.theme_edited = true;
                    app.preferences.draft = Some(draft);
                    app.preferences.search = "current draft".into();
                    app.preferences.popup_open = true;
                }
                for _ in 0..5 {
                    app.engine.execute("track.new", &json!({})).unwrap();
                }
                assert!(app.engine.undo());
                assert!(app.engine.undo());
                app.engine.mark_clean();
                let document = app.engine.session_arc();

                crate::windows::recall_configuration(&mut app, &saved).unwrap();
                assert_eq!(app.ui.show_preferences, open);
                assert_eq!(app.ui.preferences_page, PreferencesPage::Editing);
                assert_eq!(app.ui.preferences_window_pos, Some([123.0, 45.0]));
                assert_eq!(app.ui.theme, ThemeMode::System);
                assert_eq!(app.ui.reduce_visual_effects, ReduceVisualEffects::Always);
                assert_eq!((app.ui.undo_levels, app.engine.history_limit), (3, 3));
                assert_eq!(app.engine.undo_history().len(), 3);
                assert!(!app.engine.can_redo(), "the current history cap applies immediately");
                assert!(std::sync::Arc::ptr_eq(&document, &app.engine.session_arc()));
                assert!(!app.engine.is_dirty());
                assert!(app.ui.narrow_mix, "window layout itself is still recalled");
                assert_eq!(app.ui.configurations.len(), 1);
                assert_eq!(app.preferences.draft.is_some(), open);
                assert_eq!(app.preferences.popup_open, open);
                assert_eq!(app.preferences.search, if open { "current draft" } else { "" });
                if open {
                    let draft = app.preferences.draft.unwrap();
                    assert_eq!(draft.theme, ThemeMode::Dark);
                    assert!(draft.theme_edited);
                    assert_eq!(draft.reduce_visual_effects, ReduceVisualEffects::Always);
                    assert_eq!(draft.undo_levels, 3);
                }
            }
        }
    }

    /// Recalling a layout clamps hostile current history settings before synchronizing the engine.
    #[test]
    fn configuration_recall_bounds_the_current_history_limit() {
        let saved = serde_json::to_value(crate::UiState::default()).unwrap();
        for (requested, expected) in [(0, 1), (usize::MAX, 64)] {
            let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
            app.ui.undo_levels = requested;
            crate::windows::recall_configuration(&mut app, &saved).unwrap();
            assert_eq!((app.ui.undo_levels, app.engine.history_limit), (expected, expected));
        }
    }

    /// Enter belongs to the focused search field and must not apply its window.
    #[test]
    fn enter_in_search_does_not_apply_or_close_preferences() {
        let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
        harness.run_steps(4);
        harness.ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("preferences_search")));
        harness.run_steps(1);
        assert!(harness.ctx.memory(|memory| memory.has_focus(egui::Id::unique("preferences_search"))));
        let state = harness.state_mut();
        state.preferences.draft.as_mut().unwrap().theme = ThemeMode::Light;

        harness.key_press(Key::Enter);
        harness.run_steps(2);

        assert!(harness.state().ui.show_preferences);
        assert_eq!(harness.state().ui.theme, ThemeMode::Dark);
    }

    /// Enter cannot replace a Cancel button action received in the same frame.
    #[test]
    fn enter_and_cancel_in_the_same_frame_discard_the_draft() {
        let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
        harness.run_steps(4);
        harness.state_mut().preferences.draft.as_mut().unwrap().theme = ThemeMode::Light;

        harness.get_by_label("Cancel").click();
        harness.key_press(Key::Enter);
        harness.run_steps(2);

        assert!(!harness.state().ui.show_preferences);
        assert_eq!(harness.state().ui.theme, ThemeMode::Dark);
    }

    /// Choosing 0 dB for Sends Default to applies on OK and is discarded on Cancel (#1423).
    #[test]
    fn sends_default_choice_applies_on_ok_and_not_on_cancel() {
        for (button, expected) in [("OK", SendsDefault::Unity), ("Cancel", SendsDefault::NegativeInfinity)] {
            let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
            harness.state_mut().ui.preferences_page = PreferencesPage::Mixing;
            harness.run_steps(4);
            harness.get_by_value("−∞ dB").click();
            harness.run_steps(2);
            harness.get_by_label("0 dB").click();
            harness.run_steps(2);
            assert_eq!(harness.state().ui.sends_default, SendsDefault::NegativeInfinity, "staged until {button}");
            harness.get_by_label(button).click();
            harness.run_steps(2);
            assert_eq!(harness.state().ui.sends_default, expected, "after {button}");
            assert!(!harness.state().ui.show_preferences);
        }
    }

    /// Escape closes an open choice popup before it can cancel the complete window.
    #[test]
    fn escape_closes_a_choice_popup_before_preferences() {
        let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
        harness.run_steps(4);
        harness.get_by_value("Dark").click();
        harness.run_steps(2);
        assert!(harness.ctx.any_popup_open());

        harness.key_press(Key::Escape);
        harness.run_steps(2);

        assert!(!harness.ctx.any_popup_open());
        assert!(harness.state().ui.show_preferences);
    }

    /// The adaptive fixed height keeps both footer buttons inside a short viewport.
    #[test]
    fn short_screens_keep_the_preferences_footer_reachable() {
        assert_eq!(preferences_window_height(1000.0), PREFERENCES_WINDOW_HEIGHT);
        assert_eq!(preferences_window_height(800.0), 776.0);

        let mut harness = preferences_harness(egui::vec2(1280.0, 800.0));
        harness.run_steps(4);
        let ok = harness.get_by_label("OK").rect();
        let cancel = harness.get_by_label("Cancel").rect();
        assert!(ok.max.y <= 800.0, "OK button is outside the screen: {ok:?}");
        assert!(cancel.max.y <= 800.0, "Cancel button is outside the screen: {cancel:?}");
    }

    /// The application menu invokes the same Preferences command as Setup.
    #[test]
    fn soundcraft_menu_opens_preferences_through_the_same_command() {
        let app = SoundApp::new(Engine::default(), None, crate::Services::default());
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1600.0, 1000.0)).build_ui_state(
                |ui, app: &mut SoundApp| {
                    app.logic(&ui.ctx().clone());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(4);
        harness.get_by_label("SoundCraft").click();
        harness.run_steps(2);
        harness.get_by_label("Preferences...").click();
        harness.run_steps(2);
        assert!(harness.state().ui.show_preferences);
    }

    /// The in-window application menu visibly disables Preferences during playback.
    #[test]
    fn soundcraft_menu_disables_preferences_during_playback() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        app.engine.transport.playing = true;
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1600.0, 1000.0)).build_ui_state(
                |ui, app: &mut SoundApp| {
                    app.logic(&ui.ctx().clone());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(4);
        harness.get_by_label("SoundCraft").click();
        harness.run_steps(2);
        assert!(harness.get_by_label("Preferences...").accesskit_node().is_disabled());
    }

    /// Page declaration order remains identical to number-shortcut order.
    #[test]
    fn page_order_matches_the_platform_shortcuts() {
        assert_eq!(PreferencesPage::ALL[0], PreferencesPage::Display);
        assert_eq!(PreferencesPage::ALL[4], PreferencesPage::Metering);
        assert_eq!(PreferencesPage::ALL[8], PreferencesPage::Synchronization);
    }

    /// An empty query does not mark every page and section as a hit.
    #[test]
    fn empty_search_does_not_highlight_everything() {
        assert!(!text_matches("Display", ""));
        assert!(!text_matches("Display", "   "));
    }

    /// Page shortcuts accept only the documented primary modifier for each platform.
    #[test]
    fn page_shortcuts_require_the_platform_primary_modifier_only() {
        let command = Modifiers { command: true, ..Modifiers::NONE };
        let off_mac_control = Modifiers { command: true, ctrl: true, ..Modifiers::NONE };
        assert!(page_modifiers(command, true));
        assert!(!page_modifiers(command, false));
        assert!(page_modifiers(off_mac_control, false));
        assert!(!page_modifiers(off_mac_control, true));
    }

    /// Every preference tab renders interactive controls whose changes apply on OK and discard on Cancel.
    #[test]
    fn preference_controls_are_interactive_and_apply_on_ok_only() {
        for (button, expected) in [("OK", true), ("Cancel", false)] {
            let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
            harness.state_mut().ui.preferences_page = PreferencesPage::Operation;
            harness.run_steps(4);
            let cb = harness.get_by_label("Enable Session File Auto Backup");
            assert!(!cb.accesskit_node().is_disabled(), "Auto Backup checkbox must be interactive");
            cb.click();
            harness.run_steps(2);
            harness.get_by_label(button).click();
            harness.run_steps(2);
            let key = pref_key(PreferencesPage::Operation, "Auto Backup", "Enable Session File Auto Backup");
            assert_eq!(harness.state().ui.prefs_values.get_bool(&key, false), expected);
        }
    }
}
