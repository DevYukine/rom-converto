//! Program facts from an ExeFS: the program ID and ACID key profile of
//! `main.npdm`, the console generation they point to, and the build ID in
//! the NSO header of `main`.

use std::fmt;

use crate::nintendo::nx::error::{NxError, NxResult};
use crate::util::bytes::{u32_le, u64_le};
use crate::util::extent_end;

/// Largest `main.npdm` read; real ones are a few KiB.
pub const MAX_NPDM_SIZE: usize = 1 << 20;
/// Bytes of an NSO header that hold the build ID.
pub const NSO_BUILD_ID_END: usize = 0x60;

/// Console generation a title runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    Switch1,
    Switch2,
}

impl Platform {
    /// Name of the command family that handles this platform.
    pub fn family(self) -> &'static str {
        match self {
            Self::Switch1 => "nx",
            Self::Switch2 => "nx2",
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Switch1 => "Switch 1",
            Self::Switch2 => "Switch 2",
        })
    }
}

/// Signature size of the ACID block, which sets where its magic sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcidProfile {
    /// 2048-bit keys, `ACID` at +0x200 (Switch 1).
    Rsa2048,
    /// 3072-bit keys, `ACID` at +0x300 (Switch 2).
    Rsa3072,
}

/// The fields of a `main.npdm` that identify its program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Npdm {
    pub program_id: u64,
    pub profile: AcidProfile,
}

impl Npdm {
    /// Parses the META header, the ACI0 program ID and the ACID profile,
    /// keeping every read inside the file and the ID inside the ACID
    /// program range.
    ///
    /// # Errors
    ///
    /// [`NxError::InvalidNpdm`] for a missing or out-of-bounds header,
    /// ACI0 or ACID block, an unknown ACID profile, or a program ID of zero
    /// or outside the ACID range.
    pub fn parse(b: &[u8]) -> NxResult<Self> {
        if b.len() < 0x80 || b.len() > MAX_NPDM_SIZE || &b[..4] != b"META" {
            return Err(NxError::InvalidNpdm("no META header"));
        }
        let block = |at: usize| {
            let offset = u64::from(u32_le(b, at));
            let end = extent_end(offset, u64::from(u32_le(b, at + 4)), b.len() as u64)?;
            Some(&b[offset as usize..end as usize])
        };
        let aci = block(0x70)
            .filter(|aci| aci.len() >= 0x18 && &aci[..4] == b"ACI0")
            .ok_or(NxError::InvalidNpdm(
                "ACI0 block is missing or out of bounds",
            ))?;
        let acid = block(0x78).ok_or(NxError::InvalidNpdm("ACID block is out of bounds"))?;
        let (profile, magic) = [(AcidProfile::Rsa2048, 0x200), (AcidProfile::Rsa3072, 0x300)]
            .into_iter()
            .find(|&(_, at)| acid.len() >= at + 0x20 && &acid[at..at + 4] == b"ACID")
            .ok_or(NxError::InvalidNpdm(
                "ACID magic is at neither known profile",
            ))?;
        let program_id = u64_le(aci, 0x10);
        if program_id == 0
            || program_id < u64_le(acid, magic + 0x10)
            || program_id > u64_le(acid, magic + 0x18)
        {
            return Err(NxError::InvalidNpdm(
                "program ID is zero or outside the ACID range",
            ));
        }
        Ok(Self {
            program_id,
            profile,
        })
    }

    /// The platform the program ID range and key profile agree on: 04xx is
    /// Switch 2, 01xx with the 2048-bit profile Switch 1, anything else
    /// unknown.
    pub fn platform(&self) -> Option<Platform> {
        match (self.program_id >> 56, self.profile) {
            (0x04, _) => Some(Platform::Switch2),
            (0x01, AcidProfile::Rsa2048) => Some(Platform::Switch1),
            _ => None,
        }
    }
}

/// The build ID in an NSO header (`NSO0` magic, bytes 0x40..0x60), or
/// `None` for another format, a short header, or an all-zero ID.
pub fn nso_build_id(head: &[u8]) -> Option<[u8; 32]> {
    if head.len() < NSO_BUILD_ID_END || &head[..4] != b"NSO0" {
        return None;
    }
    let id: [u8; 32] = head[0x40..NSO_BUILD_ID_END]
        .try_into()
        .expect("the range is 32 bytes");
    (id != [0; 32]).then_some(id)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const ACI: usize = 0x80;
    const ACID: usize = 0xE0;

    fn put(b: &mut [u8], at: usize, v: &[u8]) {
        b[at..at + v.len()].copy_from_slice(v);
    }

    /// A minimal NPDM that the reference layout accepts, with the ACID
    /// magic at `magic` and `program_id` inside a full ACID range.
    pub(crate) fn npdm(magic: usize, program_id: u64) -> Vec<u8> {
        let acid_len = magic + 0x40 + 0x2C;
        let mut b = vec![0u8; ACID + acid_len];
        put(&mut b, 0, b"META");
        b[0x0C] = 0x03;
        b[0x0E] = 0x2C;
        put(&mut b, 0x1C, &0x10_0000u32.to_le_bytes());
        put(&mut b, 0x70, &(ACI as u32).to_le_bytes());
        put(&mut b, 0x74, &((ACID - ACI) as u32).to_le_bytes());
        put(&mut b, 0x78, &(ACID as u32).to_le_bytes());
        put(&mut b, 0x7C, &(acid_len as u32).to_le_bytes());
        put(&mut b, ACI, b"ACI0");
        put(&mut b, ACI + 0x10, &program_id.to_le_bytes());
        put(&mut b, ACI + 0x20, &0x40u32.to_le_bytes());
        put(&mut b, ACI + 0x24, &0x1Cu32.to_le_bytes());
        b[ACI + 0x40] = 1;
        let acid = ACID + magic;
        put(&mut b, acid, b"ACID");
        put(
            &mut b,
            acid + 4,
            &((acid_len - magic / 2) as u32).to_le_bytes(),
        );
        put(&mut b, acid + 0x18, &u64::MAX.to_le_bytes());
        put(&mut b, acid + 0x20, &((magic + 0x40) as u32).to_le_bytes());
        put(&mut b, acid + 0x24, &0x2Cu32.to_le_bytes());
        b[acid + 0x40] = 1;
        b
    }

    #[test]
    fn parses_both_profiles() {
        let s1 = Npdm::parse(&npdm(0x200, 0x0100_1234_0000_0000)).unwrap();
        let s2 = Npdm::parse(&npdm(0x300, 0x0400_1234_0000_0000)).unwrap();

        assert_eq!(s1.profile, AcidProfile::Rsa2048);
        assert_eq!(s1.program_id, 0x0100_1234_0000_0000);
        assert_eq!(s1.platform(), Some(Platform::Switch1));
        assert_eq!(s2.profile, AcidProfile::Rsa3072);
        assert_eq!(s2.platform(), Some(Platform::Switch2));
    }

    #[test]
    fn platform_needs_range_and_profile_to_agree() {
        let odd = Npdm::parse(&npdm(0x300, 0x0100_1234_0000_0000)).unwrap();
        let other = Npdm::parse(&npdm(0x200, 0x0500_1234_0000_0000)).unwrap();
        let s2_with_old_keys = Npdm::parse(&npdm(0x200, 0x0400_1234_0000_0000)).unwrap();

        assert_eq!(odd.platform(), None);
        assert_eq!(other.platform(), None);
        assert_eq!(s2_with_old_keys.platform(), Some(Platform::Switch2));
    }

    #[test]
    fn rejects_malformed_npdms() {
        let good = npdm(0x200, 0x0100_1234_0000_0000);
        let mut cases: Vec<Vec<u8>> = vec![good[..0x7F].to_vec(), vec![0; MAX_NPDM_SIZE + 1]];
        let mut bad_magic = good.clone();
        bad_magic[0] = b'X';
        cases.push(bad_magic);
        let mut aci_past_end = good.clone();
        aci_past_end[0x70..0x74].copy_from_slice(&u32::MAX.to_le_bytes());
        cases.push(aci_past_end);
        let mut acid_past_end = good.clone();
        acid_past_end[0x7C..0x80].copy_from_slice(&0x1000u32.to_le_bytes());
        cases.push(acid_past_end);
        let mut no_acid = good.clone();
        no_acid[ACID + 0x200] = 0;
        cases.push(no_acid);
        let mut no_aci = good.clone();
        no_aci[ACI] = 0;
        cases.push(no_aci);

        for case in cases {
            assert!(matches!(Npdm::parse(&case), Err(NxError::InvalidNpdm(_))));
        }
    }

    #[test]
    fn rejects_program_ids_outside_the_acid_range() {
        let mut low = npdm(0x300, 0x0400_1234_0000_0000);
        low[ACID + 0x310..ACID + 0x318].copy_from_slice(&0x0400_1234_0000_0001u64.to_le_bytes());
        let mut high = npdm(0x300, 0x0400_1234_0000_0000);
        high[ACID + 0x318..ACID + 0x320].copy_from_slice(&0x0400_0000_0000_0000u64.to_le_bytes());

        for case in [low, high, npdm(0x300, 0)] {
            assert!(Npdm::parse(&case).is_err());
        }
    }

    #[test]
    fn reads_nso_build_ids() {
        let mut head = vec![0u8; 0x100];
        head[..4].copy_from_slice(b"NSO0");
        assert_eq!(nso_build_id(&head), None);
        head[0x40] = 7;
        let mut want = [0u8; 32];
        want[0] = 7;

        assert_eq!(nso_build_id(&head), Some(want));
        assert_eq!(nso_build_id(&head[..0x5F]), None);
        head[0] = b'X';
        assert_eq!(nso_build_id(&head), None);
    }
}
