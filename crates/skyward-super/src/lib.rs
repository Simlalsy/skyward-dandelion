//! The phone's partition table, and what resizing `super` does to it.
//!
//! The disk holds a GUID partition table: a protective MBR, a primary header
//! at LBA 1 with 128 entries at LBA 2, and a copy of both at the end of the
//! disk. `super` sits between the two copies with its logical partitions
//! inside it, and the partitions after it — `vbmeta`, `cache`, `userdata` —
//! are laid back to back, so making `super` longer means moving those three
//! along and giving `userdata` the room they no longer take.
//!
//! Everything here works on bytes, so the arithmetic and the checksums are
//! tested on a computer; what reads and writes the disk is on the phone.

use std::sync::OnceLock;

pub const SECTOR: u64 = 512;
pub const SECTORS_PER_MIB: u64 = 1024 * 1024 / SECTOR;
/// The least a phone may be left with for user data.
pub const LEAST_USERDATA: u64 = 8 * 1024 * 1024 * 1024;
/// The room super had when the phone left the factory, as the stock ROM's
/// own two records of it say: its `super.img` is a sparse image of
/// 1,179,648 blocks of 4 KiB, and the scatter file gives the partition
/// `0x120000000` bytes — both 4,831,838,208, or four and a half gigabytes.
/// The scatter's `vbmeta` address is this start plus that much room, which
/// is what makes the two agree rather than nearly agree.
///
/// This is the value for the 128 GB build of the family, the one it was
/// measured on. The phone maker lays the partitions out again for other
/// storage sizes, so a build that does gives its own figure in the device
/// configuration's `[super] stock`, which `set_stock` takes before the
/// page is drawn.
pub const STOCK_SUPER_BYTES: u64 = 4_831_838_208;

/// The factory room the device's configuration gave, where it gave one.
static STOCK: OnceLock<u64> = OnceLock::new();

/// Sets the room super had when the phone left the factory, as the device's
/// own configuration gives it: only the build the recovery was measured on
/// has its factory size known without being told.
pub fn set_stock(bytes: u64) {
    let _ = STOCK.set(bytes);
}

/// The room super had when the phone left the factory: what the device's
/// configuration gives, or what the build this recovery was written for
/// came with.
pub fn stock() -> u64 {
    STOCK.get().copied().unwrap_or(STOCK_SUPER_BYTES)
}

const SIGNATURE: &[u8; 8] = b"EFI PART";
const NAMES: [&str; 5] = ["super", "vbmeta", "cache", "userdata", "otp"];

/// One partition: where it starts and ends, in sectors, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub index: usize,
    pub name: String,
    pub first: u64,
    pub last: u64,
}

impl Entry {
    pub fn sectors(&self) -> u64 {
        self.last - self.first + 1
    }

    pub fn bytes(&self) -> u64 {
        self.sectors() * SECTOR
    }
}

/// A table as it was read: both copies, entry for entry the same.
#[derive(Debug, Clone)]
pub struct Table {
    primary: Vec<u8>,
    entries: Vec<u8>,
    backup: Vec<u8>,
    backup_entries: Vec<u8>,
    alt_lba: u64,
    entries_lba: u64,
    backup_entries_lba: u64,
    entry_count: usize,
    entry_size: usize,
}

/// What to write where, once the table has been changed.
#[derive(Debug, Clone)]
pub struct Sealed {
    /// The sector the primary header goes to, and its bytes.
    pub primary_at: u64,
    pub primary: Vec<u8>,
    /// The sector the entries go to, and their bytes.
    pub entries_at: u64,
    pub entries: Vec<u8>,
    /// The last sector, where the copy of the header goes, and its bytes.
    pub backup_at: u64,
    pub backup: Vec<u8>,
    /// The sectors before it, where the copy of the entries goes.
    pub backup_entries_at: u64,
    pub backup_entries: Vec<u8>,
}

fn be_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn be_u64(bytes: &[u8], at: usize) -> u64 {
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(raw)
}

fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// CRC-32 as the table checks its own headers and entries, the polynomial
/// the firmware and `sgdisk` use.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

impl Table {
    /// Reads a table from the four buffers a phone's disk gives: the primary
    /// header and entries, and the copies at the end of the disk.
    pub fn parse(primary: &[u8], entries: &[u8], backup: &[u8], backup_entries: &[u8]) -> Result<Self, String> {
        if primary.len() < 92 || &primary[..8] != SIGNATURE {
            return Err("the primary header does not begin EFI PART".into());
        }
        if backup.len() < 92 || &backup[..8] != SIGNATURE {
            return Err("the header at the end of the disk does not begin EFI PART".into());
        }
        let entry_count = be_u32(primary, 80) as usize;
        let entry_size = be_u32(primary, 84) as usize;
        if entry_count == 0 || entry_count > 4096 || entry_size < 128 {
            return Err(format!("a table of {entry_count} entries of {entry_size} bytes is not one this phone has"));
        }
        if entries.len() < entry_count * entry_size || backup_entries.len() < entry_count * entry_size {
            return Err("the entries are shorter than the header says".into());
        }
        let alt_lba = be_u64(primary, 32);
        let entries_lba = be_u64(primary, 72);
        let backup_entries_lba = be_u64(backup, 72);
        if alt_lba <= entries_lba || backup_entries_lba >= alt_lba {
            return Err("the copies of the table are not where the headers say".into());
        }
        if be_u64(backup, 24) != alt_lba {
            return Err("the header at the end of the disk does not belong there".into());
        }
        Ok(Table {
            primary: primary.to_vec(),
            entries: entries.to_vec(),
            backup: backup.to_vec(),
            backup_entries: backup_entries.to_vec(),
            alt_lba,
            entries_lba,
            backup_entries_lba,
            entry_count,
            entry_size,
        })
    }

    fn name_at(&self, index: usize) -> String {
        let at = index * self.entry_size + 56;
        let raw = &self.entries[at..at + 72];
        let units: Vec<u16> = raw.chunks(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
        String::from_utf16_lossy(&units[..end])
    }

    /// The partitions the entry table holds, by name, in the order it holds
    /// them; an empty entry is no partition.
    pub fn entries(&self) -> Vec<Entry> {
        (0..self.entry_count)
            .filter_map(|index| {
                let at = index * self.entry_size;
                let guid = &self.entries[at..at + 16];
                if guid.iter().all(|&byte| byte == 0) {
                    return None;
                }
                Some(Entry {
                    index,
                    name: self.name_at(index),
                    first: be_u64(&self.entries, at + 32),
                    last: be_u64(&self.entries, at + 40),
                })
            })
            .collect()
    }

    pub fn find(&self, name: &str) -> Option<Entry> {
        self.entries().into_iter().find(|entry| entry.name == name)
    }

    /// Moves the entry named `index` to the sectors asked, in both copies.
    pub fn set_range(&mut self, index: usize, first: u64, last: u64) {
        let at = index * self.entry_size;
        for copy in [&mut self.entries, &mut self.backup_entries] {
            put_u64(copy, at + 32, first);
            put_u64(copy, at + 40, last);
        }
    }

    /// The headers with their checksums made again, and where each of the
    /// four pieces goes.
    pub fn sealed(&self) -> Sealed {
        let entries = self.entries.clone();
        let backup_entries = self.backup_entries.clone();
        let table_crc = crc32(&entries);
        let mut primary = self.primary.clone();
        let mut backup = self.backup.clone();
        for header in [&mut primary, &mut backup] {
            let header_size = be_u32(header, 12) as usize;
            let header_size = header_size.clamp(92, header.len());
            put_u32(header, 88, table_crc);
            put_u32(header, 16, 0);
            let sum = crc32(&header[..header_size]);
            put_u32(header, 16, sum);
        }
        Sealed {
            primary_at: 1,
            primary,
            entries_at: self.entries_lba,
            entries,
            backup_at: self.alt_lba,
            backup,
            backup_entries_at: self.backup_entries_lba,
            backup_entries,
        }
    }
}

/// What moving `super` does to the partitions behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub super_first: u64,
    pub super_last: u64,
    /// Where `vbmeta` is now, and where it goes; its contents move with it.
    pub vbmeta_from: u64,
    pub vbmeta_first: u64,
    pub vbmeta_last: u64,
    pub cache_first: u64,
    pub cache_last: u64,
    pub userdata_first: u64,
    pub userdata_last: u64,
}

impl Plan {
    pub fn super_bytes(&self) -> u64 {
        (self.super_last - self.super_first + 1) * SECTOR
    }

    /// The sectors of `vbmeta` whose bytes are to be copied.
    pub fn vbmeta_sectors(&self) -> u64 {
        self.vbmeta_last - self.vbmeta_first + 1
    }

    /// Whether the table holds exactly the ranges this plan names — the
    /// check that a kept table and the table on the phone are the same
    /// layout, at two sizes.
    pub fn matches(&self, table: &Table) -> bool {
        let (Some(super_entry), Some(vbmeta), Some(cache), Some(userdata)) = (
            table.find("super"),
            table.find("vbmeta"),
            table.find("cache"),
            table.find("userdata"),
        ) else {
            return false;
        };
        (super_entry.first, super_entry.last) == (self.super_first, self.super_last)
            && (vbmeta.first, vbmeta.last) == (self.vbmeta_first, self.vbmeta_last)
            && (cache.first, cache.last) == (self.cache_first, self.cache_last)
            && (userdata.first, userdata.last) == (self.userdata_first, self.userdata_last)
    }
}

/// Why a size cannot be made: the page says each of these in whatever
/// language it speaks, so they are named here rather than written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Not a whole number of megabytes.
    NotWholeMegabytes(u64),
    /// Less room than the metadata already records for the logical
    /// partitions.
    BelowRecorded { asked: u64, recorded: u64 },
    /// One of the partitions this moves is not in the table.
    MissingPartition(&'static str),
    /// The five are not laid back to back, so moving them would leave a
    /// gap or take somebody else's room.
    NotBackToBack,
    /// No room between cache and otp for userdata to have any at all.
    NoRoom,
    /// Room for userdata, but less than this recovery goes below.
    UserdataTooSmall { left: u64, least: u64 },
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NotWholeMegabytes(target) => write!(f, "the size asked for ({target} bytes) is not a whole number of megabytes"),
            Refused::BelowRecorded { asked, recorded } => write!(
                f,
                "{} is less room than super already records ({}), and its logical partitions would not fit",
                megabyte(*asked),
                megabyte(*recorded)
            ),
            Refused::MissingPartition(name) => write!(f, "the table has no partition called {name}"),
            Refused::NotBackToBack => write!(f, "super, vbmeta, cache, userdata and otp are not laid back to back"),
            Refused::NoRoom => write!(f, "there would be no room left between cache and otp"),
            Refused::UserdataTooSmall { left, least } => write!(
                f,
                "{} would be left for userdata, under the {} this recovery will not go below",
                megabyte(*left),
                megabyte(*least)
            ),
        }
    }
}

/// The plan that makes `super` `target` bytes long, given what the phone
/// holds now.
///
/// Refuses rather than guesses: the partitions must be the ones expected,
/// laid back to back, the new size must be a whole number of megabytes and
/// not smaller than what `super`'s metadata already records as its own
/// (`floor`, the room the logical partitions were made for), and `userdata`
/// must keep at least [`LEAST_USERDATA`].
pub fn plan(table: &Table, target: u64, floor: u64) -> Result<Plan, Refused> {
    if !target.is_multiple_of(SECTOR) || !target.is_multiple_of(1024 * 1024) {
        return Err(Refused::NotWholeMegabytes(target));
    }
    if target < floor {
        return Err(Refused::BelowRecorded { asked: target, recorded: floor });
    }
    let mut found = Vec::new();
    for name in NAMES {
        match table.find(name) {
            Some(entry) => found.push(entry),
            None => return Err(Refused::MissingPartition(name)),
        }
    }
    let [super_entry, vbmeta, cache, userdata, otp] = <[Entry; 5]>::try_from(found).expect("five names asked for");
    if vbmeta.first != super_entry.last + 1 || cache.first != vbmeta.last + 1 || userdata.first != cache.last + 1 || otp.first != userdata.last + 1 {
        return Err(Refused::NotBackToBack);
    }
    let sectors = target / SECTOR;
    let super_last = super_entry.first + sectors - 1;
    let vbmeta_first = super_last + 1;
    let vbmeta_last = vbmeta_first + vbmeta.sectors() - 1;
    let cache_first = vbmeta_last + 1;
    let cache_last = cache_first + cache.sectors() - 1;
    let userdata_first = cache_last + 1;
    let userdata_last = otp.first - 1;
    if userdata_first > userdata_last {
        return Err(Refused::NoRoom);
    }
    let left = (userdata_last - userdata_first + 1) * SECTOR;
    if left < LEAST_USERDATA {
        return Err(Refused::UserdataTooSmall { left, least: LEAST_USERDATA });
    }
    Ok(Plan {
        super_first: super_entry.first,
        super_last,
        vbmeta_from: vbmeta.first,
        vbmeta_first,
        vbmeta_last,
        cache_first,
        cache_last,
        userdata_first,
        userdata_last,
    })
}

/// A size as the pages say it: whole gigabytes where it divides so, and
/// megabytes under a gigabyte.
pub fn megabyte(bytes: u64) -> String {
    let mib = bytes / (1024 * 1024);
    if mib.is_multiple_of(1024) {
        format!("{} GiB", mib / 1024)
    } else {
        format!("{mib} MiB")
    }
}

/// A size in gigabytes to two decimals, which is how the super page reads
/// and takes it: the phone's own "24 GB" is 24 GiB, and a hundredth of it
/// is about ten megabytes.
pub fn gigabyte(bytes: u64) -> String {
    format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

/// What a resize keeps of the table it replaces, so that it can be put
/// back: the four pieces of the table, the size super's metadata recorded
/// then, and vbmeta's bytes, which have to travel back with it.
///
/// The pieces are what the table holds, not a description of it: putting it
/// back is writing these bytes where they came from. The whole block is
/// checksummed, so a half-written or foreign block is refused rather than
/// written.
#[derive(Debug, Clone)]
pub struct Kept {
    pub table: Table,
    pub recorded: u64,
    pub vbmeta: Vec<u8>,
}

const KEPT_MAGIC: &[u8; 8] = b"SKYWRDTB";
const KEPT_VERSION: u32 = 1;
const KEPT_HEAD: usize = 48;

/// Whether these bytes are the beginning of a kept table.
pub fn kept_starts(bytes: &[u8]) -> bool {
    bytes.len() >= KEPT_MAGIC.len() && &bytes[..KEPT_MAGIC.len()] == KEPT_MAGIC
}

pub fn kept_length(bytes: &[u8]) -> Result<usize, String> {
    if bytes.len() < KEPT_HEAD + 4 {
        return Err("the kept table is shorter than its own header".into());
    }
    let mut at = KEPT_HEAD;
    for piece in 0..5 {
        at += be_u32(bytes, 24 + piece * 4) as usize;
    }
    Ok(at + 4)
}

impl Kept {
    /// The block to write where the resize does not erase.
    pub fn bytes(&self) -> Vec<u8> {
        let sealed = self.table.sealed();
        let pieces: [&[u8]; 5] = [&sealed.primary, &sealed.entries, &sealed.backup, &sealed.backup_entries, &self.vbmeta];
        let mut out = Vec::with_capacity(KEPT_HEAD + 4 + pieces.iter().map(|piece| piece.len()).sum::<usize>());
        out.extend_from_slice(KEPT_MAGIC);
        out.extend_from_slice(&KEPT_VERSION.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&self.recorded.to_le_bytes());
        for piece in pieces {
            out.extend_from_slice(&u32::try_from(piece.len()).expect("a piece shorter than 4 GiB").to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        for piece in pieces {
            out.extend_from_slice(piece);
        }
        let sum = crc32(&out);
        out.extend_from_slice(&sum.to_le_bytes());
        out
    }

    /// The block as it was written, refused unless every byte checks out.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let len = kept_length(bytes)?;
        if len > bytes.len() {
            return Err(format!("the kept table says it is {len} bytes and {} were read", bytes.len()));
        }
        let bytes = &bytes[..len];
        if &bytes[..8] != KEPT_MAGIC {
            return Err("what is kept does not begin with a kept table".into());
        }
        let version = be_u32(bytes, 8);
        if version != KEPT_VERSION {
            return Err(format!("the kept table is of version {version}"));
        }
        let body = len - 4;
        if crc32(&bytes[..body]) != be_u32(bytes, body) {
            return Err("the kept table does not match its checksum".into());
        }
        let mut pieces = Vec::new();
        let mut at = KEPT_HEAD;
        for piece in 0..5 {
            let size = be_u32(bytes, 24 + piece * 4) as usize;
            if at + size > body {
                return Err("the kept table says more than it holds".into());
            }
            pieces.push(bytes[at..at + size].to_vec());
            at += size;
        }
        if at != body {
            return Err("the kept table holds more than it says".into());
        }
        let table = Table::parse(&pieces[0], &pieces[1], &pieces[2], &pieces[3])?;
        let sealed = table.sealed();
        if sealed.primary != pieces[0] || sealed.entries != pieces[1] || sealed.backup != pieces[2] || sealed.backup_entries != pieces[3] {
            return Err("the kept table's checksums do not fit what it holds".into());
        }
        Ok(Kept { table, recorded: be_u64(bytes, 16), vbmeta: pieces[4].clone() })
    }
}

/// The liblp metadata super keeps at its start, and the size it records.
///
/// `super` can be made longer at the partition table's level while the
/// metadata inside it still records the room the logical partitions were
/// made for; flashing a system that needs the extra room then fails with
/// "Not enough free space to expand partition". The size is recorded once
/// per copy — slot 0 and 1, primary and backup — and each copy checks itself
/// with two SHA-256 sums, so a repair rewrites the eight bytes and both sums
/// in every copy that reads back as liblp.
pub const SUPER_RESERVED: usize = 4096;
const GEOMETRY_AT: usize = SUPER_RESERVED;
const METADATA_AT: u64 = 12288;
const GEOMETRY_MAGIC: u32 = 0x616c_4467;
const HEADER_MAGIC: u32 = 0x414C_5030;

/// What super's own metadata says its size is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    pub bytes: u64,
    pub copies: usize,
}

struct Geometry {
    max: usize,
    slots: usize,
}

fn geometry(block: &[u8]) -> Result<Geometry, String> {
    let at = GEOMETRY_AT;
    if block.len() < at + 52 {
        return Err("super is too short to hold its geometry".into());
    }
    if be_u32(block, at) != GEOMETRY_MAGIC {
        return Err("super does not begin with liblp geometry".into());
    }
    let size = be_u32(block, at + 4) as usize;
    if !(52..=128).contains(&size) {
        return Err(format!("the geometry says it is {size} bytes long"));
    }
    let max = be_u32(block, at + 40) as usize;
    let slots = be_u32(block, at + 44) as usize;
    if !(4096..=16 * 1024 * 1024).contains(&max) {
        return Err(format!("the geometry says a copy of the metadata is {max} bytes"));
    }
    if slots == 0 || slots > 8 {
        return Err(format!("the geometry says there are {slots} slots"));
    }
    Ok(Geometry { max, slots })
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

/// One metadata copy, as read.
struct Copy {
    at: u64,
    header: Vec<u8>,
    tables: Vec<u8>,
    devices: Vec<(usize, String, u64)>,
}

fn copy_at(block: &[u8], geometry: &Geometry, at: u64) -> Result<Copy, String> {
    let start = at as usize;
    if start + 128 > block.len() {
        return Err(format!("the copy at {at} is past what was read"));
    }
    if be_u32(block, start) != HEADER_MAGIC {
        return Err(format!("the copy at {at} does not begin with a liblp header"));
    }
    let header_size = be_u32(block, start + 8) as usize;
    let tables_size = be_u32(block, start + 44) as usize;
    if header_size != 128 || tables_size == 0 || tables_size + 128 > geometry.max {
        return Err(format!("the copy at {at} has a header of {header_size} and tables of {tables_size}"));
    }
    let end = start + header_size + tables_size;
    if end > block.len() {
        return Err(format!("the copy at {at} is past what was read"));
    }
    let header = block[start..start + header_size].to_vec();
    let tables = block[start + header_size..end].to_vec();
    if sha256(&tables) != header[48..80] {
        return Err(format!("the tables at {at} do not match their checksum"));
    }
    let mut zeroed = header.clone();
    zeroed[12..44].copy_from_slice(&[0; 32]);
    if sha256(&zeroed) != header[12..44] {
        return Err(format!("the header at {at} does not match its checksum"));
    }
    let devices_at = be_u32(&header, 116) as usize;
    let devices_num = be_u32(&header, 120) as usize;
    let devices_size = be_u32(&header, 124) as usize;
    if devices_num == 0 || devices_size < 64 || devices_at + devices_num * devices_size > tables.len() {
        return Err(format!("the copy at {at} describes {devices_num} block devices of {devices_size} bytes"));
    }
    let mut devices = Vec::new();
    for i in 0..devices_num {
        let entry = devices_at + i * devices_size;
        let size = u64::from_le_bytes(tables[entry + 16..entry + 24].try_into().expect("8 bytes"));
        let name = String::from_utf8_lossy(&tables[entry + 24..entry + 60]).trim_end_matches('\0').to_string();
        devices.push((entry, name, size));
    }
    Ok(Copy { at, header, tables, devices })
}

fn copy_offsets(geometry: &Geometry) -> impl Iterator<Item = u64> + '_ {
    (0..geometry.slots).flat_map(move |slot| {
        (0..2u64).map(move |kind| METADATA_AT + (slot * 2 * geometry.max) as u64 + kind * geometry.max as u64)
    })
}

/// What the metadata copies say super's size is, refusing when they
/// disagree or none reads back as liblp.
pub fn liblp_recorded(block: &[u8]) -> Result<Recorded, String> {
    let geometry = geometry(block)?;
    let mut sizes = Vec::new();
    let mut copies = 0;
    for at in copy_offsets(&geometry) {
        let Ok(copy) = copy_at(block, &geometry, at) else {
            continue;
        };
        copies += 1;
        match copy.devices.iter().find(|(_, name, _)| name == "super") {
            Some((_, _, size)) => sizes.push(*size),
            None => return Err(format!("the copy at {at} names no block device called super")),
        }
    }
    if copies == 0 {
        return Err("no metadata copy reads back as liblp".into());
    }
    let first = sizes[0];
    if let Some(&other) = sizes.iter().find(|&&size| size != first) {
        return Err(format!("the metadata copies disagree: {first} against {other}"));
    }
    Ok(Recorded { bytes: first, copies })
}

/// What has to be written where: an offset in super, and the bytes.
pub type Writes = Vec<(u64, Vec<u8>)>;

/// The bytes that make every readable metadata copy record `size`, as
/// (offset in super, bytes) pairs.
pub fn liblp_repointed(block: &[u8], size: u64) -> Result<(Recorded, Writes), String> {
    let geometry = geometry(block)?;
    let recorded = liblp_recorded(block)?;
    let mut writes = Vec::new();
    for at in copy_offsets(&geometry) {
        let Ok(mut copy) = copy_at(block, &geometry, at) else {
            continue;
        };
        let Some((entry, _, _)) = copy.devices.iter().find(|(_, name, _)| name == "super").map(|(entry, name, size)| (*entry, name.clone(), *size)) else {
            continue;
        };
        copy.tables[entry + 16..entry + 24].copy_from_slice(&size.to_le_bytes());
        let table_sum = sha256(&copy.tables);
        copy.header[48..80].copy_from_slice(&table_sum);
        copy.header[12..44].copy_from_slice(&[0; 32]);
        let header_sum = sha256(&copy.header);
        copy.header[12..44].copy_from_slice(&header_sum);
        writes.push((copy.at, copy.header));
        writes.push((copy.at + 128, copy.tables));
    }
    if writes.is_empty() {
        return Err("no metadata copy could be read to write".into());
    }
    Ok((recorded, writes))
}

/// What the page offers to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Write the size the partition really has into super's metadata.
    Record,
    /// Make super this many megabytes long, moving what follows it.
    Resize(u32),
}

/// What the phone holds now: the room super has, and the room its own
/// metadata records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    pub real: u64,
    pub recorded: u64,
    /// How many metadata copies read back.
    pub copies: usize,
    /// The room userdata has: what a resize takes its extra from.
    pub userdata: u64,
    /// Whether the table a resize replaced is on the phone to go back to.
    pub kept: bool,
}

pub fn bytes_of_mib(mib: u32) -> u64 {
    mib as u64 * 1024 * 1024
}

/// A step of the work on super, named rather than written so the page can
/// say it in whichever language it speaks. [`Display`](std::fmt::Display)
/// writes it in English, for the phone's own log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Reading the table the phone holds, before anything is changed.
    Starting,
    /// Writing `bytes` into `copies` metadata copies.
    Metadata { bytes: u64, copies: usize },
    /// Making super `bytes` long.
    Making { bytes: u64 },
    /// Keeping the table that is about to be replaced.
    Keeping,
    /// Moving vbmeta to where the new table puts it.
    MovingVbmeta,
    /// Moving vbmeta back to where it was.
    VbmetaBack,
    /// Erasing the first megabyte of cache and userdata.
    Erasing,
    /// Writing the partition table.
    Table,
    /// Reading the table that was kept before the last resize.
    Reading,
    /// Putting back the size super's metadata recorded then.
    Recorded { bytes: u64 },
}

/// How the work ended, named for the same reason as [`Step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Done {
    /// The metadata now records `bytes`, written into `copies` copies.
    Recorded { bytes: u64, copies: usize },
    /// super is `super_bytes` long, and `userdata_bytes` are left for data.
    Resized { super_bytes: u64, userdata_bytes: u64 },
    /// The table is back to `super_bytes`, `userdata_bytes` for data.
    Restored { super_bytes: u64, userdata_bytes: u64 },
    /// The table is the one the phone left the factory with.
    Official { super_bytes: u64, userdata_bytes: u64 },
    /// Nothing was written: super is that size already.
    Unchanged { super_bytes: u64 },
}

/// Why the work stopped, named for the same reason as [`Step`]. Anything
/// the operating system said is kept as it said it: it is the one thing
/// this code cannot put into the reader's language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// A size that cannot be made, refused by [`plan`].
    Refused(Refused),
    /// Nothing was kept on the phone to put back.
    NoKept,
    /// What is kept is not a table this recovery wrote.
    KeptBroken(String),
    /// The phone's table is not the one the kept table was resized into,
    /// so putting it back would be a guess.
    OtherTable,
    /// super's metadata records more room than the partition has.
    RecordedMoreThanReal,
    /// The table does not read back as it was written.
    TableNotBack,
    /// The metadata does not read back as it was written.
    MetadataNotBack,
    /// Whatever went wrong, as the system put it.
    Detail(String),
}

impl From<Refused> for Why {
    fn from(refused: Refused) -> Self {
        Why::Refused(refused)
    }
}

impl From<anyhow::Error> for Why {
    fn from(error: anyhow::Error) -> Self {
        Why::Detail(format!("{error:#}"))
    }
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Step::Starting => write!(f, "reading the partition table"),
            Step::Metadata { bytes, copies } => write!(f, "writing {} into {copies} metadata copies", megabyte(*bytes)),
            Step::Making { bytes } => write!(f, "making super {} long", megabyte(*bytes)),
            Step::Keeping => write!(f, "keeping the table that is replaced"),
            Step::MovingVbmeta => write!(f, "moving vbmeta"),
            Step::VbmetaBack => write!(f, "moving vbmeta back"),
            Step::Erasing => write!(f, "erasing the first megabyte of cache and userdata"),
            Step::Table => write!(f, "writing the partition table"),
            Step::Reading => write!(f, "reading the table kept before the last resize"),
            Step::Recorded { bytes } => write!(f, "putting back the {} the metadata recorded then", megabyte(*bytes)),
        }
    }
}

impl std::fmt::Display for Done {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Done::Recorded { bytes, copies } => write!(f, "super records {} now, in {copies} copies", megabyte(*bytes)),
            Done::Resized { super_bytes, userdata_bytes } => {
                write!(f, "super is {} now; {} left for data; reboot to recovery to use it", megabyte(*super_bytes), megabyte(*userdata_bytes))
            }
            Done::Restored { super_bytes, userdata_bytes } => {
                write!(f, "the table is back to {} of super; {} left for data", megabyte(*super_bytes), megabyte(*userdata_bytes))
            }
            Done::Unchanged { super_bytes } => write!(f, "super is {} already", megabyte(*super_bytes)),
            Done::Official { super_bytes, userdata_bytes } => {
                write!(f, "the table is the phone's own again: {} of super, {} left for data", megabyte(*super_bytes), megabyte(*userdata_bytes))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Kept, LEAST_USERDATA, Plan, SECTOR, Table, crc32, liblp_recorded, liblp_repointed, megabyte, plan};

    fn put(entries: &mut [u8], index: usize, name: &str, first: u64, last: u64) {
        let base = index * 128;
        entries[base] = 0x11; // a type GUID, so the entry is not empty
        entries[base + 1] = 0x22;
        for (unit, bytes) in name.encode_utf16().zip(entries[base + 56..base + 128].chunks_mut(2)) {
            bytes.copy_from_slice(&unit.to_le_bytes());
        }
        entries[base + 32..base + 40].copy_from_slice(&first.to_le_bytes());
        entries[base + 40..base + 48].copy_from_slice(&last.to_le_bytes());
    }

    /// A table with the five partitions this recovery resizes, laid back to
    /// back as the phone has them, and a copy of itself at the end.
    fn table(super_mib: u64, otp_first: u64) -> Table {
        let mut entries = vec![0u8; 128 * 128];
        let super_first = 3_047_424u64;
        let super_last = super_first + super_mib * 2048 - 1;
        let vbmeta_first = super_last + 1;
        let vbmeta_last = vbmeta_first + 16_384 - 1;
        let cache_first = vbmeta_last + 1;
        let cache_last = cache_first + 884_736 - 1;
        let userdata_first = cache_last + 1;
        let userdata_last = otp_first - 1;
        put(&mut entries, 0, "super", super_first, super_last);
        put(&mut entries, 1, "vbmeta", vbmeta_first, vbmeta_last);
        put(&mut entries, 2, "cache", cache_first, cache_last);
        put(&mut entries, 3, "userdata", userdata_first, userdata_last);
        put(&mut entries, 4, "otp", otp_first, otp_first + 88_064 - 1);
        let mut header = vec![0u8; 512];
        header[..8].copy_from_slice(b"EFI PART");
        header[12..16].copy_from_slice(&92u32.to_le_bytes());
        header[24..32].copy_from_slice(&1u64.to_le_bytes());
        let alt = 244_285_439u64;
        header[32..40].copy_from_slice(&alt.to_le_bytes());
        header[72..80].copy_from_slice(&2u64.to_le_bytes());
        header[80..84].copy_from_slice(&128u32.to_le_bytes());
        header[84..88].copy_from_slice(&128u32.to_le_bytes());
        let mut backup = header.clone();
        backup[24..32].copy_from_slice(&alt.to_le_bytes());
        backup[32..40].copy_from_slice(&1u64.to_le_bytes());
        let backup_entries_lba = alt - 32;
        backup[72..80].copy_from_slice(&backup_entries_lba.to_le_bytes());
        Table::parse(&header, &entries, &backup, &entries).expect("a table of the phone's shape")
    }

    #[test]
    fn the_checksum_is_the_ones_the_standard_names() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn a_table_reads_its_partitions_by_name() {
        let table = table(20 * 1024, 244_164_575);
        let entries = table.entries();
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].name, "super");
        assert_eq!(entries[0].sectors(), 41_943_040, "20 GiB of sectors");
        assert_eq!(table.find("userdata").unwrap().last + 1, 244_164_575, "userdata ends where otp begins");
        assert!(table.find("nothing").is_none());
    }

    #[test]
    fn growing_super_moves_the_three_partitions_behind_it_and_keeps_their_sizes() {
        let table = table(20 * 1024, 244_164_575);
        let before = table.entries();
        let plan = plan(&table, 24 * 1024 * 1024 * 1024, 6 * 1024 * 1024 * 1024).unwrap();
        assert_eq!(plan.super_first, before[0].first, "super starts where it did");
        assert_eq!(plan.super_bytes(), 24 * 1024 * 1024 * 1024);
        assert_eq!(plan.vbmeta_first, plan.super_last + 1, "vbmeta moves up");
        assert_eq!(plan.vbmeta_sectors(), before[1].sectors(), "and keeps its size");
        assert_eq!(plan.cache_first, plan.vbmeta_last + 1);
        assert_eq!(plan.userdata_first, plan.cache_last + 1);
        assert_eq!(plan.userdata_last + 1, 244_164_575, "userdata still ends at otp");
        assert!(plan.userdata_last - plan.userdata_first + 1 >= LEAST_USERDATA / SECTOR, "room enough for data");
    }

    #[test]
    fn a_size_its_partitions_would_not_fit_in_is_refused() {
        let table = table(20 * 1024, 244_164_575);
        let err = plan(&table, 1024 * 1024 * 1024, 6 * 1024 * 1024 * 1024).unwrap_err();
        assert!(err.to_string().contains("less room than super already records"), "{err}");
        let err = plan(&table, 20 * 1024 * 1024 * 1024 + 1, 0).unwrap_err();
        assert!(err.to_string().contains("whole number of megabytes"), "{err}");
        let err = plan(&table, 110 * 1024 * 1024 * 1024, 0).unwrap_err();
        assert!(err.to_string().contains("under the"), "userdata is kept above the least: {err}");
        let err = plan(&table, 130 * 1024 * 1024 * 1024, 0).unwrap_err();
        assert!(err.to_string().contains("no room left"), "nothing may be left for userdata at all: {err}");
    }

    #[test]
    fn a_table_that_is_not_the_phone_s_shape_is_left_alone() {
        let mut entries = vec![0u8; 128 * 128];
        entries[0] = 0x11;
        entries[32..40].copy_from_slice(&10u64.to_le_bytes());
        entries[40..48].copy_from_slice(&19u64.to_le_bytes());
        let mut header = vec![0u8; 512];
        header[..8].copy_from_slice(b"EFI PART");
        header[12..16].copy_from_slice(&92u32.to_le_bytes());
        header[32..40].copy_from_slice(&99u64.to_le_bytes());
        header[72..80].copy_from_slice(&2u64.to_le_bytes());
        header[80..84].copy_from_slice(&128u32.to_le_bytes());
        header[84..88].copy_from_slice(&128u32.to_le_bytes());
        let mut backup = header.clone();
        backup[24..32].copy_from_slice(&99u64.to_le_bytes());
        backup[32..40].copy_from_slice(&1u64.to_le_bytes());
        let table = Table::parse(&header, &entries, &backup, &entries).unwrap();
        let err = plan(&table, 1024 * 1024 * 1024, 0).unwrap_err();
        assert!(err.to_string().contains("no partition called super"), "{err}");
    }

    #[test]
    fn the_sealed_table_carries_checksums_that_fit_what_it_holds() {
        let mut table = table(20 * 1024, 244_164_575);
        let plan: Plan = plan(&table, 24 * 1024 * 1024 * 1024, 0).unwrap();
        table.set_range(0, plan.super_first, plan.super_last);
        table.set_range(1, plan.vbmeta_first, plan.vbmeta_last);
        table.set_range(2, plan.cache_first, plan.cache_last);
        table.set_range(3, plan.userdata_first, plan.userdata_last);
        let sealed = table.sealed();
        let word = |at: usize| u32::from_le_bytes([sealed.primary[at], sealed.primary[at + 1], sealed.primary[at + 2], sealed.primary[at + 3]]);
        assert_eq!(word(88), crc32(&sealed.entries), "the entries hash to what the header records");
        assert_eq!(sealed.backup[88..92], sealed.primary[88..92], "both copies carry the same entries checksum");
        let mut over = sealed.primary[..92].to_vec();
        over[16..20].copy_from_slice(&[0, 0, 0, 0]);
        assert_eq!(word(16), crc32(&over), "the header hashes to itself with its checksum field zeroed");
        assert_eq!((sealed.primary_at, sealed.entries_at), (1, 2));
        assert_eq!((sealed.backup_at, sealed.backup_entries_at), (244_285_439, 244_285_407));
        let moved = table.find("userdata").unwrap();
        assert_eq!(moved.first, plan.userdata_first);
        assert_eq!(moved.last, plan.userdata_last, "both entry copies moved");
    }

    #[test]
    fn a_size_is_said_in_gigabytes_where_it_divides_so() {
        assert_eq!(megabyte(20 * 1024 * 1024 * 1024), "20 GiB");
        assert_eq!(megabyte(6 * 1024 * 1024 * 1024 + 512 * 1024 * 1024), "6656 MiB");
        assert_eq!(SECTOR, 512);
    }

    /// A super's first bytes: a geometry and the copies it says there are,
    /// each recording `size` for its one block device.
    fn super_block(size: u64) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        let (max, slots) = (4096usize, 2usize);
        let mut block = vec![0u8; 12288 + slots * 2 * max];
        block[4096..4100].copy_from_slice(&0x616c_4467u32.to_le_bytes());
        block[4100..4104].copy_from_slice(&52u32.to_le_bytes());
        block[4136..4140].copy_from_slice(&(max as u32).to_le_bytes());
        block[4140..4144].copy_from_slice(&(slots as u32).to_le_bytes());
        block[4144..4148].copy_from_slice(&4096u32.to_le_bytes());
        for slot in 0..slots {
            for kind in 0..2 {
                let at = 12288 + slot * 2 * max + kind * max;
                let mut tables = vec![0u8; 64];
                tables[16..24].copy_from_slice(&size.to_le_bytes());
                tables[24..29].copy_from_slice(b"super");
                let mut header = vec![0u8; 128];
                header[0..4].copy_from_slice(&0x414C5030u32.to_le_bytes());
                header[8..12].copy_from_slice(&128u32.to_le_bytes());
                header[44..48].copy_from_slice(&(tables.len() as u32).to_le_bytes());
                header[116..120].copy_from_slice(&0u32.to_le_bytes());
                header[120..124].copy_from_slice(&1u32.to_le_bytes());
                header[124..128].copy_from_slice(&64u32.to_le_bytes());
                let sum = Sha256::digest(&tables);
                header[48..80].copy_from_slice(&sum);
                let sum = Sha256::digest(&header);
                header[12..44].copy_from_slice(&sum);
                block[at..at + 128].copy_from_slice(&header);
                block[at + 128..at + 192].copy_from_slice(&tables);
            }
        }
        block
    }

    #[test]
    fn the_metadata_names_the_size_it_records() {
        let block = super_block(6_476_005_376);
        let recorded = liblp_recorded(&block).unwrap();
        assert_eq!(recorded.bytes, 6_476_005_376);
        assert_eq!(recorded.copies, 4, "two slots, primary and backup");
    }

    #[test]
    fn a_repair_rewrites_every_copy_and_their_checksums() {
        let block = super_block(6_476_005_376);
        let (recorded, writes) = liblp_repointed(&block, 21_474_836_480).unwrap();
        assert_eq!(recorded.bytes, 6_476_005_376);
        assert_eq!(writes.len(), 8, "a header and its tables for each of four copies");
        let mut after = block.clone();
        for (at, bytes) in &writes {
            let at = *at as usize;
            after[at..at + bytes.len()].copy_from_slice(bytes);
        }
        let now = liblp_recorded(&after).unwrap();
        assert_eq!(now.bytes, 21_474_836_480, "every copy records the real size now");
        assert_eq!(now.copies, 4);
    }

    #[test]
    fn a_super_that_is_not_liblp_is_left_alone() {
        let block = vec![0u8; 12288];
        assert!(liblp_recorded(&block).is_err());
        assert!(liblp_repointed(&block, 1).is_err());
    }

    #[test]
    fn a_kept_table_reads_back_as_it_was_written() {
        let table = table(20 * 1024, 244_164_575);
        let kept = Kept { table: table.clone(), recorded: 6_476_005_376, vbmeta: vec![0xAB; 8 * 1024] };
        let bytes = kept.bytes();
        let back = Kept::parse(&bytes).expect("a kept table reads back");
        assert_eq!(back.recorded, 6_476_005_376, "the size the metadata recorded then");
        assert_eq!(back.vbmeta, kept.vbmeta, "vbmeta travels with it");
        assert_eq!(back.table.entries(), table.entries(), "and the table is the one kept");

        let mut changed = bytes.clone();
        let at = bytes.len() / 2;
        changed[at] ^= 0xFF;
        assert!(Kept::parse(&changed).is_err(), "a changed byte is refused");
        assert!(Kept::parse(&bytes[..bytes.len() - 1]).is_err(), "a half-written block is refused");
        assert!(Kept::parse(&[]).is_err());
    }

    #[test]
    fn a_table_reads_as_the_plan_that_made_it() {
        let original = table(20 * 1024, 244_164_575);
        let made = plan(&original, 24 * 1024 * 1024 * 1024, 0).unwrap();
        assert!(!made.matches(&original), "the table has not moved yet");
        let mut after = table(20 * 1024, 244_164_575);
        after.set_range(0, made.super_first, made.super_last);
        after.set_range(1, made.vbmeta_first, made.vbmeta_last);
        after.set_range(2, made.cache_first, made.cache_last);
        after.set_range(3, made.userdata_first, made.userdata_last);
        assert!(made.matches(&after), "the moved table is the plan's");
        // The same plan, read back from the kept table: putting it back is
        // the plan that would have made the phone's table from it.
        let back = plan(&original, after.find("super").unwrap().bytes(), 6 * 1024 * 1024 * 1024).unwrap();
        assert!(back.matches(&after), "the phone's table is what resizing the kept one gave");
    }
}
