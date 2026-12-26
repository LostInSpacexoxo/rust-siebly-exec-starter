use crate::{Instrument, Market, Venue};
use anyhow::{Context, Result, ensure};
use reqwest::{Client, RequestBuilder, Url};
use serde::Deserialize;
use serde_json::Value;
use std::{env, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    time::timeout,
};

/// Both choices must be explicit. Only a managed bridge can be armed.
pub struct Live(());
impl Live {
    pub fn confirm(live: bool, confirm: bool) -> Result<Self> {
        ensure!(
            live && confirm,
            "live operation requires --live and --confirm"
        );
        Ok(Self(()))
    }
}

#[derive(Clone)]
pub(crate) struct Http {
    client: Client,
    url: Url,
    token: Option<String>,
}
impl Http {
    fn new(url: &str, token: Option<String>) -> Result<Self> {
        let url = Url::parse(url)?;
        ensure!(
            url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))
                && url.username().is_empty()
                && url.password().is_none()
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none(),
            "expected a loopback HTTP bridge origin"
        );
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(3))
            .build()?;
        Ok(Self { client, url, token })
    }
    pub fn request(&self, method: reqwest::Method, path: &str) -> RequestBuilder {
        let req = self
            .client
            .request(method, self.url.join(path).expect("static bridge path"));
        if let Some(t) = &self.token {
            req.bearer_auth(t)
        } else {
            req
        }
    }
    pub async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        let mut res = self
            .request(reqwest::Method::POST, path)
            .timeout(Duration::from_secs(15))
            .json(body)
            .send()
            .await?;
        let status = res.status();
        let mut data = Vec::new();
        while let Some(chunk) = res.chunk().await? {
            ensure!(
                data.len() + chunk.len() <= 1024 * 1024,
                "oversized bridge reply"
            );
            data.extend(chunk);
        }
        let value: Value = serde_json::from_slice(&data)?;
        // A 409 with submitted=null remains ambiguous. Only an explicit false
        // from the bridge placement handler proves that no order was sent.
        let error = &value["error"]["data"];
        if path == "/v1/orders/place"
            && status == 409
            && error["kind"] == "placement"
            && error["submitted"] == false
        {
            return Ok(serde_json::json!({"submitted":false}));
        }
        ensure!(
            status.is_success(),
            "bridge rejected {path} (HTTP {})",
            status.as_u16()
        );
        Ok(value)
    }
}

pub struct Bridge {
    pub(crate) http: Http,
    child: Option<Child>,
    pub(crate) live: bool,
    binding: Option<(Venue, Market, String)>,
}

#[derive(Deserialize)]
struct Handshake {
    token: String,
    binding: Option<String>,
}

impl Bridge {
    /// Existing servers are always accessed in dry-run mode.
    pub fn connect(url: &str) -> Result<Self> {
        Ok(Self {
            http: Http::new(url, env::var("SIEBLY_BRIDGE_TOKEN").ok())?,
            child: None,
            live: false,
            binding: None,
        })
    }
    /// Pass a scope for live execution or a credential-verified cancellation preview.
    pub async fn managed(scope: Option<&Instrument>, live: Option<Live>) -> Result<Self> {
        ensure!(scope.is_some() || live.is_none(), "missing live instrument");
        let dir = env::var_os("SIEBLY_BRIDGE_DIR")
            .context("set SIEBLY_BRIDGE_DIR to a built bridge checkout")?;
        let (venue, market) = match scope {
            Some(i) => (
                serde_json::to_value(i.exchange)?,
                serde_json::to_value(i.market)?,
            ),
            None => (Value::Null, Value::Null),
        };
        let mode = if live.is_some() {
            "live"
        } else if scope.is_some() {
            "verify"
        } else {
            "public"
        };
        let mut child = Command::new("node")
            .current_dir(dir)
            .args([
                "--input-type=module",
                "-e",
                include_str!("managed.mjs"),
                "--",
                venue.as_str().unwrap_or("-"),
                market.as_str().unwrap_or("-"),
                mode,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("cannot start Node bridge")?;
        let start = async {
            let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
            let mut err = BufReader::new(child.stderr.take().unwrap()).lines();
            let hello: Handshake = serde_json::from_str(&out.next_line().await?.context(
                "bridge startup failed, check build, tracing and required environment",
            )?)?;
            let status: Value =
                serde_json::from_str(&err.next_line().await?.context("missing bridge address")?)?;
            let http = Http::new(
                status["url"].as_str().context("invalid bridge address")?,
                Some(hello.token),
            )?;
            let binding = scope
                .zip(hello.binding)
                .map(|(i, b)| (i.exchange, i.market, b));
            ensure!(
                binding.is_some() == scope.is_some(),
                "missing credential binding"
            );
            Ok::<_, anyhow::Error>((http, binding))
        };
        let (http, binding) = timeout(Duration::from_secs(10), start).await??;
        Ok(Self {
            http,
            binding,
            child: Some(child),
            live: live.is_some(),
        })
    }
    pub(crate) fn identity(&self, i: &Instrument) -> Result<&str> {
        self.binding
            .as_ref()
            .filter(|(v, m, _)| (*v, *m) == (i.exchange, i.market))
            .map(|(_, _, b)| b.as_str())
            .context("requires a managed bridge bound to this venue and market")
    }
    /// Deliver EOF to the child supervisor, then reap it. Drop also kills an abandoned child.
    pub async fn shutdown(mut self) -> Result<()> {
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            match timeout(Duration::from_secs(4), child.wait()).await {
                Ok(status) => {
                    status?;
                }
                Err(_) => child.kill().await?,
            }
        }
        Ok(())
    }
}
