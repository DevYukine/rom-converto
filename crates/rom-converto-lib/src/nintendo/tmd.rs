//! The console a Nintendo TMD belongs to, read from its header.

use crate::nintendo::ctr::models::signature::SignatureType;
use anyhow::Result;
use binrw::BinRead;
use std::io::Read;
use std::path::Path;

/// The console a CDN title is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    Ctr,
    Wup,
    Rvl,
}

impl Platform {
    /// The platform of a title ID, by its high 16 bits, or its high 32 for
    /// the Wii and vWii system titles.
    pub(crate) fn of(title_id: u64) -> Option<Self> {
        match (title_id >> 48, title_id >> 32) {
            (0x0004, _) => Some(Self::Ctr),
            (0x0005, _) => Some(Self::Wup),
            (0x0001, _) | (_, 0x0000_0001 | 0x0000_0007) => Some(Self::Rvl),
            _ => None,
        }
    }
}

/// The platform, title ID, and title version of the TMD at `path`, from its
/// header, read before anything else so each platform parses only its own
/// TMDs. `None` for a title of another console.
///
/// # Errors
/// Errors when the TMD cannot be read or has an unknown signature type.
pub(crate) fn tmd_platform(path: &Path) -> Result<Option<(Platform, u64, u16)>> {
    let mut reader = std::io::BufReader::new(std::fs::File::open(path)?);
    let signature = SignatureType::read_be(&mut reader)
        .map_err(|err| anyhow::anyhow!("malformed TMD: {err}"))?;
    // A 0x40-byte issuer and 12 bytes of versions open the header.
    let skip = signature.signature_size() + signature.padding_size() + 0x4C;
    reader.seek_relative(skip as i64)?;
    let mut title_id = [0; 8];
    reader.read_exact(&mut title_id)?;
    let title_id = u64::from_be_bytes(title_id);
    let Some(platform) = Platform::of(title_id) else {
        return Ok(None);
    };
    // The title version sits at 0x9C in the header, the title ID ended at 0x54.
    reader.seek_relative(0x48)?;
    let mut version = [0; 2];
    reader.read_exact(&mut version)?;
    Ok(Some((platform, title_id, u16::from_be_bytes(version))))
}
