//! Shared types for newline-delimited JSON on the local daemon socket.

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::engine::Effect;

pub const SOCKET_FILE: &str = "trgb.sock";
pub const MAX_LINE_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Subscribe,
    Reload,
    Preview { tctl: Option<f64> },
    Config,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Event {
    Status(Status),
    History {
        tctl: Vec<f64>,
    },
    Config {
        config: Config,
        path: String,
        revision: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub tctl: Option<f64>,
    pub smooth: Option<f64>,
    #[serde(default)]
    pub cpu_usage_pct: Option<f64>,
    pub rgb: Option<String>,
    pub effect: Option<Effect>,
    pub writes_per_s: f64,
    pub device: Option<String>,
    pub config_ok: bool,
    #[serde(default)]
    pub config_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error: Option<String>,
}

impl Reply {
    pub fn from_result(result: Result<(), String>) -> Self {
        match result {
            Ok(()) => Self {
                ok: true,
                error: None,
            },
            Err(error) => Self {
                ok: false,
                error: Some(error),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Message {
    Event(Event),
    Reply(Reply),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_shapes_match_the_documented_examples() {
        let preview: Command = serde_json::from_str(r#"{"cmd":"preview","tctl":81.5}"#).unwrap();
        assert_eq!(preview, Command::Preview { tctl: Some(81.5) });
        assert_eq!(
            serde_json::to_string(&Command::Preview { tctl: None }).unwrap(),
            r#"{"cmd":"preview","tctl":null}"#
        );
        let status: Message = serde_json::from_str(
            r##"{"t":"status","tctl":74.2,"smooth":73.8,"rgb":"#B9FF00","effect":"static","writes_per_s":4.1,"device":"hidraw3","config_ok":true}"##,
        ).unwrap();
        assert!(
            matches!(status, Message::Event(Event::Status(ref s)) if s.tctl == Some(74.2) && s.effect == Some(Effect::Static))
        );
        assert_eq!(
            serde_json::to_string(&Reply::from_result(Ok(()))).unwrap(),
            r#"{"ok":true}"#
        );
        assert!(matches!(
            serde_json::from_str::<Message>(r#"{"ok":false,"error":"bad config"}"#).unwrap(),
            Message::Reply(Reply { ok: false, .. })
        ));
    }
}
