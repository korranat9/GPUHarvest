use super::*;
use std::cmp::Reverse;
use std::collections::BTreeSet;

impl Snapshot {
    pub fn new(provider: &impl HardwareProvider) -> Self {
        Self {
            revision: 0,
            now_s: 0,
            paused: false,
            policy: Policy::default(),
            devices: provider.devices(),
            leases: BTreeMap::new(),
        }
    }

    /// The returned snapshot is a proposal. A caller can discard it for a dry run.
    pub fn plan(&self, event: &Event, observer: &impl WorkloadObserver) -> Result<Self, Error> {
        let mut next = self.clone();
        next.revision = self.revision.checked_add(1).ok_or(Error::Overflow)?;
        match event {
            Event::Request { request } => {
                if let Some(lease) = self.leases.get(&request.id) {
                    return if lease.request == *request {
                        Ok(self.clone())
                    } else {
                        Err(Error::Conflict)
                    };
                }
                next.admit(request)?;
            }
            Event::Renew {
                id,
                generation,
                ttl_s,
            } => {
                let expires = next.deadline(*ttl_s)?;
                let revision = next.revision;
                let lease = next.current(id, *generation)?;
                if lease.status != Status::Granted {
                    return Err(Error::Stale);
                }
                lease.expires_s = expires;
                lease.generation = revision;
            }
            Event::Release { id, generation } => {
                let revision = next.revision;
                let lease = next.current(id, *generation)?;
                match lease.status {
                    Status::Pending => lease.set(Status::Released, Reason::Cancelled, revision),
                    Status::Granted => {
                        lease.set(Status::Draining, Reason::ReleaseRequested, revision)
                    }
                    _ => return Err(Error::Stale),
                }
            }
            Event::Verify { id, generation } => {
                let revision = next.revision;
                let lease = next.current(id, *generation)?;
                if !matches!(lease.status, Status::Draining | Status::Verifying) {
                    return Err(Error::Stale);
                }
                if !observer.released(lease) {
                    return Err(Error::Unverified);
                }
                lease.set(Status::Released, Reason::Verified, revision);
            }
            Event::Advance { seconds } => {
                next.now_s = next
                    .now_s
                    .checked_add(u64::from(*seconds))
                    .ok_or(Error::Overflow)?;
            }
            Event::Observe { gpu, health } => {
                next.devices.get_mut(gpu).ok_or(Error::Missing)?.health = *health;
            }
            Event::Pause { paused } => next.paused = *paused,
            Event::Configure { policy } => {
                if !(1..=86400).contains(&policy.max_ttl_s)
                    || self
                        .devices
                        .values()
                        .any(|d| d.memory_mib <= policy.reserve_mib)
                    || self.leases.values().any(|l| l.status != Status::Released)
                {
                    return Err(Error::InvalidPolicy);
                }
                next.policy = *policy;
            }
            Event::Restart => {
                for lease in next.leases.values_mut().filter(|l| l.holds_devices()) {
                    lease.set(Status::Verifying, Reason::Restart, next.revision);
                }
            }
        }
        next.schedule();
        Ok(next)
    }

    fn current(&mut self, id: &str, generation: u64) -> Result<&mut Lease, Error> {
        let lease = self.leases.get_mut(id).ok_or(Error::Missing)?;
        if lease.generation != generation {
            return Err(Error::Stale);
        }
        Ok(lease)
    }

    fn deadline(&self, ttl_s: u32) -> Result<u64, Error> {
        if !(1..=self.policy.max_ttl_s).contains(&ttl_s) {
            return Err(Error::InvalidPolicy);
        }
        self.now_s.checked_add(ttl_s.into()).ok_or(Error::Overflow)
    }

    fn admit(&mut self, request: &Request) -> Result<(), Error> {
        let id = &request.id;
        if !(1..=48).contains(&id.len())
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(Error::InvalidId);
        }
        let mut seen = BTreeSet::new();
        if request.gpus.is_empty()
            || request.memory_mib == 0
            || request.gpus.iter().any(|gpu| {
                !seen.insert(gpu)
                    || self.devices.get(gpu).is_none_or(|d| {
                        d.memory_mib.saturating_sub(self.policy.reserve_mib) < request.memory_mib
                    })
            })
        {
            return Err(Error::Capacity);
        }
        self.leases.insert(
            id.clone(),
            Lease {
                request: request.clone(),
                generation: self.revision,
                requested_s: self.now_s,
                expires_s: self.deadline(request.ttl_s)?,
                granted_s: None,
                status: Status::Pending,
                reason: Reason::Queue,
            },
        );
        Ok(())
    }

    fn schedule(&mut self) {
        let rev = self.revision;
        let unsafe_group = |l: &Lease| {
            l.request
                .gpus
                .iter()
                .any(|gpu| self.devices[gpu].health != Health::Ready)
        };
        let mut queue = vec![];
        for (id, lease) in &mut self.leases {
            if lease.expires_s <= self.now_s {
                match lease.status {
                    Status::Pending => lease.set(Status::Released, Reason::Expired, rev),
                    Status::Granted | Status::Draining => {
                        lease.set(Status::Verifying, Reason::Expired, rev)
                    }
                    _ => {}
                }
            }
            if lease.status == Status::Granted && lease.request.profile == Profile::Background {
                if self.paused {
                    lease.set(Status::Draining, Reason::Paused, rev);
                } else if unsafe_group(lease) {
                    lease.set(Status::Draining, Reason::UnsafeDevice, rev);
                }
            }
            if lease.status == Status::Pending {
                queue.push((
                    Reverse(lease.request.profile.priority()),
                    lease.expires_s,
                    lease.requested_s,
                    id.clone(),
                ));
            }
        }
        queue.sort();
        // A waiting group reserves its whole intent, even while another card drains.
        let mut reserved = BTreeSet::new();
        for (_, _, _, id) in queue {
            let candidate = &self.leases[&id];
            let background = candidate.request.profile == Profile::Background;
            let gpus = &candidate.request.gpus;
            let queued = gpus.iter().any(|gpu| reserved.contains(gpu));
            reserved.extend(gpus.iter().cloned());
            let reason = if background && self.paused {
                Reason::Paused
            } else if unsafe_group(candidate) {
                Reason::UnsafeDevice
            } else if queued {
                Reason::Queue
            } else {
                let conflicts: Vec<_> = self
                    .leases
                    .values()
                    .filter(|l| {
                        l.holds_devices() && l.request.gpus.iter().any(|gpu| gpus.contains(gpu))
                    })
                    .collect();
                if conflicts.is_empty() {
                    Reason::Available
                } else if background
                    || conflicts
                        .iter()
                        .any(|l| l.request.profile != Profile::Background)
                {
                    Reason::Protected
                } else {
                    // Only request a drain after checking every member for protected work.
                    let victims: Vec<_> = conflicts
                        .iter()
                        .filter(|l| l.status == Status::Granted)
                        .map(|l| l.request.id.clone())
                        .collect();
                    for victim in victims {
                        self.leases.get_mut(&victim).unwrap().set(
                            Status::Draining,
                            Reason::Reclaim,
                            rev,
                        );
                    }
                    Reason::Reclaim
                }
            };
            let lease = self.leases.get_mut(&id).unwrap();
            if reason == Reason::Available {
                lease.granted_s = Some(self.now_s);
                lease.set(Status::Granted, reason, rev);
            } else {
                lease.reason = reason;
            }
        }
    }
}

impl Lease {
    fn set(&mut self, status: Status, reason: Reason, revision: u64) {
        self.status = status;
        self.reason = reason;
        self.generation = revision;
    }
}
