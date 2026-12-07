use abootimg_oxide::{binrw::io::Cursor, Header, HeaderV0Versioned};
use anyhow::{anyhow, Context, Result};
use sha1::{Digest, Sha1};
use std::fs;
use std::path::Path;

/// A boot image (`boot`, `init_boot`, `recovery`) split into its header,
/// kernel and ramdisk. Headers v0-v2 also carry a second bootloader, a
/// recovery dtbo and a dtb; those are kept so a rebuilt image preserves the
/// layout the device's own bootloader loads.
pub struct BootImage {
    pub header: Header,
    pub kernel: Vec<u8>,
    pub ramdisk: Vec<u8>,
    pub second: Vec<u8>,
    pub recovery_dtbo: Vec<u8>,
    pub dtb: Vec<u8>,
}

fn section(bytes: &[u8], at: usize, len: u32, what: &str) -> Result<Vec<u8>> {
    let end = at + len as usize;
    bytes.get(at..end).map(<[u8]>::to_vec).ok_or_else(|| anyhow!("{what} runs past the end of the image"))
}

impl BootImage {
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
        BootImage::parse(&bytes).with_context(|| format!("read {}", path.display()))
    }

    /// The image `bytes` hold, as a partition holds it: the image, then
    /// whatever fills the partition after it.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let header = Header::parse(&mut Cursor::new(bytes)).context("header")?;
        let kernel = section(bytes, header.kernel_position(), header.kernel_size(), "kernel")?;
        let ramdisk = section(bytes, header.ramdisk_position(), header.ramdisk_size(), "ramdisk")?;
        let (second, recovery_dtbo, dtb) = match &header {
            Header::V3(_) => (Vec::new(), Vec::new(), Vec::new()),
            Header::V0(h) => {
                let second = section(bytes, h.second_bootloader_position(), h.second_bootloader_size, "second bootloader")?;
                let (recovery_dtbo_size, dtb_size) = match h.versioned {
                    HeaderV0Versioned::V0 => (0, 0),
                    HeaderV0Versioned::V1 { recovery_dtbo_size, .. } => (recovery_dtbo_size, 0),
                    HeaderV0Versioned::V2 { recovery_dtbo_size, dtb_size, .. } => (recovery_dtbo_size, dtb_size),
                };
                let recovery_dtbo = section(bytes, h.recovery_dtbo_position(), recovery_dtbo_size, "recovery dtbo")?;
                let dtb = match h.dtb_position() {
                    Some(pos) if dtb_size > 0 => section(bytes, pos, dtb_size, "dtb")?,
                    _ => Vec::new(),
                };
                (second, recovery_dtbo, dtb)
            }
        };
        Ok(BootImage { header, kernel, ramdisk, second, recovery_dtbo, dtb })
    }

    /// The image with sizes taken from its parts. A version 4 header keeps its
    /// version but carries no boot signature; unlocked bootloaders do not ask
    /// for one. A legacy header keeps its page size, load addresses, command
    /// line and extra sections, so the device's own bootloader still loads it.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        match &self.header {
            Header::V3(h) => {
                let mut header = h.clone();
                header.kernel_size = u32::try_from(self.kernel.len()).context("kernel size")?;
                header.ramdisk_size = u32::try_from(self.ramdisk.len()).context("ramdisk size")?;
                header.v4_signature_size = header.v4_signature_size.map(|_| 0);
                let mut out = Vec::new();
                Header::V3(header).write(&mut out).context("write header")?;
                pad(&mut out);
                out.extend_from_slice(&self.kernel);
                pad(&mut out);
                out.extend_from_slice(&self.ramdisk);
                pad(&mut out);
                Ok(out)
            }
            Header::V0(h) => {
                let mut header = h.clone();
                header.kernel_size = u32::try_from(self.kernel.len()).context("kernel size")?;
                header.ramdisk_size = u32::try_from(self.ramdisk.len()).context("ramdisk size")?;
                header.second_bootloader_size = u32::try_from(self.second.len()).context("second bootloader size")?;
                match &mut header.versioned {
                    HeaderV0Versioned::V0 => {}
                    HeaderV0Versioned::V1 { recovery_dtbo_size, .. } => {
                        *recovery_dtbo_size = u32::try_from(self.recovery_dtbo.len()).context("recovery dtbo size")?;
                    }
                    HeaderV0Versioned::V2 { recovery_dtbo_size, dtb_size, .. } => {
                        *recovery_dtbo_size = u32::try_from(self.recovery_dtbo.len()).context("recovery dtbo size")?;
                        *dtb_size = u32::try_from(self.dtb.len()).context("dtb size")?;
                    }
                }
                // The legacy header carries a SHA1 of the sections, each
                // followed by its size, which the device's bootloader checks
                // before it loads the image; recompute it for the new ramdisk.
                let mut hasher = Sha1::new();
                for part in [&self.kernel, &self.ramdisk, &self.second, &self.recovery_dtbo, &self.dtb] {
                    hasher.update(part);
                    hasher.update(u32::try_from(part.len()).context("section size")?.to_le_bytes());
                }
                let digest = hasher.finalize();
                header.hash_digest = [0u8; 32];
                header.hash_digest[..digest.len()].copy_from_slice(&digest);
                let mut out = Cursor::new(Vec::new());
                let mut kernel = Cursor::new(self.kernel.as_slice());
                let mut ramdisk = Cursor::new(self.ramdisk.as_slice());
                let mut second = Cursor::new(self.second.as_slice());
                let mut recovery_dtbo = Cursor::new(self.recovery_dtbo.as_slice());
                let mut dtb = Cursor::new(self.dtb.as_slice());
                header
                    .full_write(
                        &mut out,
                        Some(&mut kernel),
                        Some(&mut ramdisk),
                        (!self.second.is_empty()).then_some(&mut second),
                        (!self.recovery_dtbo.is_empty()).then_some(&mut recovery_dtbo),
                        (!self.dtb.is_empty()).then_some(&mut dtb),
                    )
                    .context("write legacy image")?;
                let mut out = out.into_inner();
                // full_write's final seek pads a file but does not grow an
                // in-memory buffer; fill the last page here.
                out.resize(out.len().max(header.boot_image_size()), 0);
                Ok(out)
            }
        }
    }
}

fn pad(out: &mut Vec<u8>) {
    out.resize(out.len().div_ceil(4096) * 4096, 0);
}