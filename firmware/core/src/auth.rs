//! Web console authentication: the password (PBKDF2-HMAC-SHA256, stored as
//! a PHC-like string), login sessions held in RAM, and a login throttle.
//!
//! The web console is locked until a password is set from the serial
//! console; the serial console can also replace or clear it at any time
//! (that is the "reset").

use hmac::Hmac;
use sha2::Sha256;

/// PBKDF2 iterations for new passwords (about a quarter second on the
/// ESP32-S3).
pub const ITERATIONS: u32 = 10_000;
pub const MIN_PASSWORD_LEN: usize = 8;
pub const MAX_PASSWORD_LEN: usize = 64;
/// A session ends after this long without a request.
pub const SESSION_IDLE_MS: u64 = 8 * 3600 * 1000;
/// ... and this long after the login in any case.
pub const SESSION_MAX_MS: u64 = 7 * 24 * 3600 * 1000;
/// The most sessions at once (the oldest is dropped).
pub const MAX_SESSIONS: usize = 8;
/// Failed logins without delay; after that each failure doubles the wait.
const FREE_FAILURES: u32 = 3;
const MAX_LOCKOUT_MS: u64 = 5 * 60 * 1000;
/// The session cookie.
pub const COOKIE: &str = "qsfp_sid";

/// A stored password: salt, iterations and PBKDF2-HMAC-SHA256 output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordHash {
    pub salt: [u8; 16],
    pub iterations: u32,
    pub hash: [u8; 32],
}

fn derive(password: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2::<Hmac<Sha256>>(password.as_bytes(), salt, iterations, &mut out)
        .expect("HMAC takes any key length");
    out
}

/// Compare without stopping at the first difference.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

impl PasswordHash {
    pub fn new(password: &str, salt: [u8; 16], iterations: u32) -> PasswordHash {
        PasswordHash { salt, iterations, hash: derive(password, &salt, iterations) }
    }

    pub fn verify(&self, password: &str) -> bool {
        constant_time_eq(&derive(password, &self.salt, self.iterations), &self.hash)
    }

    /// "pbkdf2-sha256$<iterations>$<salt hex>$<hash hex>"
    pub fn encode(&self) -> String {
        format!("pbkdf2-sha256${}${}${}", self.iterations, hex(&self.salt), hex(&self.hash))
    }

    pub fn decode(s: &str) -> Option<PasswordHash> {
        let mut parts = s.split('$');
        if parts.next()? != "pbkdf2-sha256" {
            return None;
        }
        let iterations = parts.next()?.parse().ok().filter(|&i| i > 0)?;
        let salt = unhex::<16>(parts.next()?)?;
        let hash = unhex::<32>(parts.next()?)?;
        parts.next().is_none().then_some(PasswordHash { salt, iterations, hash })
    }
}

/// Check a new password: 8-64 printable ASCII characters (spaces allowed,
/// not at the ends).
pub fn validate_password(password: &str) -> Result<(), String> {
    let len = password.chars().count();
    if !(MIN_PASSWORD_LEN..=MAX_PASSWORD_LEN).contains(&len) {
        return Err(format!("the password must have {MIN_PASSWORD_LEN}-{MAX_PASSWORD_LEN} characters"));
    }
    if !password.chars().all(|c| (' '..='~').contains(&c)) {
        return Err("the password must be printable ASCII".into());
    }
    if password.trim() != password {
        return Err("the password must not start or end with a space".into());
    }
    Ok(())
}

struct Session {
    token: [u8; 16],
    created_ms: u64,
    last_ms: u64,
}

/// The logged-in browsers.
#[derive(Default)]
pub struct Sessions {
    sessions: Vec<Session>,
}

impl Sessions {
    pub fn new() -> Sessions {
        Sessions::default()
    }

    fn expire(&mut self, now: u64) {
        self.sessions.retain(|s| {
            now.saturating_sub(s.last_ms) < SESSION_IDLE_MS && now.saturating_sub(s.created_ms) < SESSION_MAX_MS
        });
    }

    /// Start a session with the random `token`: the cookie value.
    pub fn create(&mut self, token: [u8; 16], now: u64) -> String {
        self.expire(now);
        if self.sessions.len() >= MAX_SESSIONS {
            if let Some(oldest) = self.sessions.iter().enumerate().min_by_key(|(_, s)| s.last_ms).map(|(i, _)| i) {
                self.sessions.remove(oldest);
            }
        }
        self.sessions.push(Session { token, created_ms: now, last_ms: now });
        hex(&token)
    }

    /// The session of cookie value `value` is valid (and now used).
    pub fn check(&mut self, value: &str, now: u64) -> bool {
        self.expire(now);
        let Some(token) = unhex::<16>(value) else { return false };
        let mut found = false;
        for s in &mut self.sessions {
            if constant_time_eq(&s.token, &token) {
                s.last_ms = now;
                found = true;
            }
        }
        found
    }

    pub fn remove(&mut self, value: &str) {
        if let Some(token) = unhex::<16>(value) {
            self.sessions.retain(|s| !constant_time_eq(&s.token, &token));
        }
    }

    pub fn clear(&mut self) {
        self.sessions.clear();
    }

    pub fn count(&self) -> usize {
        self.sessions.len()
    }
}

/// Slows down password guessing: after a few failures each one doubles the
/// wait before the next attempt (up to 5 minutes).
#[derive(Default)]
pub struct LoginThrottle {
    failures: u32,
    locked_until_ms: u64,
}

impl LoginThrottle {
    /// Ok, or the seconds until the next attempt may be made.
    pub fn check(&self, now: u64) -> Result<(), u64> {
        if now < self.locked_until_ms {
            Err((self.locked_until_ms - now).div_ceil(1000))
        } else {
            Ok(())
        }
    }

    pub fn failed(&mut self, now: u64) {
        self.failures = self.failures.saturating_add(1);
        if self.failures > FREE_FAILURES {
            let exp = (self.failures - FREE_FAILURES - 1).min(20);
            self.locked_until_ms = now + (1000u64 << exp).min(MAX_LOCKOUT_MS);
        }
    }

    pub fn succeeded(&mut self) {
        *self = LoginThrottle::default();
    }
}

/// The value of cookie `name` in a Cookie header.
pub fn cookie<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header.split(';').map(str::trim).find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k.trim() == name).then(|| v.trim())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_known_answer() {
        // RFC 7914 section 11 / common PBKDF2-HMAC-SHA256 test vector
        let out = derive("passwd", b"salt", 1);
        assert_eq!(hex(&out), "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc");
    }

    #[test]
    fn hash_roundtrip_and_verify() {
        let h = PasswordHash::new("correct horse", [7; 16], 100);
        assert!(h.verify("correct horse"));
        assert!(!h.verify("correct horsE"));
        let s = h.encode();
        assert!(s.starts_with("pbkdf2-sha256$100$0707"));
        assert_eq!(PasswordHash::decode(&s), Some(h));
        assert_eq!(PasswordHash::decode("pbkdf2-sha256$100$00$00"), None);
        assert_eq!(PasswordHash::decode("md5$1$x$y"), None);
    }

    #[test]
    fn password_rules() {
        assert!(validate_password("short").is_err());
        assert!(validate_password("long enough").is_ok());
        assert!(validate_password(" leading space").is_err());
        assert!(validate_password("caf\u{e9} au lait").is_err());
        assert!(validate_password(&"x".repeat(65)).is_err());
    }

    #[test]
    fn sessions() {
        let mut s = Sessions::new();
        let a = s.create([1; 16], 0);
        assert!(s.check(&a, 1000));
        assert!(!s.check("00", 1000));
        assert!(!s.check(&hex(&[2; 16]), 1000));
        // idle expiry
        assert!(!s.check(&a, 1000 + SESSION_IDLE_MS));
        let b = s.create([3; 16], 0);
        s.remove(&b);
        assert!(!s.check(&b, 1));
        for i in 0..20u8 {
            s.create([i; 16], u64::from(i));
        }
        assert_eq!(s.count(), MAX_SESSIONS);
        s.clear();
        assert_eq!(s.count(), 0);
    }

    #[test]
    fn throttle() {
        let mut t = LoginThrottle::default();
        for _ in 0..3 {
            t.failed(0);
            assert!(t.check(0).is_ok());
        }
        t.failed(0);
        assert_eq!(t.check(0), Err(1));
        t.failed(0);
        assert_eq!(t.check(0), Err(2));
        assert!(t.check(2000).is_ok());
        for _ in 0..30 {
            t.failed(0);
        }
        assert_eq!(t.check(0), Err(300));
        t.succeeded();
        assert!(t.check(0).is_ok());
    }

    #[test]
    fn cookies() {
        let h = "theme=dark; qsfp_sid=abcd ; other=1";
        assert_eq!(cookie(h, COOKIE), Some("abcd"));
        assert_eq!(cookie(h, "missing"), None);
        assert_eq!(cookie("", COOKIE), None);
    }
}
