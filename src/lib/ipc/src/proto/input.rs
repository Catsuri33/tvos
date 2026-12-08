//! Remote actions and the input events the shell reads.

use serde::{Deserialize, Serialize};

/// A logical remote action. Physical keys (evdev codes, CEC user-control
/// codes, IR scancodes) are mapped to these by keymaps in `policy/keymaps/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
    Home,
    Menu,
    PlayPause,
    Play,
    Pause,
    Stop,
    FastForward,
    Rewind,
    VolumeUp,
    VolumeDown,
    Mute,
    Power,
    /// The remote's Info key: what is playing and how.
    Info,
    /// The remote's Subtitle or Audio key: the player's audio and
    /// subtitle tracks.
    Tracks,
    /// The remote's Channel + and Channel − keys (Page Up and Page Down on
    /// a keyboard): the next and the previous channel while live TV plays.
    ChannelUp,
    ChannelDown,
    /// The remote's Guide (EPG) key: the channel list over live TV.
    Guide,
    /// The Next and Previous track keys. The shell's alone: never sent to
    /// an app (one built before them couldn't read the message).
    Next,
    Previous,
}

impl Action {
    pub const ALL: [Action; 25] = [
        Action::Up,
        Action::Down,
        Action::Left,
        Action::Right,
        Action::Ok,
        Action::Back,
        Action::Home,
        Action::Menu,
        Action::PlayPause,
        Action::Play,
        Action::Pause,
        Action::Stop,
        Action::FastForward,
        Action::Rewind,
        Action::VolumeUp,
        Action::VolumeDown,
        Action::Mute,
        Action::Power,
        Action::Info,
        Action::Tracks,
        Action::ChannelUp,
        Action::ChannelDown,
        Action::Guide,
        Action::Next,
        Action::Previous,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Action::Up => "up",
            Action::Down => "down",
            Action::Left => "left",
            Action::Right => "right",
            Action::Ok => "ok",
            Action::Back => "back",
            Action::Home => "home",
            Action::Menu => "menu",
            Action::PlayPause => "play-pause",
            Action::Play => "play",
            Action::Pause => "pause",
            Action::Stop => "stop",
            Action::FastForward => "fast-forward",
            Action::Rewind => "rewind",
            Action::VolumeUp => "volume-up",
            Action::VolumeDown => "volume-down",
            Action::Mute => "mute",
            Action::Power => "power",
            Action::Info => "info",
            Action::Tracks => "tracks",
            Action::ChannelUp => "channel-up",
            Action::ChannelDown => "channel-down",
            Action::Guide => "guide",
            Action::Next => "next",
            Action::Previous => "previous",
        }
    }

    pub fn from_name(s: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.name() == s)
    }

    /// Directional actions repeat while held; everything else fires once.
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Action::Up
                | Action::Down
                | Action::Left
                | Action::Right
                | Action::VolumeUp
                | Action::VolumeDown
                | Action::FastForward
                | Action::Rewind
        )
    }
}

/// Messages other processes send to the shell (`shell.sock`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ShellMessage {
    /// A remote action from a source the shell does not read itself (CEC).
    Action { action: Action },
    /// A remote key from a source the shell does not read itself (CEC), as
    /// an evdev key comes: `repeat` while held (repeating actions only),
    /// and `release` when OK or Home goes up (a press or a hold).
    Key {
        action: Action,
        #[serde(default)]
        repeat: bool,
        #[serde(default)]
        release: bool,
    },
    /// The TV went to standby (CEC `<Standby>`).
    TvStandby,
    /// The TV switched away from our input to another source (CEC
    /// `<Active Source>` or `<Routing Change>`).
    SourceLost,
    /// The TV switched to our input (CEC `<Set Stream Path>`).
    SourceSelected,
    /// Show a toast. Toasts never take focus.
    Toast { text: String },
}
