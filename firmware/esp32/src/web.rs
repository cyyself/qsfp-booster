//! The web interface: one page (web/index.html) and a JSON API behind a
//! password login.
//!
//! * The password is set on the serial console (`web passwd`); until then
//!   the web console is locked. Logins are throttled after a few failures.
//! * A session is a random 128-bit token in an HttpOnly, SameSite=Strict
//!   cookie; every API request that changes something must also carry
//!   `X-Requested-With: qsfp-booster` (a cross-site form cannot).
//! * Plain HTTP: use it on a trusted network.

use std::thread;
use std::time::Duration;

use esp_idf_svc::http::server::{Configuration, EspHttpConnection, EspHttpServer, Request};
use esp_idf_svc::http::Method;
use esp_idf_svc::io::{EspIOError, Write};
use qsfp_core::auth::{self, PasswordHash};
use qsfp_core::fan::{FanConfig, FanStatus};
use qsfp_core::port::PortStatus;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::idf::ota::{self, OtaWriter};
use crate::idf::system::{self, uptime_ms, Heap};
use crate::monitor::MonitorCmd;
use crate::state::{lock, shared};
use crate::wifi::WifiStatus;

type Req<'a, 'b> = Request<&'a mut EspHttpConnection<'b>>;
type HandlerResult = Result<(), EspIOError>;

const INDEX_HTML: &str = include_str!("../web/index.html");
/// The largest JSON request body.
const MAX_BODY: usize = 2048;
const CSRF_HEADER: &str = "X-Requested-With";
const CSRF_VALUE: &str = "qsfp-booster";

fn send(req: Req<'_, '_>, status: u16, content_type: &str, body: &[u8], extra: &[(&str, &str)]) -> HandlerResult {
    let mut headers = vec![("Content-Type", content_type), ("Cache-Control", "no-store"), ("X-Content-Type-Options", "nosniff")];
    headers.extend_from_slice(extra);
    let mut resp = req.into_response(status, None, &headers)?;
    resp.write_all(body)?;
    Ok(())
}

fn send_json(req: Req<'_, '_>, status: u16, body: &impl Serialize, extra: &[(&str, &str)]) -> HandlerResult {
    let json = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    send(req, status, "application/json", &json, extra)
}

fn error(req: Req<'_, '_>, status: u16, message: &str) -> HandlerResult {
    send_json(req, status, &json!({ "error": message }), &[])
}

fn session_cookie(req: &Req<'_, '_>) -> Option<String> {
    req.header("Cookie").and_then(|c| auth::cookie(c, auth::COOKIE)).map(str::to_owned)
}

fn authenticated(req: &Req<'_, '_>) -> bool {
    session_cookie(req).is_some_and(|c| shared().check_session(&c, uptime_ms()))
}

fn same_origin(req: &Req<'_, '_>) -> bool {
    req.header(CSRF_HEADER) == Some(CSRF_VALUE)
}

fn content_len(req: &Req<'_, '_>) -> Option<u64> {
    req.header("Content-Length").and_then(|v| v.trim().parse().ok())
}

fn read_body(req: &mut Req<'_, '_>, max: usize) -> Result<Vec<u8>, String> {
    let len = usize::try_from(content_len(req).unwrap_or(0)).unwrap_or(usize::MAX);
    if len > max {
        return Err("request too large".into());
    }
    let mut body = vec![0u8; len];
    let mut done = 0;
    while done < len {
        match req.read(&mut body[done..]) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) => return Err(format!("read failed ({e})")),
        }
    }
    body.truncate(done);
    Ok(body)
}

fn read_json<T: for<'de> Deserialize<'de>>(req: &mut Req<'_, '_>) -> Result<T, String> {
    let body = read_body(req, MAX_BODY)?;
    serde_json::from_slice(&body).map_err(|e| format!("bad request ({e})"))
}

/// A request that changes something: logged in, and from the page itself.
macro_rules! guard {
    ($req:ident) => {
        if !same_origin(&$req) {
            return error($req, 403, "missing X-Requested-With header");
        }
        if !authenticated(&$req) {
            return error($req, 401, "login required");
        }
    };
}

fn index(req: Req<'_, '_>) -> HandlerResult {
    send(
        req,
        200,
        "text/html; charset=utf-8",
        INDEX_HTML.as_bytes(),
        &[
            (
                "Content-Security-Policy",
                "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; \
                 img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; form-action 'self'",
            ),
            ("X-Frame-Options", "DENY"),
            ("Referrer-Policy", "no-referrer"),
        ],
    )
}

fn session(req: Req<'_, '_>) -> HandlerResult {
    let body = json!({
        "authenticated": authenticated(&req),
        "password_set": shared().password().is_some(),
        "hostname": crate::wifi::hostname(),
        "version": env!("CARGO_PKG_VERSION"),
    });
    send_json(req, 200, &body, &[])
}

fn set_cookie(token: &str) -> String {
    format!("{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}", auth::COOKIE, auth::SESSION_MAX_MS / 1000)
}

fn login(mut req: Req<'_, '_>) -> HandlerResult {
    #[derive(Deserialize)]
    struct Login {
        password: String,
    }
    if !same_origin(&req) {
        return error(req, 403, "missing X-Requested-With header");
    }
    let body: Login = match read_json(&mut req) {
        Ok(b) => b,
        Err(e) => return error(req, 400, &e),
    };
    let now = uptime_ms();
    if let Err(wait) = lock(&shared().throttle).check(now) {
        let body = json!({ "error": format!("too many failed logins: wait {wait} s"), "retry_after_s": wait });
        return send_json(req, 429, &body, &[]);
    }
    let generation = shared().credential_generation();
    let Some(hash) = shared().password() else {
        return error(req, 403, "no password is set: set one on the serial console with 'web passwd'");
    };
    if hash.verify(&body.password) {
        lock(&shared().throttle).succeeded();
        // the password may have been reset on the console during the check
        let Some(token) = shared().issue_session(generation, system::random::<16>(), uptime_ms()) else {
            return error(req, 409, "the password was changed meanwhile: log in again");
        };
        let cookie = set_cookie(&token);
        log::info!("web: login");
        send_json(req, 200, &json!({ "ok": true }), &[("Set-Cookie", &cookie)])
    } else {
        lock(&shared().throttle).failed(now);
        log::warn!("web: failed login");
        error(req, 401, "wrong password")
    }
}

fn logout(req: Req<'_, '_>) -> HandlerResult {
    if !same_origin(&req) {
        return error(req, 403, "missing X-Requested-With header");
    }
    if let Some(c) = session_cookie(&req) {
        shared().end_session(&c);
    }
    let expired = format!("{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0", auth::COOKIE);
    send_json(req, 200, &json!({ "ok": true }), &[("Set-Cookie", &expired)])
}

#[derive(Serialize)]
struct SystemInfo {
    version: &'static str,
    uptime_s: u64,
    heap: Heap,
    reset_reason: &'static str,
    sessions: usize,
}

/// Everything the page shows (serialized straight from the snapshots).
#[derive(Serialize)]
struct StatusBody<'a> {
    ports: &'a [PortStatus],
    fan: &'a Option<FanStatus>,
    wifi: &'a WifiStatus,
    rail_on: bool,
    max_module_power_w: f64,
    system: SystemInfo,
}

fn status(req: Req<'_, '_>) -> HandlerResult {
    if !authenticated(&req) {
        return error(req, 401, "login required");
    }
    let shared = shared();
    let system = SystemInfo {
        version: env!("CARGO_PKG_VERSION"),
        uptime_s: uptime_ms() / 1000,
        heap: system::heap(),
        reset_reason: system::reset_reason(),
        sessions: shared.session_count(),
    };
    let max_module_power_w = shared.settings().max_module_power_w;
    let json = {
        let (ports, fan, wifi) = (lock(&shared.ports), lock(&shared.fan), lock(&shared.wifi));
        serde_json::to_vec(&StatusBody {
            ports: &ports,
            fan: &fan,
            wifi: &wifi,
            rail_on: shared.rail_on.load(std::sync::atomic::Ordering::Relaxed),
            max_module_power_w,
            system,
        })
    };
    let result = match json {
        Ok(json) => send(req, 200, "application/json", &json, &[]),
        Err(e) => error(req, 500, &e.to_string()),
    };
    shared.stack.web.store(system::stack_high_water_mark(), std::sync::atomic::Ordering::Relaxed);
    result
}

/// Apply the fields of `patch` (a JSON object) to the fan settings.
pub fn patch_fan(fan: &FanConfig, patch: &Value) -> Result<FanConfig, String> {
    let Some(fields) = patch.as_object() else { return Err("expected a JSON object".into()) };
    let mut current = serde_json::to_value(fan).map_err(|e| e.to_string())?;
    for (key, value) in fields {
        match current.get_mut(key) {
            Some(slot) => *slot = value.clone(),
            None => return Err(format!("unknown fan setting '{key}'")),
        }
    }
    let new: FanConfig = serde_json::from_value(current).map_err(|e| format!("bad fan setting ({e})"))?;
    new.validate()?;
    Ok(new)
}

fn fan(mut req: Req<'_, '_>) -> HandlerResult {
    guard!(req);
    let patch: Value = match read_json(&mut req) {
        Ok(v) => v,
        Err(e) => return error(req, 400, &e),
    };
    let result = shared().update_settings(|s| {
        s.fan = patch_fan(&s.fan, &patch)?;
        Ok(())
    });
    match result {
        Ok(()) => {
            log::info!("web: fan settings changed");
            send_json(req, 200, &shared().settings().fan, &[])
        }
        Err(e) => error(req, 400, &e),
    }
}

fn port_action(mut req: Req<'_, '_>) -> HandlerResult {
    #[derive(Deserialize)]
    struct Action {
        port: usize,
        action: String,
    }
    guard!(req);
    let a: Action = match read_json(&mut req) {
        Ok(a) => a,
        Err(e) => return error(req, 400, &e),
    };
    if a.port >= crate::board::PORTS.len() {
        return error(req, 400, "no such port");
    }
    match a.action.as_str() {
        "reset" => {
            let _ = shared().monitor.send(MonitorCmd::Reset(a.port));
        }
        "identify" => shared().identify(a.port, uptime_ms()),
        _ => return error(req, 400, "unknown action"),
    }
    send_json(req, 200, &json!({ "ok": true }), &[])
}

fn password(mut req: Req<'_, '_>) -> HandlerResult {
    #[derive(Deserialize)]
    struct Change {
        current: String,
        new: String,
    }
    guard!(req);
    let c: Change = match read_json(&mut req) {
        Ok(c) => c,
        Err(e) => return error(req, 400, &e),
    };
    let generation = shared().credential_generation();
    if !shared().password().is_some_and(|h| h.verify(&c.current)) {
        return error(req, 403, "the current password is wrong");
    }
    if let Err(e) = auth::validate_password(&c.new) {
        return error(req, 400, &e);
    }
    let hash = PasswordHash::new(&c.new, system::random::<16>(), auth::ITERATIONS).encode();
    // every other browser has to log in again; this one gets a new session
    match shared().set_password(Some(hash), Some(generation), Some(system::random::<16>()), uptime_ms()) {
        Ok(token) => {
            log::info!("web: password changed");
            let cookie = set_cookie(&token.unwrap_or_default());
            send_json(req, 200, &json!({ "ok": true }), &[("Set-Cookie", &cookie)])
        }
        Err(e) => error(req, 409, &e),
    }
}

fn restart_soon() {
    let _ = thread::Builder::new().stack_size(2048).spawn(|| {
        thread::sleep(Duration::from_millis(800));
        system::restart();
    });
}

fn reboot(req: Req<'_, '_>) -> HandlerResult {
    guard!(req);
    log::warn!("web: reboot requested");
    send_json(req, 200, &json!({ "ok": true }), &[])?;
    restart_soon();
    Ok(())
}

/// A firmware image (the app .bin) in the request body: checked (ESP32-S3
/// app image header) before anything is erased, written to the other app
/// slot (erasing only what it needs), verified by ESP-IDF and made the one
/// that boots next. The new firmware confirms itself once fan control and
/// the web server run, else the previous one comes back (`main.rs`).
fn ota_upload(mut req: Req<'_, '_>) -> HandlerResult {
    guard!(req);
    let Some(len) = content_len(&req) else { return error(req, 411, "Content-Length required") };
    let slot = system::update_slot_size().unwrap_or(0);
    if len < 1024 || len > slot {
        return error(req, 400, &format!("not a firmware image for this board ({len} bytes, the slot holds {slot})"));
    }
    let result = (|| -> Result<(), String> {
        let mut buf = vec![0u8; 4096];
        // the header first: nothing is erased for a file that is no image
        let mut head = 0;
        while head < ota::HEADER_LEN {
            match req.read(&mut buf[head..]) {
                Ok(0) => break,
                Ok(n) => head += n,
                Err(e) => return Err(format!("upload interrupted ({e})")),
            }
        }
        ota::check_header(&buf[..head])?;
        let size = usize::try_from(len).map_err(|_| "too large".to_owned())?;
        let mut writer = OtaWriter::begin(size).map_err(|e| format!("OTA start failed ({e})"))?;
        writer.write(&buf[..head]).map_err(|e| format!("flash write failed ({e})"))?;
        let mut total = head as u64;
        loop {
            let n = match req.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => return Err(format!("upload interrupted ({e})")),
            };
            writer.write(&buf[..n]).map_err(|e| format!("flash write failed ({e})"))?;
            total += n as u64;
        }
        if total != len {
            return Err(format!("upload incomplete ({total} of {len} bytes)"));
        }
        writer.finish().map_err(|e| format!("image rejected ({e})"))
    })();
    match result {
        Ok(()) => {
            log::warn!("web: firmware updated ({len} bytes), restarting");
            send_json(req, 200, &json!({ "ok": true }), &[])?;
            restart_soon();
            Ok(())
        }
        Err(e) => {
            log::warn!("web: firmware update failed: {e}");
            error(req, 400, &e)
        }
    }
}

pub fn start() -> Result<EspHttpServer<'static>, EspIOError> {
    let config = Configuration {
        stack_size: 12 * 1024,
        max_uri_handlers: 16,
        max_open_sockets: 6,
        lru_purge_enable: true,
        ..Default::default()
    };
    let mut server = EspHttpServer::new(&config)?;
    server.fn_handler("/", Method::Get, index)?;
    server.fn_handler("/api/session", Method::Get, session)?;
    server.fn_handler("/api/login", Method::Post, login)?;
    server.fn_handler("/api/logout", Method::Post, logout)?;
    server.fn_handler("/api/status", Method::Get, status)?;
    server.fn_handler("/api/fan", Method::Post, fan)?;
    server.fn_handler("/api/port", Method::Post, port_action)?;
    server.fn_handler("/api/password", Method::Post, password)?;
    server.fn_handler("/api/reboot", Method::Post, reboot)?;
    server.fn_handler("/api/ota", Method::Post, ota_upload)?;
    Ok(server)
}
