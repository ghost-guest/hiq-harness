//! 加入流程：主人签发一次性加入码 → 新设备提交申请 → 主人在桌面核对四位码并同意 →
//! 新设备用申请时拿到的轮询口令取回凭证（只给一次）。
//!
//! 照 `makecindy/cindy` `packages/device-link-relay/src/pairing.ts`：
//! 加入码只存哈希、10 分钟有效、提交一次即作废；申请全部在内存里，中转重启即作废；
//! 设备档案在取回凭证那一刻才写入，避免留下没人持有凭证的设备。

use std::collections::HashMap;

use crate::credentials::{create_secret, create_verify_code, hash_secret};

pub const JOIN_CODE_TTL_MS: i64 = 10 * 60 * 1000;
pub const PAIR_REQUEST_TTL_MS: i64 = 10 * 60 * 1000;
const MAX_ACTIVE_JOIN_CODES: usize = 5;
const MAX_PENDING_REQUESTS: usize = 5;
const SUBMIT_WINDOW_MS: i64 = 10 * 60 * 1000;
const MAX_SUBMITS_PER_SOURCE: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairStatus {
    Pending,
    Approved,
    Rejected,
}

#[derive(Debug, Clone)]
pub struct PairRequest {
    pub request_id: String,
    pub poll_token_hash: String,
    pub device_id: String,
    pub device_name: String,
    pub platform: Option<String>,
    pub app_version: Option<String>,
    pub verify_code: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub status: PairStatus,
}

/// 申请通过后交给调用方的数据：调用方据此写入设备档案并签发凭证。
#[derive(Debug, Clone)]
pub struct AdmittedRequest {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
}

#[derive(Debug, Clone)]
pub enum PollOutcome {
    Pending,
    Expired,
    Rejected,
    Approved(AdmittedRequest),
}

#[derive(Debug)]
pub enum PairingError {
    BadRequest(&'static str),
    Forbidden(&'static str),
    RateLimited(&'static str),
    NotFound(&'static str),
}

impl PairingError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadRequest(_) => "BAD_REQUEST",
            Self::Forbidden(_) => "FORBIDDEN",
            Self::RateLimited(_) => "RATE_LIMITED",
            Self::NotFound(_) => "NOT_FOUND",
        }
    }

    pub fn message(&self) -> &'static str {
        match self {
            Self::BadRequest(message)
            | Self::Forbidden(message)
            | Self::RateLimited(message)
            | Self::NotFound(message) => message,
        }
    }
}

#[derive(Default)]
pub struct Pairing {
    join_codes: HashMap<String, i64>,
    requests: HashMap<String, PairRequest>,
    submits_by_source: HashMap<String, Vec<i64>>,
}

impl Pairing {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_join_code(&mut self, now: i64) -> Result<(String, i64), PairingError> {
        self.expire(now);
        if self.join_codes.len() >= MAX_ACTIVE_JOIN_CODES {
            return Err(PairingError::RateLimited("加入码太多，先用掉或等它们过期"));
        }
        let code = create_secret();
        let expires_at = now + JOIN_CODE_TTL_MS;
        self.join_codes.insert(hash_secret(&code), expires_at);
        Ok((code, expires_at))
    }

    pub fn submit(
        &mut self,
        source: &str,
        code: &str,
        device_id: &str,
        device_name: &str,
        platform: Option<String>,
        app_version: Option<String>,
        now: i64,
    ) -> Result<(String, String, String, i64), PairingError> {
        self.expire(now);
        self.limit_source(source, now)?;
        let device_name =
            normalize_name(device_name).ok_or(PairingError::BadRequest("设备名不合法"))?;
        if device_id.trim().is_empty() || device_id.len() > 128 {
            return Err(PairingError::BadRequest("设备 id 不合法"));
        }
        let code_hash = hash_secret(code);
        match self.join_codes.get(&code_hash) {
            Some(expires_at) if *expires_at >= now => {}
            _ => return Err(PairingError::Forbidden("加入码无效或已过期")),
        }
        let pending = self
            .requests
            .values()
            .filter(|request| request.status == PairStatus::Pending)
            .count();
        if pending >= MAX_PENDING_REQUESTS {
            return Err(PairingError::RateLimited("待批准的申请太多"));
        }
        self.join_codes.remove(&code_hash);
        let poll_token = create_secret();
        let verify_code = create_verify_code();
        let request_id = uuid::Uuid::new_v4().to_string();
        self.requests.insert(
            request_id.clone(),
            PairRequest {
                request_id: request_id.clone(),
                poll_token_hash: hash_secret(&poll_token),
                device_id: device_id.to_string(),
                device_name,
                platform: bounded(platform, 32),
                app_version: bounded(app_version, 64),
                verify_code: verify_code.clone(),
                created_at: now,
                expires_at: now + PAIR_REQUEST_TTL_MS,
                status: PairStatus::Pending,
            },
        );
        Ok((
            request_id,
            poll_token,
            verify_code,
            now + PAIR_REQUEST_TTL_MS,
        ))
    }

    pub fn pending(&mut self, now: i64) -> Vec<serde_json::Value> {
        self.expire(now);
        let mut views: Vec<_> = self
            .requests
            .values()
            .filter(|request| request.status == PairStatus::Pending)
            .map(|request| {
                serde_json::json!({
                    "requestId": request.request_id,
                    "deviceId": request.device_id,
                    "deviceName": request.device_name,
                    "platform": request.platform,
                    "appVersion": request.app_version,
                    "verifyCode": request.verify_code,
                    "createdAt": request.created_at,
                    "expiresAt": request.expires_at,
                })
            })
            .collect();
        views.sort_by_key(|view| {
            view.get("createdAt")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0)
        });
        views
    }

    pub fn decide(
        &mut self,
        request_id: &str,
        approve: bool,
        now: i64,
    ) -> Result<(), PairingError> {
        self.expire(now);
        let Some(request) = self.requests.get_mut(request_id) else {
            return Err(PairingError::NotFound("申请不存在"));
        };
        if request.status != PairStatus::Pending {
            return Err(PairingError::BadRequest("申请已经处理过"));
        }
        request.status = if approve {
            PairStatus::Approved
        } else {
            PairStatus::Rejected
        };
        // 同意后给取回留一个完整有效期。
        request.expires_at = now + PAIR_REQUEST_TTL_MS;
        Ok(())
    }

    /// 轮询申请状态。凭证只在 `Approved` 时由调用方生成一次，随后申请即被删除。
    pub fn poll(&mut self, request_id: &str, poll_token: &str, now: i64) -> PollOutcome {
        self.expire(now);
        let Some(request) = self.requests.get(request_id) else {
            return PollOutcome::Expired;
        };
        if !crate::credentials::constant_time_eq(&hash_secret(poll_token), &request.poll_token_hash)
        {
            return PollOutcome::Expired;
        }
        match request.status {
            PairStatus::Pending => PollOutcome::Pending,
            PairStatus::Rejected => {
                self.requests.remove(request_id);
                PollOutcome::Rejected
            }
            PairStatus::Approved => {
                let request = self.requests.remove(request_id).expect("checked above");
                PollOutcome::Approved(AdmittedRequest {
                    device_id: request.device_id,
                    device_name: request.device_name,
                    platform: request.platform.unwrap_or_default(),
                    app_version: request.app_version.unwrap_or_default(),
                })
            }
        }
    }

    fn limit_source(&mut self, source: &str, now: i64) -> Result<(), PairingError> {
        let mut recent: Vec<i64> = self
            .submits_by_source
            .get(source)
            .map(|times| {
                times
                    .iter()
                    .copied()
                    .filter(|at| now - at < SUBMIT_WINDOW_MS)
                    .collect()
            })
            .unwrap_or_default();
        if recent.len() >= MAX_SUBMITS_PER_SOURCE {
            self.submits_by_source.insert(source.to_string(), recent);
            return Err(PairingError::RateLimited("配对尝试太频繁"));
        }
        recent.push(now);
        self.submits_by_source.insert(source.to_string(), recent);
        Ok(())
    }

    fn expire(&mut self, now: i64) {
        self.join_codes.retain(|_, expires_at| *expires_at >= now);
        self.requests.retain(|_, request| request.expires_at >= now);
        self.submits_by_source
            .retain(|_, times| times.iter().any(|at| now - at < SUBMIT_WINDOW_MS));
    }
}

fn normalize_name(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 60 {
        return None;
    }
    Some(trimmed.to_string())
}

fn bounded(value: Option<String>, max: usize) -> Option<String> {
    value
        .map(|value| value.trim().chars().take(max).collect::<String>())
        .filter(|value: &String| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_700_000_000_000;

    fn submit(pairing: &mut Pairing, code: &str) -> (String, String) {
        let (request_id, poll_token, _, _) = pairing
            .submit(
                "1.2.3.4",
                code,
                "phone-1",
                "iPhone",
                Some("ios".into()),
                Some("1.0".into()),
                NOW,
            )
            .unwrap();
        (request_id, poll_token)
    }

    #[test]
    fn join_code_is_single_use() {
        let mut pairing = Pairing::new();
        let (code, _) = pairing.create_join_code(NOW).unwrap();
        submit(&mut pairing, &code);
        assert!(pairing
            .submit("1.2.3.4", &code, "phone-2", "Pixel", None, None, NOW)
            .is_err());
    }

    #[test]
    fn approval_returns_credential_material_once() {
        let mut pairing = Pairing::new();
        let (code, _) = pairing.create_join_code(NOW).unwrap();
        let (request_id, poll_token) = submit(&mut pairing, &code);
        assert!(matches!(
            pairing.poll(&request_id, &poll_token, NOW),
            PollOutcome::Pending
        ));
        pairing.decide(&request_id, true, NOW).unwrap();
        match pairing.poll(&request_id, &poll_token, NOW) {
            PollOutcome::Approved(admitted) => assert_eq!(admitted.device_id, "phone-1"),
            other => panic!("应通过，实际 {other:?}"),
        }
        assert!(matches!(
            pairing.poll(&request_id, &poll_token, NOW),
            PollOutcome::Expired
        ));
    }

    #[test]
    fn wrong_poll_token_sees_nothing() {
        let mut pairing = Pairing::new();
        let (code, _) = pairing.create_join_code(NOW).unwrap();
        let (request_id, _) = submit(&mut pairing, &code);
        pairing.decide(&request_id, true, NOW).unwrap();
        assert!(matches!(
            pairing.poll(&request_id, "not-the-token", NOW),
            PollOutcome::Expired
        ));
    }

    #[test]
    fn expired_join_code_is_rejected() {
        let mut pairing = Pairing::new();
        let (code, _) = pairing.create_join_code(NOW).unwrap();
        assert!(pairing
            .submit(
                "1.2.3.4",
                &code,
                "phone-1",
                "iPhone",
                None,
                None,
                NOW + JOIN_CODE_TTL_MS + 1
            )
            .is_err());
    }

    #[test]
    fn per_source_submissions_are_limited() {
        let mut pairing = Pairing::new();
        for index in 0..MAX_SUBMITS_PER_SOURCE {
            let (code, _) = pairing.create_join_code(NOW).unwrap();
            let (request_id, poll_token, _, _) = pairing
                .submit(
                    "1.2.3.4",
                    &code,
                    &format!("phone-{index}"),
                    "iPhone",
                    None,
                    None,
                    NOW,
                )
                .unwrap();
            // Keep the pending queue below MAX_PENDING_REQUESTS so this test
            // observes the per-source limiter, not the queue limiter.
            pairing.decide(&request_id, true, NOW).unwrap();
            assert!(matches!(
                pairing.poll(&request_id, &poll_token, NOW),
                PollOutcome::Approved(_)
            ));
        }
        let (code, _) = pairing.create_join_code(NOW).unwrap();
        assert!(matches!(
            pairing.submit("1.2.3.4", &code, "phone-x", "iPhone", None, None, NOW),
            Err(PairingError::RateLimited(_))
        ));
        // 别的来源不受影响。
        assert!(pairing
            .submit("5.6.7.8", &code, "phone-y", "iPhone", None, None, NOW)
            .is_ok());
    }
}
