//! Varlink calls on a [`Connection`]: requests, replies, errors, and the
//! `org.varlink.service` interface every service answers (so
//! `varlinkctl info` and `introspect` work on any of them).

use crate::wire::{Connection, Error, Message};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::os::fd::{BorrowedFd, OwnedFd};

/// A request as a server receives it.
#[derive(Debug)]
pub struct Request {
    pub method: String,
    pub parameters: serde_json::Value,
    pub more: bool,
    pub oneway: bool,
    pub fds: Vec<OwnedFd>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRequest {
    method: String,
    #[serde(default)]
    parameters: Option<serde_json::Value>,
    #[serde(default)]
    more: bool,
    #[serde(default)]
    oneway: bool,
    #[serde(default)]
    upgrade: bool,
}

impl Request {
    /// The parameters as `T`; a type mismatch is the Varlink
    /// `InvalidParameter` error, with the field when serde names one.
    pub fn params<T: DeserializeOwned>(&self) -> Result<T, Fault> {
        let v = if self.parameters.is_null() {
            serde_json::Value::Object(Default::default())
        } else {
            self.parameters.clone()
        };
        serde_json::from_value(v).map_err(|e| Fault::invalid_parameter(&e.to_string()))
    }

    /// The interface part of the method name.
    pub fn interface(&self) -> &str {
        self.method.rsplit_once('.').map(|(i, _)| i).unwrap_or("")
    }
}

/// Read the next request. A malformed one is a protocol error: drop the
/// connection.
pub fn recv_request(c: &mut Connection) -> Result<Request, Error> {
    let Message { json, fds } = c.recv()?;
    let r: RawRequest =
        serde_json::from_value(json).map_err(|e| Error::Protocol(format!("bad request: {e}")))?;
    if r.upgrade {
        return Err(Error::Protocol("upgrade isn't supported".into()));
    }
    if r.method.len() > 255 || !r.method.contains('.') {
        return Err(Error::Protocol("bad method name".into()));
    }
    let parameters = r.parameters.unwrap_or(serde_json::Value::Null);
    if !(parameters.is_null() || parameters.is_object()) {
        return Err(Error::Protocol("parameters isn't an object".into()));
    }
    Ok(Request {
        method: r.method,
        parameters,
        more: r.more,
        oneway: r.oneway,
        fds,
    })
}

/// A Varlink error reply: a qualified name and its parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct Fault {
    pub error: String,
    pub parameters: serde_json::Value,
}

impl Fault {
    pub fn new(error: &str, parameters: serde_json::Value) -> Self {
        Self {
            error: error.to_string(),
            parameters,
        }
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(
            "org.varlink.service.MethodNotFound",
            serde_json::json!({ "method": method }),
        )
    }

    pub fn interface_not_found(interface: &str) -> Self {
        Self::new(
            "org.varlink.service.InterfaceNotFound",
            serde_json::json!({ "interface": interface }),
        )
    }

    pub fn invalid_parameter(what: &str) -> Self {
        // serde says "missing field `x`" / "unknown field `x`": name it.
        let field = what.split('`').nth(1).unwrap_or("parameters").to_string();
        Self::new(
            "org.varlink.service.InvalidParameter",
            serde_json::json!({ "parameter": field }),
        )
    }

    pub fn permission_denied() -> Self {
        Self::new(
            "org.varlink.service.PermissionDenied",
            serde_json::json!({}),
        )
    }

    pub fn expected_more() -> Self {
        Self::new("org.varlink.service.ExpectedMore", serde_json::json!({}))
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.parameters.as_object().is_some_and(|o| !o.is_empty()) {
            write!(f, "{} {}", self.error, self.parameters)
        } else {
            write!(f, "{}", self.error)
        }
    }
}

impl std::error::Error for Fault {}

/// Answer a request.
pub fn reply<T: Serialize>(
    c: &mut Connection,
    parameters: &T,
    continues: bool,
    fds: &[BorrowedFd],
) -> Result<(), Error> {
    let p = serde_json::to_value(parameters).map_err(|e| Error::Protocol(e.to_string()))?;
    let mut m = serde_json::json!({ "parameters": p });
    if continues {
        m["continues"] = true.into();
    }
    c.send(&m, fds)
}

pub fn reply_error(c: &mut Connection, f: &Fault) -> Result<(), Error> {
    c.send(
        &serde_json::json!({ "error": f.error, "parameters": f.parameters }),
        &[],
    )
}

/// What a client gets back from a call.
#[derive(Debug)]
pub enum CallError {
    Wire(Error),
    Remote(Fault),
    /// The reply's parameters aren't what the interface says.
    Decode(String),
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            CallError::Wire(e) => write!(f, "{e}"),
            CallError::Remote(e) => write!(f, "{e}"),
            CallError::Decode(e) => write!(f, "bad reply: {e}"),
        }
    }
}

impl std::error::Error for CallError {}

impl From<Error> for CallError {
    fn from(e: Error) -> Self {
        CallError::Wire(e)
    }
}

/// One reply of a call.
#[derive(Debug)]
pub struct Reply<T> {
    pub parameters: T,
    pub continues: bool,
    pub fds: Vec<OwnedFd>,
}

#[derive(Deserialize)]
struct RawReply {
    #[serde(default)]
    parameters: Option<serde_json::Value>,
    #[serde(default)]
    continues: bool,
    #[serde(default)]
    error: Option<String>,
}

/// Send a request.
pub fn send_call<P: Serialize>(
    c: &mut Connection,
    method: &str,
    parameters: &P,
    more: bool,
    fds: &[BorrowedFd],
) -> Result<(), CallError> {
    let p = serde_json::to_value(parameters).map_err(|e| CallError::Decode(e.to_string()))?;
    let mut m = serde_json::json!({ "method": method, "parameters": p });
    if more {
        m["more"] = true.into();
    }
    c.send(&m, fds)?;
    Ok(())
}

/// Read one reply.
pub fn recv_reply<R: DeserializeOwned>(c: &mut Connection) -> Result<Reply<R>, CallError> {
    let Message { json, fds } = c.recv()?;
    let r: RawReply = serde_json::from_value(json).map_err(|e| CallError::Decode(e.to_string()))?;
    let params = r
        .parameters
        .filter(|p| !p.is_null())
        .unwrap_or_else(|| serde_json::Value::Object(Default::default()));
    if let Some(error) = r.error {
        return Err(CallError::Remote(Fault::new(&error, params)));
    }
    Ok(Reply {
        parameters: serde_json::from_value(params).map_err(|e| CallError::Decode(e.to_string()))?,
        continues: r.continues,
        fds,
    })
}

/// A call with one reply.
pub fn call<P: Serialize, R: DeserializeOwned>(
    c: &mut Connection,
    method: &str,
    parameters: &P,
    fds: &[BorrowedFd],
) -> Result<Reply<R>, CallError> {
    send_call(c, method, parameters, false, fds)?;
    recv_reply(c)
}

/// The empty parameters / reply.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Empty {}

/// `org.varlink.service`: answer `GetInfo` and `GetInterfaceDescription`
/// for these interfaces (name, IDL text). `Ok(true)` if it was one of them.
pub fn builtin(
    c: &mut Connection,
    req: &Request,
    vendor: &str,
    interfaces: &[(&str, &str)],
) -> Result<bool, Error> {
    match req.method.as_str() {
        "org.varlink.service.GetInfo" => {
            let mut names: Vec<&str> = interfaces.iter().map(|(n, _)| *n).collect();
            names.insert(0, "org.varlink.service");
            reply(
                c,
                &serde_json::json!({
                    "vendor": "Matte",
                    "product": vendor,
                    "version": env!("CARGO_PKG_VERSION"),
                    "url": "https://github.com/RichardDorian/tvos",
                    "interfaces": names,
                }),
                false,
                &[],
            )?;
            Ok(true)
        }
        "org.varlink.service.GetInterfaceDescription" => {
            let name = req.parameters["interface"].as_str().unwrap_or("");
            match interfaces.iter().find(|(n, _)| *n == name) {
                Some((_, idl)) => reply(c, &serde_json::json!({ "description": idl }), false, &[])?,
                None if name == "org.varlink.service" => reply(
                    c,
                    &serde_json::json!({ "description": crate::idl::VARLINK_SERVICE }),
                    false,
                    &[],
                )?,
                None => reply_error(c, &Fault::interface_not_found(name))?,
            }
            Ok(true)
        }
        m if m.starts_with("org.varlink.service.") => {
            reply_error(c, &Fault::method_not_found(m))?;
            Ok(true)
        }
        _ => Ok(false),
    }
}
