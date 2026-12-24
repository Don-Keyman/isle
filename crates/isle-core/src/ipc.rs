//! The local control protocol: one JSON object per line over a named pipe.
//! The `isle` command-line tool is the main client; any script can speak it too.
//!
//! Request:  `{"target":"activities","cmd":"start","args":{"id":"build","title":"Building"}}`
//! Response: `{"ok":true,"data":null}` or `{"ok":false,"error":"..."}`
//!
//! `target` is `"shell"` for the island itself, otherwise a module id; each module
//! defines its own commands.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The pipe is `\\.\pipe\isle-<session id>`, one island per logged-in session.
pub const PIPE_PREFIX: &str = r"\\.\pipe\isle-";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub target: String,
    pub cmd: String,
    #[serde(default)]
    pub args: Value,
}

impl Request {
    pub fn new(target: &str, cmd: &str, args: Value) -> Request {
        Request { target: target.into(), cmd: cmd.into(), args }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub data: Value,
}

impl Response {
    pub fn ok() -> Response {
        Response { ok: true, error: None, data: Value::Null }
    }
    pub fn data(data: Value) -> Response {
        Response { ok: true, error: None, data }
    }
    pub fn err(message: impl Into<String>) -> Response {
        Response { ok: false, error: Some(message.into()), data: Value::Null }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_args_are_optional_on_the_wire() {
        let r: Request = serde_json::from_str(r#"{"target":"shell","cmd":"ping"}"#).unwrap();
        assert_eq!(r, Request::new("shell", "ping", Value::Null));
    }

    #[test]
    fn error_response_round_trips() {
        let line = serde_json::to_string(&Response::err("no such module")).unwrap();
        assert_eq!(line, r#"{"ok":false,"error":"no such module","data":null}"#);
        assert_eq!(serde_json::from_str::<Response>(&line).unwrap(), Response::err("no such module"));
    }
}
