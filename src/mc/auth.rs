//! Microsoft account sign-in for Minecraft: Java Edition.
//!
//! Implements the standard OAuth 2.0 device-code flow for personal Microsoft accounts, then the
//! Xbox Live -> XSTS -> Minecraft services token chain used by the official launcher ecosystem:
//!
//! 1. `login.microsoftonline.com/consumers/oauth2/v2.0/devicecode` -> user code
//! 2. poll `.../token` until the user approves in a browser
//! 3. `user.auth.xboxlive.com/user/authenticate` (Xbox Live token + user hash)
//! 4. `xsts.auth.xboxlive.com/xsts/authorize` (XSTS token for `rp://api.minecraftservices.com/`)
//! 5. `api.minecraftservices.com/authentication/login_with_xbox` (Minecraft access token)
//! 6. `api.minecraftservices.com/minecraft/profile` (UUID + username)

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Public Azure application id used by several open-source launchers for the device-code flow.
const CLIENT_ID: &str = "c36a9fb6-4f2a-41ff-90bd-ae7cc92031eb";
const DEVICE_CODE_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const SCOPE: &str = "XboxLive.signin offline_access";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    /// Minecraft services access token (used for `session/minecraft/join`).
    pub access_token: String,
    /// 32 lowercase hex characters, no dashes.
    pub uuid: String,
    pub name: String,
    /// Unix timestamp when the token was obtained (Minecraft tokens last ~24 hours).
    pub obtained_unix: u64,
    /// Microsoft OAuth refresh token (lets RustCraft renew the session without a new device code).
    #[serde(default)]
    pub refresh_token: Option<String>,
}

impl Account {
    pub fn is_fresh(&self) -> bool {
        now_unix().saturating_sub(self.obtained_unix) < 20 * 3600
    }

    fn path(data_dir: &Path) -> std::path::PathBuf {
        data_dir.join("account.json")
    }

    pub fn load(data_dir: &Path) -> Option<Account> {
        let text = std::fs::read_to_string(Self::path(data_dir)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self, data_dir: &Path) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(Self::path(data_dir), text);
        }
    }

    pub fn clear(data_dir: &Path) {
        let _ = std::fs::remove_file(Self::path(data_dir));
    }
}

#[derive(Debug, Clone)]
pub enum AuthEvent {
    /// Device code issued: show `user_code` and `url` to the user and keep waiting.
    Code { user_code: String, url: String },
    /// Progress note ("Waiting for Microsoft sign-in...", "Xbox Live...", ...).
    Status(String),
    Done(Account),
    Failed(String),
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Starts the device-code login on a background thread. Events are delivered through the
/// returned receiver.
pub fn start_device_login() -> Receiver<AuthEvent> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("rustcraft-msauth".into())
        .spawn(move || {
            if let Err(e) = run_login(&tx) {
                let _ = tx.send(AuthEvent::Failed(e));
            }
        })
        .ok();
    rx
}

/// Renews a saved Microsoft session with its refresh token (no browser interaction needed).
pub fn start_refresh(data_dir: &Path) -> Receiver<AuthEvent> {
    let (tx, rx) = mpsc::channel();
    let data_dir = data_dir.to_path_buf();
    std::thread::Builder::new()
        .name("rustcraft-msauth-refresh".into())
        .spawn(move || {
            if let Err(e) = run_refresh(&data_dir, &tx) {
                let _ = tx.send(AuthEvent::Failed(e));
            }
        })
        .ok();
    rx
}

fn run_refresh(data_dir: &Path, tx: &Sender<AuthEvent>) -> Result<(), String> {
    let acc = Account::load(data_dir).ok_or("No saved account to refresh.")?;
    let refresh = acc.refresh_token.clone().ok_or("The saved account has no refresh token; sign in again.")?;
    let _ = tx.send(AuthEvent::Status("Refreshing Microsoft session...".into()));
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent();
    let body = format!(
        "grant_type=refresh_token&client_id={CLIENT_ID}&refresh_token={}&scope={}",
        urlencode(&refresh),
        urlencode(SCOPE)
    );
    let resp = agent
        .post(TOKEN_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(body)
        .map_err(|e| format!("Microsoft token refresh failed: {e}"))?;
    let json: serde_json::Value = resp.into_body().read_json().map_err(|e| format!("bad token refresh response: {e}"))?;
    let ms_access = match json.get("access_token").and_then(|v| v.as_str()) {
        Some(t) => t.to_string(),
        None => {
            let err = json.get("error").and_then(|v| v.as_str()).unwrap_or("unknown_error");
            let desc = json.get("error_description").and_then(|v| v.as_str()).unwrap_or("");
            return Err(format!("Microsoft refresh was rejected ({err}). Please sign in again. {desc}"));
        }
    };
    let new_refresh = json.get("refresh_token").and_then(|v| v.as_str()).map(|s| s.to_string()).or(Some(refresh));
    let (mc_token, uuid, name) = finish_mc_login(&agent, &ms_access, tx)?;
    let account = Account { access_token: mc_token, uuid, name, obtained_unix: now_unix(), refresh_token: new_refresh };
    let _ = tx.send(AuthEvent::Done(account));
    Ok(())
}

fn run_login(tx: &Sender<AuthEvent>) -> Result<(), String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent();

    // 1. Device code
    let resp = agent
        .post(DEVICE_CODE_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(format!("client_id={CLIENT_ID}&scope={}", urlencode(SCOPE)))
        .map_err(|e| format!("Microsoft device-code request failed: {e}"))?;
    let dc: serde_json::Value = resp.into_body().read_json().map_err(|e| format!("bad device-code response: {e}"))?;
    if let Some(err) = dc.get("error").and_then(|v| v.as_str()) {
        let desc = dc.get("error_description").and_then(|v| v.as_str()).unwrap_or("");
        return Err(format!("Microsoft sign-in error: {err} {desc}"));
    }
    let device_code = dc.get("device_code").and_then(|v| v.as_str()).ok_or("missing device_code")?.to_string();
    let user_code = dc.get("user_code").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let url = dc
        .get("verification_uri")
        .or_else(|| dc.get("verification_url"))
        .and_then(|v| v.as_str())
        .unwrap_or("https://www.microsoft.com/link")
        .to_string();
    let expires_in = dc.get("expires_in").and_then(|v| v.as_u64()).unwrap_or(900);
    let mut interval = dc.get("interval").and_then(|v| v.as_u64()).unwrap_or(5).max(1);
    let _ = tx.send(AuthEvent::Code { user_code, url });

    // 2. Poll for the Microsoft access token
    let deadline = now_unix() + expires_in;
    let (ms_access, refresh_token) = loop {
        if now_unix() >= deadline {
            return Err("The sign-in code expired. Please try again.".into());
        }
        std::thread::sleep(Duration::from_secs(interval));
        let body = format!(
            "grant_type=urn:ietf:params:oauth:grant-type:device_code&client_id={CLIENT_ID}&device_code={}",
            urlencode(&device_code)
        );
        let resp = match agent.post(TOKEN_URL).header("Content-Type", "application/x-www-form-urlencoded").send(body) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let status = resp.status().as_u16();
        let json: serde_json::Value = match resp.into_body().read_json() {
            Ok(j) => j,
            Err(_) => continue,
        };
        if let Some(tok) = json.get("access_token").and_then(|v| v.as_str()) {
            if status == 200 {
                break (tok.to_string(), json.get("refresh_token").and_then(|v| v.as_str()).map(|s| s.to_string()));
            }
        }
        match json.get("error").and_then(|v| v.as_str()).unwrap_or("") {
            "authorization_pending" => {}
            "slow_down" => interval += 5,
            "expired_token" => return Err("The sign-in code expired. Please try again.".into()),
            "authorization_declined" | "access_denied" => return Err("Sign-in was declined in the browser.".into()),
            other => {
                let desc = json.get("error_description").and_then(|v| v.as_str()).unwrap_or("");
                return Err(format!("Microsoft token error: {other} {desc}"));
            }
        }
    };
    let (mc_token, uuid, name) = finish_mc_login(&agent, &ms_access, tx)?;
    let account = Account { access_token: mc_token, uuid, name, obtained_unix: now_unix(), refresh_token };
    let _ = tx.send(AuthEvent::Done(account));
    Ok(())
}

/// Runs the Xbox Live -> XSTS -> Minecraft services -> profile chain for a Microsoft access token.
fn finish_mc_login(agent: &ureq::Agent, ms_access: &str, tx: &Sender<AuthEvent>) -> Result<(String, String, String), String> {
    let agent = agent;
    let _ = tx.send(AuthEvent::Status("Signed in with Microsoft. Authenticating Xbox Live...".into()));

    // 3. Xbox Live
    let xbl_body = serde_json::json!({
        "Properties": {
            "AuthMethod": "RPS",
            "SiteName": "user.auth.xboxlive.com",
            "RpsTicket": format!("d={ms_access}"),
        },
        "RelyingParty": "http://auth.xboxlive.com",
        "TokenType": "JWT",
    });
    let xbl: serde_json::Value = agent
        .post("https://user.auth.xboxlive.com/user/authenticate")
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .send(xbl_body.to_string())
        .map_err(|e| format!("Xbox Live authentication failed: {e}"))?
        .into_body()
        .read_json()
        .map_err(|e| format!("bad Xbox Live response: {e}"))?;
    let xbl_token = xbl.get("Token").and_then(|v| v.as_str()).ok_or("Xbox Live token missing")?.to_string();
    let uhs = xbl
        .get("DisplayClaims")
        .and_then(|d| d.get("xui"))
        .and_then(|x| x.as_array())
        .and_then(|a| a.first())
        .and_then(|u| u.get("uhs"))
        .and_then(|v| v.as_str())
        .ok_or("Xbox Live user hash missing")?
        .to_string();
    let _ = tx.send(AuthEvent::Status("Xbox Live OK. Authorising XSTS...".into()));

    // 4. XSTS
    let xsts_body = serde_json::json!({
        "Properties": { "SandboxId": "RETAIL", "UserTokens": [xbl_token] },
        "RelyingParty": "rp://api.minecraftservices.com/",
        "TokenType": "JWT",
    });
    let xsts_resp = agent
        .post("https://xsts.auth.xboxlive.com/xsts/authorize")
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .send(xsts_body.to_string());
    let xsts: serde_json::Value = match xsts_resp {
        Ok(r) => r.into_body().read_json().map_err(|e| format!("bad XSTS response: {e}"))?,
        Err(ureq::Error::StatusCode(code)) => {
            // 401 with an XErr code: typical "no Xbox account" / child account cases.
            return Err(match code {
                401 => "This Microsoft account has no Xbox profile, or it is restricted (child account). Create an Xbox gamertag or check family settings, then try again.".into(),
                other => format!("XSTS authorisation failed (HTTP {other})."),
            });
        }
        Err(e) => return Err(format!("XSTS authorisation failed: {e}")),
    };
    let xsts_token = xsts.get("Token").and_then(|v| v.as_str()).ok_or("XSTS token missing")?.to_string();
    let _ = tx.send(AuthEvent::Status("XSTS OK. Signing in to Minecraft services...".into()));

    // 5. Minecraft login
    let mc_body = serde_json::json!({ "identityToken": format!("XBL3.0 x={uhs};{xsts_token}") });
    let mc_resp = agent
        .post("https://api.minecraftservices.com/authentication/login_with_xbox")
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .send(mc_body.to_string())
        .map_err(|e| format!("Minecraft login failed: {e}"))?;
    let mc: serde_json::Value = mc_resp.into_body().read_json().map_err(|e| format!("bad Minecraft login response: {e}"))?;
    let mc_token = mc.get("access_token").and_then(|v| v.as_str()).ok_or("Minecraft access token missing")?.to_string();

    // 6. Profile (also confirms game ownership)
    let prof_resp = agent
        .get("https://api.minecraftservices.com/minecraft/profile")
        .header("Authorization", &format!("Bearer {mc_token}"))
        .header("Accept", "application/json")
        .call();
    let prof: serde_json::Value = match prof_resp {
        Ok(r) => r.into_body().read_json().map_err(|e| format!("bad profile response: {e}"))?,
        Err(ureq::Error::StatusCode(404)) => {
            return Err("This Microsoft account does not own Minecraft: Java Edition.".into());
        }
        Err(e) => return Err(format!("Fetching the Minecraft profile failed: {e}")),
    };
    let uuid = prof.get("id").and_then(|v| v.as_str()).ok_or("profile id missing")?.to_string();
    let name = prof.get("name").and_then(|v| v.as_str()).ok_or("profile name missing")?.to_string();
    if uuid.len() != 32 {
        return Err("Unexpected Minecraft profile id.".into());
    }
    Ok((mc_token, uuid, name))
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
