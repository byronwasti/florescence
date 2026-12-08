use crate::membership_hash::MembershipHash;
use serde::{Deserialize, Serialize};
use simplehash::fnv1a_64;
use uuid::Uuid;

#[derive(
    PartialEq, Eq, PartialOrd, Ord, Debug, Clone, Copy, Serialize, Deserialize, Hash, Default,
)]
pub struct OriginHash(u64);

impl OriginHash {
    pub fn from_uuid(uuid: Uuid) -> Self {
        Self(Self::hash(uuid.as_bytes()))
    }

    pub fn from_uuid_with_offset(uuid: Uuid, offset: u64) -> Self {
        Self(Self::hash(uuid.as_bytes()) + offset)
    }

    fn hash(bytes: &[u8]) -> u64 {
        fnv1a_64(bytes)
    }

    pub fn u64(&self) -> u64 {
        self.0
    }

    pub fn from_u64(val: u64) -> Self {
        Self(val)
    }
}
