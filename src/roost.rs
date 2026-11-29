use crate::link::{Link, LinkError};
use runa_rt_debug::{Exchange, Message, Request};
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The roost server this machine reports to, as `rook connect` left it in `connect.json`. Its
/// token goes only into the `Authorization` header; nothing runa-gdb prints carries it.
pub struct Roost {
    base_url: String,
    token: String,
    agent: ureq::Agent,
}

/// A run on another machine, reached through roost: each request is a `caw` message to the agent,
/// which its rook carries out with `runa-rt debug-request` and answers with the exchange.
pub struct RelayLink {
    roost: Roost,
    agent_id: String,
    actor: Option<String>,
    timeout: Duration,
}

impl Roost {
    /// The directory of rook's configuration, under the configuration home.
    pub const ROOST_CONFIG_DIR: &'static str = "rook";
    /// The file `rook connect` writes.
    pub const ROOST_CONNECT_FILE: &'static str = "connect.json";
    /// How long one HTTP request to roost may take.
    pub const ROOST_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
    /// How often a delivery is looked at while runa-gdb waits for it.
    pub const ROOST_POLL_INTERVAL: Duration = Duration::from_millis(500);
    /// The delivery statuses after which nothing more happens to it.
    pub const ROOST_FINAL_STATUSES: [&'static str; 4] =
        ["delivered", "failed", "expired", "cancelled"];
    /// The delivery kind of a debugger request.
    pub const ROOST_DEBUG_KIND: &'static str = "caw";
    /// The debugger command that carries a protocol request.
    pub const ROOST_REQUEST_COMMAND: &'static str = "request";

    /// The connection file: `$XDG_CONFIG_HOME/rook/connect.json`, else `~/.config/rook/connect.json`.
    pub fn connect_path() -> PathBuf {
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .unwrap_or_else(|| PathBuf::from(".config"));
        config_home
            .join(Roost::ROOST_CONFIG_DIR)
            .join(Roost::ROOST_CONNECT_FILE)
    }

    /// The roost this machine is connected to.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotConnected`] when there is no usable connection file.
    pub fn load() -> Result<Roost, LinkError> {
        let path = Roost::connect_path();
        let not_connected = || LinkError::NotConnected { path: path.clone() };
        let text = std::fs::read_to_string(&path).map_err(|_| not_connected())?;
        let connect: Json = serde_json::from_str(&text).map_err(|_| not_connected())?;
        let base_url = connect["base_url"].as_str().unwrap_or_default();
        let token = connect["token"].as_str().unwrap_or_default();
        if base_url.is_empty() || token.is_empty() {
            return Err(not_connected());
        }
        let is_insecure = matches!(&connect["insecure"], Json::Bool(true))
            || connect["insecure"] == json!("true")
            || connect["insecure"] == json!(1);
        let mut builder = ureq::AgentBuilder::new().timeout(Roost::ROOST_REQUEST_TIMEOUT);
        if is_insecure {
            let connector = native_tls::TlsConnector::builder()
                .danger_accept_invalid_certs(true)
                .danger_accept_invalid_hostnames(true)
                .build()
                .map_err(|error| LinkError::Unreachable {
                    base_url: base_url.to_string(),
                    message: error.to_string(),
                })?;
            builder = builder.tls_connector(Arc::new(connector));
        }
        Ok(Roost {
            base_url: base_url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            agent: builder.build(),
        })
    }

    /// Send one request to roost.
    ///
    /// # Returns
    ///
    /// The JSON roost answered with, `null` for an empty answer.
    ///
    /// # Errors
    ///
    /// [`LinkError::Unreachable`] when roost cannot be reached, [`LinkError::Refused`] when it
    /// answers with an error.
    pub fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Json>,
    ) -> Result<Json, LinkError> {
        let request = self
            .agent
            .request(method, &format!("{}{path}", self.base_url))
            .set("Authorization", &format!("Bearer {}", self.token));
        let answered = match body {
            Some(body) => request
                .set("Content-Type", "application/json")
                .send_string(&body.to_string()),
            None => request.call(),
        };
        let response = match answered {
            Ok(response) => response,
            Err(ureq::Error::Status(status, response)) => {
                return Err(LinkError::Refused {
                    status,
                    detail: response.into_string().unwrap_or_default(),
                });
            }
            Err(ureq::Error::Transport(transport)) => {
                return Err(LinkError::Unreachable {
                    base_url: self.base_url.clone(),
                    message: transport.to_string(),
                });
            }
        };
        let text = response
            .into_string()
            .map_err(|error| LinkError::Unreachable {
                base_url: self.base_url.clone(),
                message: error.to_string(),
            })?;
        if text.trim().is_empty() {
            return Ok(Json::Null);
        }
        Ok(serde_json::from_str(&text)?)
    }

    /// The id of the agent a name or id names: the agent whose id is that, else the latest whose
    /// name is.
    ///
    /// # Errors
    ///
    /// [`LinkError::NoAgent`] when roost has none, and the errors of [`Roost::request`].
    pub fn agent_id(&self, agent: &str) -> Result<String, LinkError> {
        let listing = self.request(
            "GET",
            &format!("/v1/resources?kind=agent&q={}", Roost::encoded(agent)),
            None,
        )?;
        let list_resources = listing["resources"].as_array().cloned().unwrap_or_default();
        let by_id = list_resources
            .iter()
            .find(|resource| resource["id"] == json!(agent));
        let by_name = list_resources
            .iter()
            .find(|resource| resource["name"] == json!(agent));
        by_id
            .or(by_name)
            .and_then(|resource| resource["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| LinkError::NoAgent {
                agent: agent.to_string(),
            })
    }

    /// Wait until a delivery is done with.
    ///
    /// # Returns
    ///
    /// The delivery, in a final status.
    ///
    /// # Errors
    ///
    /// [`LinkError::Timeout`] when it is not done with in time, and the errors of
    /// [`Roost::request`].
    pub fn wait_delivery(&self, delivery_id: &str, timeout: Duration) -> Result<Json, LinkError> {
        let deadline = Instant::now() + timeout;
        loop {
            let delivery = self.request(
                "GET",
                &format!("/v1/messages/{}", Roost::encoded(delivery_id)),
                None,
            )?;
            let status = delivery["status"].as_str().unwrap_or_default();
            if Roost::ROOST_FINAL_STATUSES.contains(&status) {
                return Ok(delivery);
            }
            if Instant::now() > deadline {
                return Err(LinkError::Timeout {
                    seconds: timeout.as_secs(),
                });
            }
            std::thread::sleep(Roost::ROOST_POLL_INTERVAL);
        }
    }

    /// A path segment or query value with everything but unreserved characters percent-encoded.
    fn encoded(text: &str) -> String {
        text.bytes()
            .map(|byte| {
                if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
                    char::from(byte).to_string()
                } else {
                    format!("%{byte:02X}")
                }
            })
            .collect()
    }
}

impl RelayLink {
    /// How long runa-gdb waits for the agent's rook by default.
    pub const RELAY_TIMEOUT: Duration = Duration::from_secs(60);

    /// A link to an agent's run through roost, sent as a person, waiting the default time.
    ///
    /// # Errors
    ///
    /// The errors of [`Roost::agent_id`], for the agent's name or id.
    pub fn new(roost: Roost, agent: &str) -> Result<RelayLink, LinkError> {
        let agent_id = roost.agent_id(agent)?;
        Ok(RelayLink {
            roost,
            agent_id,
            actor: None,
            timeout: RelayLink::RELAY_TIMEOUT,
        })
    }

    /// The same link, sending as an agent when one is named.
    pub fn with_actor(self, actor: Option<String>) -> RelayLink {
        RelayLink { actor, ..self }
    }

    /// The same link, waiting this long for the rook.
    pub fn with_timeout(self, timeout: Duration) -> RelayLink {
        RelayLink { timeout, ..self }
    }
}

impl Link for RelayLink {
    fn exchange(&mut self, request: &Request) -> Result<Exchange, LinkError> {
        let mut body = json!({
            "kind": Roost::ROOST_DEBUG_KIND,
            "to": self.agent_id,
            "options": {
                "command": Roost::ROOST_REQUEST_COMMAND,
                "request": Message::Request(request.clone()),
            },
        });
        if let Some(actor) = &self.actor {
            body["actor"] = json!({"kind": "agent", "id": actor});
        }
        let sent = self.roost.request("POST", "/v1/messages", Some(&body))?;
        let delivery_id = sent["id"].as_str().unwrap_or_default().to_string();
        let done = self.roost.wait_delivery(&delivery_id, self.timeout)?;
        let status = done["status"].as_str().unwrap_or_default();
        if status != "delivered" {
            return Err(LinkError::Undelivered {
                status: status.to_string(),
                reason: done["detail"]["reason"]
                    .as_str()
                    .unwrap_or("no reason given")
                    .to_string(),
            });
        }
        Ok(serde_json::from_value(done["detail"]["result"].clone())?)
    }

    fn local_session(&self) -> Option<String> {
        None
    }
}
