use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Monotonically increasing epoch governing revocable execution authority.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct ExecutionEpoch(pub u64);

// Preserve the numeric ExecutionEpoch on legacy status responses.
#[derive(Serialize, Deserialize)]
#[serde(remote = "ExecutionEpoch")]
pub(crate) struct EpochRef(#[serde(with = "crate::decimal")] u64);

/// Provenance attached to an asynchronously proposed control step or review.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProposalOrigin {
    pub session_id: String,
    #[serde(with = "EpochRef")]
    pub epoch: ExecutionEpoch,
    #[serde(with = "crate::decimal")]
    pub generation_id: u64,
    #[serde(with = "crate::decimal")]
    pub turn_id: u64,
}

/// Upper bound for any explicitly requested grant TTL (matches registration timeout).
pub const MAX_GRANT_TTL: Duration = Duration::from_secs(15 * 60);

/// Exclusive foreground controller identity for a desktop session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantOwner {
    Voice,
    Cli,
    Tui,
    Mcp,
    Uplink,
}

impl GrantOwner {
    /// Remote callers (`Mcp`, `Uplink`) never carry local operator privileges.
    pub const fn is_remote(self) -> bool {
        matches!(self, Self::Mcp | Self::Uplink)
    }

    /// Only local direct-user owners may persist durable memory.
    pub const fn can_remember(self) -> bool {
        matches!(self, Self::Cli | Self::Tui | Self::Voice)
    }
}

/// Explicit capability scope bound to a single execution grant lease.
/// No grant scope can elevate permission mode to Full; that requires a local
/// [`crate::control::FullModeToken`].
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum GrantScope {
    /// Read-only observation scope; cannot authorize desktop actuation.
    Observe,
    /// Standard desktop actuation scope, still bound by permission gate and policy.
    #[default]
    Actuate,
}

impl GrantScope {
    pub const fn allows_actuation(self) -> bool {
        matches!(self, Self::Actuate)
    }
}

/// Explicit failure reason when acquiring a scoped execution grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GrantError {
    #[error("Control busy (owned by {0:?})")]
    Busy(GrantOwner),
    #[error("Execution authority is inactive")]
    Inactive,
    #[error("Grant TTL must be greater than zero and at most 15 minutes")]
    InvalidTtl,
    #[error("Grant identifier space exhausted")]
    Exhausted,
}

/// Opaque identifier of a single acquired execution grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GrantId(pub u64);

/// Handle returned when an execution grant is acquired from [`Authority`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrantLease {
    pub id: GrantId,
    pub owner: GrantOwner,
    pub scope: GrantScope,
    pub epoch: ExecutionEpoch,
    pub expires_at: Option<Instant>,
}

#[derive(Clone, Copy, Debug)]
struct Grant {
    id: GrantId,
    owner: GrantOwner,
    scope: GrantScope,
    epoch: ExecutionEpoch,
    expires_at: Option<Instant>,
}

/// Single authoritative arbiter of `ExecutionEpoch` and active execution grants.
#[derive(Debug)]
pub struct Authority {
    epoch: ExecutionEpoch,
    active: bool,
    next_id: u64,
    grant: Option<Grant>,
    // Standalone grant arbiters have no Session. Owner always binds its arbiter.
    binding: Option<super::SurfaceBindingRef>,
    committed: Option<ProposalOrigin>,
}

impl Default for Authority {
    fn default() -> Self {
        Self::new()
    }
}

impl Authority {
    pub fn new() -> Self {
        Self {
            epoch: ExecutionEpoch(1),
            active: true,
            next_id: 1,
            grant: None,
            binding: None,
            committed: None,
        }
    }

    pub fn epoch(&self) -> ExecutionEpoch {
        self.epoch
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    fn clear_expired_or_stale(&mut self, now: Instant) {
        if let Some(grant) = self.grant
            && (!self.active
                || grant.epoch != self.epoch
                || grant.expires_at.is_some_and(|exp| now >= exp))
        {
            self.grant = None;
        }
    }

    /// Returns the active grant owner as of `now`, clearing any expired lease.
    pub fn owner(&mut self, now: Instant) -> Option<GrantOwner> {
        self.clear_expired_or_stale(now);
        self.grant.map(|g| g.owner)
    }

    /// Returns the active grant lease as of `now`, clearing any expired lease.
    pub fn lease_at(&mut self, now: Instant) -> Option<GrantLease> {
        self.clear_expired_or_stale(now);
        self.grant.map(|g| GrantLease {
            id: g.id,
            owner: g.owner,
            scope: g.scope,
            epoch: g.epoch,
            expires_at: g.expires_at,
        })
    }

    pub(super) fn expires_at(&self) -> Option<Instant> {
        self.grant
            .filter(|g| self.active && g.epoch == self.epoch)
            .and_then(|g| g.expires_at)
    }

    /// Non-mutating snapshot of the current owner without updating expiry state.
    pub fn current_owner(&self) -> Option<GrantOwner> {
        self.grant
            .filter(|g| {
                self.active
                    && g.epoch == self.epoch
                    && g.expires_at.is_none_or(|exp| Instant::now() < exp)
            })
            .map(|g| g.owner)
    }

    /// Returns true only when `id` is live, matches `owner`, and grants at least `required` scope.
    pub fn permits_grant(
        &mut self,
        id: GrantId,
        owner: GrantOwner,
        required: GrantScope,
        now: Instant,
    ) -> bool {
        self.clear_expired_or_stale(now);
        id.0 != 0
            && self.grant.is_some_and(|grant| {
                grant.id == id && grant.owner == owner && grant.scope >= required
            })
    }

    fn insert_grant(
        &mut self,
        owner: GrantOwner,
        scope: GrantScope,
        expires_at: Option<Instant>,
    ) -> Result<GrantLease, GrantError> {
        if self.next_id == 0 {
            return Err(GrantError::Exhausted);
        }
        let next_id = self.next_id.checked_add(1).ok_or(GrantError::Exhausted)?;
        let id = GrantId(self.next_id);
        self.next_id = next_id;
        let grant = Grant {
            id,
            owner,
            scope,
            epoch: self.epoch,
            expires_at,
        };
        self.grant = Some(grant);
        Ok(GrantLease {
            id,
            owner,
            scope,
            epoch: self.epoch,
            expires_at,
        })
    }

    /// Acquires a scoped foreground grant when authority is active, unheld, and TTL is valid.
    pub fn try_acquire_scoped(
        &mut self,
        owner: GrantOwner,
        scope: GrantScope,
        ttl: Option<Duration>,
        now: Instant,
    ) -> Result<GrantLease, GrantError> {
        if !self.active {
            return Err(GrantError::Inactive);
        }
        if let Some(holder) = self.owner(now) {
            return Err(GrantError::Busy(holder));
        }
        let expires_at = match ttl {
            None => None,
            Some(dur) if dur.is_zero() || dur > MAX_GRANT_TTL => {
                return Err(GrantError::InvalidTtl);
            }
            Some(dur) => Some(now.checked_add(dur).ok_or(GrantError::InvalidTtl)?),
        };
        self.insert_grant(owner, scope, expires_at)
    }

    /// Acquires the single foreground grant if active and unheld (or expired).
    /// Explicit TTLs are clamped to [`MAX_GRANT_TTL`] and checked against overflow.
    pub fn acquire(
        &mut self,
        owner: GrantOwner,
        ttl: Option<Duration>,
        now: Instant,
    ) -> Result<GrantLease, GrantOwner> {
        if !self.active {
            return Err(owner);
        }
        if let Some(holder) = self.owner(now) {
            return Err(holder);
        }
        let expires_at = ttl.map(|dur| now.checked_add(dur.min(MAX_GRANT_TTL)).unwrap_or(now));
        self.insert_grant(owner, GrantScope::Actuate, expires_at)
            .map_err(|_| owner)
    }

    pub(super) fn bind(&mut self, binding: super::SurfaceBindingRef) {
        self.binding = Some(binding);
        self.committed = None;
    }

    pub(super) fn commit(&mut self, origin: ProposalOrigin) {
        self.committed = Some(origin);
    }

    pub(super) fn retire(&mut self) {
        self.committed = None;
    }

    pub(super) fn bound_to(&self, binding: super::SurfaceBindingRef) -> bool {
        self.binding == Some(binding)
    }

    /// Checks whether an asynchronous proposal remains valid under current authority.
    pub fn permits(&self, origin: &ProposalOrigin) -> bool {
        self.active
            && origin.epoch == self.epoch
            && origin.turn_id != 0
            && (self.binding.is_none() || self.committed.as_ref() == Some(origin))
    }

    /// Immediately invalidates any active grant and bumps `ExecutionEpoch`.
    pub fn revoke(&mut self) -> ExecutionEpoch {
        self.epoch = ExecutionEpoch(self.epoch.0.saturating_add(1));
        self.active = false;
        self.retire();
        self.grant = None;
        self.epoch
    }

    /// Re-enables execution authority on explicit reactivation without restoring prior grants.
    pub fn reactivate(&mut self) -> ExecutionEpoch {
        self.active = true;
        self.epoch
    }

    /// Releases the held grant when `id` matches a live, unexpired, current-epoch grant.
    pub fn release_at(&mut self, id: GrantId, now: Instant) -> bool {
        self.clear_expired_or_stale(now);
        if id.0 != 0 && self.grant.is_some_and(|grant| grant.id == id) {
            self.grant = None;
            true
        } else {
            false
        }
    }

    /// Releases the held grant when `id` matches the active grant as of now.
    pub fn release(&mut self, id: GrantId) -> bool {
        self.release_at(id, Instant::now())
    }

    /// Releases the held grant only when `id` is live and belongs to `owner`.
    pub fn release_for_at(&mut self, owner: GrantOwner, id: GrantId, now: Instant) -> bool {
        self.clear_expired_or_stale(now);
        if id.0 != 0
            && self
                .grant
                .is_some_and(|grant| grant.id == id && grant.owner == owner)
        {
            self.grant = None;
            true
        } else {
            false
        }
    }

    /// Releases the held grant only when `id` is live and belongs to `owner`.
    pub fn release_for(&mut self, owner: GrantOwner, id: GrantId) -> bool {
        self.release_for_at(owner, id, Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhausted_grant_ids_are_never_reused() {
        let mut auth = Authority::new();
        auth.next_id = u64::MAX;
        let now = Instant::now();
        assert_eq!(
            auth.try_acquire_scoped(
                GrantOwner::Cli,
                GrantScope::Actuate,
                Some(Duration::from_secs(5)),
                now
            ),
            Err(GrantError::Exhausted)
        );
        assert!(auth.acquire(GrantOwner::Cli, None, now).is_err());
        assert_eq!(auth.current_owner(), None);
    }

    #[test]
    fn expires_at_ignores_revoked_or_stale_epoch_grants() {
        let mut auth = Authority::new();
        let now = Instant::now();
        let lease = auth
            .try_acquire_scoped(
                GrantOwner::Mcp,
                GrantScope::Observe,
                Some(Duration::from_secs(10)),
                now,
            )
            .unwrap();
        assert_eq!(auth.expires_at(), lease.expires_at);
        auth.epoch = ExecutionEpoch(auth.epoch.0 + 1);
        assert_eq!(auth.expires_at(), None);
    }
}
