//! Changing super's size, and putting back the table it replaced.
//!
//! The table is edited on the disk itself: this recovery runs before
//! anything of Android's is trusted. It is written in both of its copies.
//!
//! The table that is replaced is kept in the cache partition, one megabyte
//! past its start and outright — not as a file. The very resize that needs
//! the table kept erases the first megabyte of the cache filesystem, which
//! is what used to take the kept table with it. What is kept is the whole
//! table, vbmeta's bytes (they travel with the table, so they have to come
//! back with it) and the size super's metadata recorded then. Putting it
//! back is writing those bytes where they came from, and nothing else.

use std::fs::{File, OpenOptions};
use std::os::unix::fs::FileExt;

use anyhow::{Context, Result, ensure};
use skyward_super::{
    Done, Facts, Kept, LEAST_USERDATA, Refused, SECTOR, STOCK_SUPER_BYTES, Step, Table, Why, bytes_of_mib, kept_length, kept_starts,
    liblp_recorded, liblp_repointed, plan,
};

/// The disk whose table says where everything is.
const DISK: &str = "/dev/block/mmcblk0";
/// What is unmounted before the table is written, since they sit where the
/// table is about to move.
const UNMOUNT: [&str; 4] = ["/data", "/metadata", "/cache", "/sdcard"];
/// How much of super's start is read: its geometry and every metadata copy.
const SUPER_HEAD: usize = 1024 * 1024;
/// The sectors from the start of cache where the kept table lives: one
/// megabyte in, which is past the mouth a resize erases.
const KEPT_AT: u64 = 2048;
/// The bytes of the kept table's header that say how long the rest is.
const KEPT_HEAD: usize = 52;

fn read_at(file: &File, at: u64, len: usize) -> Result<Vec<u8>> {
    let mut buffer = vec![0u8; len];
    file.read_exact_at(&mut buffer, at).with_context(|| format!("read {len} bytes at {at}"))?;
    Ok(buffer)
}

fn write_at(file: &File, at: u64, bytes: &[u8]) -> Result<()> {
    file.write_all_at(bytes, at).with_context(|| format!("write {} bytes at {at}", bytes.len()))?;
    file.sync_data().with_context(|| format!("flush at {at}"))
}

/// The table as the disk holds it, from both copies.
fn read_table(disk: &File) -> Result<Table> {
    let primary = read_at(disk, SECTOR, 512)?;
    ensure!(primary[..8] == *b"EFI PART", "LBA 1 does not hold a table header");
    let alt = u64::from_le_bytes(primary[32..40].try_into().expect("8 bytes"));
    let entries = read_at(disk, 2 * SECTOR, 128 * 128)?;
    let backup = read_at(disk, alt * SECTOR, 512)?;
    let backup_entries = read_at(disk, (alt - 32) * SECTOR, 128 * 128)?;
    Table::parse(&primary, &entries, &backup, &backup_entries).map_err(|why| anyhow::anyhow!(why))
}

/// Where the kept table lives, given the partition table the phone holds.
fn kept_at_of(table: &Table) -> Result<u64, Why> {
    let cache = table.find("cache").ok_or(Refused::MissingPartition("cache"))?;
    Ok((cache.first + KEPT_AT) * SECTOR)
}

/// The table kept before the last resize, from where the resize put it.
fn kept_at(disk: &File, table: &Table) -> Result<Kept, Why> {
    let at = kept_at_of(table)?;
    let head = read_at(disk, at, KEPT_HEAD)?;
    if !kept_starts(&head) {
        return Err(Why::NoKept);
    }
    let len = kept_length(&head).map_err(Why::KeptBroken)?;
    let block = read_at(disk, at, len)?;
    Kept::parse(&block).map_err(Why::KeptBroken)
}

/// Write the kept table, and read it back before anything is changed: a
/// keep that did not land would make the resize a one-way door.
fn keep(disk: &File, at: u64, kept: &Kept) -> Result<(), Why> {
    let block = kept.bytes();
    write_at(disk, at, &block)?;
    let back = read_at(disk, at, block.len())?;
    let read = Kept::parse(&back).map_err(Why::KeptBroken)?;
    if read.recorded != kept.recorded || read.vbmeta != kept.vbmeta {
        return Err(Why::KeptBroken("the kept table did not read back as it was written".into()));
    }
    Ok(())
}

/// What the phone holds now: the room super has, the room its own metadata
/// records, the room userdata has, and whether a table was kept.
pub fn facts() -> Result<Facts, Why> {
    let disk = File::open(DISK).with_context(|| format!("open {DISK}"))?;
    let table = read_table(&disk)?;
    let super_entry = table.find("super").ok_or(Refused::MissingPartition("super"))?;
    let head = read_at(&disk, super_entry.first * SECTOR, SUPER_HEAD)?;
    let recorded = liblp_recorded(&head).map_err(Why::Detail)?;
    let userdata = table.find("userdata").ok_or(Refused::MissingPartition("userdata"))?.bytes();
    Ok(Facts { real: super_entry.bytes(), recorded: recorded.bytes, copies: recorded.copies, userdata, kept: kept_at(&disk, &table).is_ok() })
}

/// The size super's metadata records, written as the size the partition
/// really has — the repair for a super that was made longer at the table's
/// level alone.
pub fn record_real(report: &mut dyn FnMut(Step)) -> Result<Done, Why> {
    let disk = OpenOptions::new().read(true).write(true).open(DISK).with_context(|| format!("open {DISK}"))?;
    let table = read_table(&disk)?;
    let super_entry = table.find("super").ok_or(Refused::MissingPartition("super"))?;
    let real = super_entry.bytes();
    let head = read_at(&disk, super_entry.first * SECTOR, SUPER_HEAD)?;
    let recorded = liblp_recorded(&head).map_err(Why::Detail)?;
    if recorded.bytes > real {
        return Err(Why::RecordedMoreThanReal);
    }
    if recorded.bytes == real {
        return Ok(Done::Recorded { bytes: real, copies: recorded.copies });
    }
    report(Step::Metadata { bytes: real, copies: recorded.copies });
    let (_, writes) = liblp_repointed(&head, real).map_err(Why::Detail)?;
    for (at, bytes) in &writes {
        write_at(&disk, super_entry.first * SECTOR + at, bytes)?;
    }
    let after = liblp_recorded(&read_at(&disk, super_entry.first * SECTOR, SUPER_HEAD)?).map_err(Why::Detail)?;
    if after.bytes != real {
        return Err(Why::MetadataNotBack);
    }
    Ok(Done::Recorded { bytes: after.bytes, copies: after.copies })
}

fn unmount_all() {
    for point in UNMOUNT {
        let Ok(path) = std::ffi::CString::new(point) else {
            continue;
        };
        // SAFETY: the path is a C string of our own and the call only detaches
        // a mount point; a point that is not mounted is refused and ignored.
        unsafe {
            libc::umount2(path.as_ptr(), libc::MNT_DETACH);
        }
    }
}

/// Making super `mib` megabytes long: what follows it moves, and cache and
/// userdata are erased.
pub fn resize(mib: u32, report: &mut dyn FnMut(Step)) -> Result<Done, Why> {
    let disk = OpenOptions::new().read(true).write(true).open(DISK).with_context(|| format!("open {DISK}"))?;
    let table = read_table(&disk)?;
    let super_entry = table.find("super").ok_or(Refused::MissingPartition("super"))?;
    let head = read_at(&disk, super_entry.first * SECTOR, SUPER_HEAD)?;
    let recorded = liblp_recorded(&head).map_err(Why::Detail)?;
    resize_to(&disk, &table, bytes_of_mib(mib), recorded.bytes, report)
}

/// Putting super back to the room it left the factory with: the same work
/// as a resize, except that it may be smaller than the room super's
/// metadata records, since the metadata is written to the new room in the
/// same pass — nothing is left recorded past the end of the partition.
pub fn restore_official(report: &mut dyn FnMut(Step)) -> Result<Done, Why> {
    let disk = OpenOptions::new().read(true).write(true).open(DISK).with_context(|| format!("open {DISK}"))?;
    let table = read_table(&disk)?;
    // Nothing bounds the room from below but the table's own arithmetic:
    // the target is the factory's size, whatever the metadata says now.
    let done = resize_to(&disk, &table, STOCK_SUPER_BYTES, SECTOR, report)?;
    Ok(match done {
        Done::Resized { super_bytes, userdata_bytes } => Done::Official { super_bytes, userdata_bytes },
        other => other,
    })
}

/// The work both of them do: `target` bytes of super, with `floor` the
/// smallest room the size is allowed to be.
fn resize_to(disk: &File, table: &Table, target: u64, floor: u64, report: &mut dyn FnMut(Step)) -> Result<Done, Why> {
    let super_entry = table.find("super").ok_or(Refused::MissingPartition("super"))?;
    let head = read_at(disk, super_entry.first * SECTOR, SUPER_HEAD)?;
    let recorded = liblp_recorded(&head).map_err(Why::Detail)?;
    let plan = plan(table, target, floor)?;
    if plan.super_bytes() == super_entry.bytes() {
        return Ok(Done::Unchanged { super_bytes: plan.super_bytes() });
    }

    // What the resize is about to change, kept before it changes: the whole
    // table, vbmeta's bytes and the size the metadata records now. The
    // mounts come off first: a cache still mounted could write its own
    // blocks over the kept table after it is written.
    unmount_all();
    let vbmeta_len = usize::try_from(plan.vbmeta_sectors() * SECTOR).context("vbmeta is longer than this phone can hold")?;
    let vbmeta = read_at(disk, plan.vbmeta_from * SECTOR, vbmeta_len)?;
    let kept = Kept { table: table.clone(), recorded: recorded.bytes, vbmeta };
    report(Step::Keeping);
    keep(disk, kept_at_of(table)?, &kept)?;

    report(Step::Making { bytes: plan.super_bytes() });
    report(Step::MovingVbmeta);
    write_at(disk, plan.vbmeta_first * SECTOR, &kept.vbmeta)?;

    report(Step::Erasing);
    let zeros = vec![0u8; 1024 * 1024];
    write_at(disk, plan.cache_first * SECTOR, &zeros)?;
    write_at(disk, plan.userdata_first * SECTOR, &zeros)?;

    let mut table = table.clone();
    for (name, first, last) in [
        ("super", plan.super_first, plan.super_last),
        ("vbmeta", plan.vbmeta_first, plan.vbmeta_last),
        ("cache", plan.cache_first, plan.cache_last),
        ("userdata", plan.userdata_first, plan.userdata_last),
    ] {
        let entry = table.find(name).with_context(|| format!("the table has no partition called {name}"))?;
        table.set_range(entry.index, first, last);
    }
    let sealed = table.sealed();
    report(Step::Table);
    for (at, bytes) in [(sealed.entries_at, &sealed.entries), (sealed.primary_at, &sealed.primary)] {
        write_at(disk, at * SECTOR, bytes)?;
    }
    for (at, bytes) in [(sealed.backup_entries_at, &sealed.backup_entries), (sealed.backup_at, &sealed.backup)] {
        write_at(disk, at * SECTOR, bytes)?;
    }

    let after_table = read_table(disk)?;
    let now = after_table.find("super").context("the table reads back without super")?;
    if now.first != plan.super_first || now.last != plan.super_last {
        return Err(Why::TableNotBack);
    }
    let otp = after_table.find("otp").context("the table reads back without otp")?;
    let userdata = after_table.find("userdata").context("the table reads back without userdata")?;
    if userdata.last + 1 != otp.first {
        return Err(Why::TableNotBack);
    }

    // The room super now has, written where super keeps it.
    report(Step::Metadata { bytes: target, copies: recorded.copies });
    let head = read_at(disk, plan.super_first * SECTOR, SUPER_HEAD)?;
    let (_, writes) = liblp_repointed(&head, target).map_err(Why::Detail)?;
    for (at, bytes) in &writes {
        write_at(disk, plan.super_first * SECTOR + at, bytes)?;
    }
    let after = read_at(disk, plan.super_first * SECTOR, SUPER_HEAD)?;
    let recorded = liblp_recorded(&after).map_err(Why::Detail)?;
    if recorded.bytes != target {
        return Err(Why::MetadataNotBack);
    }
    let userdata = after_table.find("userdata").expect("userdata survived the read back");
    if userdata.bytes() < LEAST_USERDATA {
        return Err(Why::Detail(format!("userdata reads back as {} bytes, under the least", userdata.bytes())));
    }
    Ok(Done::Resized { super_bytes: target, userdata_bytes: userdata.bytes() })
}

/// Putting back the table that the last resize replaced: the table, the
/// vbmeta that travelled with it, and the size the metadata recorded then.
/// Nothing is erased, and the cache and userdata filesystems stay as the
/// resize left them — empty at their start, to be made afresh.
pub fn restore(report: &mut dyn FnMut(Step)) -> Result<Done, Why> {
    let disk = OpenOptions::new().read(true).write(true).open(DISK).with_context(|| format!("open {DISK}"))?;
    let current = read_table(&disk)?;
    let kept = kept_at(&disk, &current)?;
    report(Step::Reading);
    let super_now = current.find("super").ok_or(Refused::MissingPartition("super"))?;
    let super_then = kept.table.find("super").ok_or(Refused::MissingPartition("super"))?;

    // The table the phone holds must be the one resizing the kept table
    // gives for its size: putting the kept table back is only safe when it
    // is the table this layout came from.
    let made = plan(&kept.table, super_now.bytes(), SECTOR)?;
    if !made.matches(&current) {
        return Err(Why::OtherTable);
    }
    let vbmeta_then = kept.table.find("vbmeta").ok_or(Refused::MissingPartition("vbmeta"))?;
    if kept.vbmeta.len() as u64 != vbmeta_then.bytes() {
        return Err(Why::KeptBroken(format!("the kept vbmeta is {} bytes and its partition {}", kept.vbmeta.len(), vbmeta_then.bytes())));
    }

    unmount_all();
    report(Step::Table);
    let sealed = kept.table.sealed();
    for (at, bytes) in [
        (sealed.primary_at, &sealed.primary),
        (sealed.entries_at, &sealed.entries),
        (sealed.backup_at, &sealed.backup),
        (sealed.backup_entries_at, &sealed.backup_entries),
    ] {
        write_at(&disk, at * SECTOR, bytes)?;
    }
    report(Step::VbmetaBack);
    write_at(&disk, vbmeta_then.first * SECTOR, &kept.vbmeta)?;

    report(Step::Recorded { bytes: kept.recorded });
    let head = read_at(&disk, super_then.first * SECTOR, SUPER_HEAD)?;
    let (_, writes) = liblp_repointed(&head, kept.recorded).map_err(Why::Detail)?;
    for (at, bytes) in &writes {
        write_at(&disk, super_then.first * SECTOR + at, bytes)?;
    }

    // Both the table and the metadata read back as the kept ones.
    let after = read_table(&disk)?;
    let back = plan(&kept.table, super_then.bytes(), SECTOR)?;
    if !back.matches(&after) {
        return Err(Why::TableNotBack);
    }
    let now = liblp_recorded(&read_at(&disk, super_then.first * SECTOR, SUPER_HEAD)?).map_err(Why::Detail)?;
    if now.bytes != kept.recorded {
        return Err(Why::MetadataNotBack);
    }
    let userdata = after.find("userdata").context("the table reads back without userdata")?;
    Ok(Done::Restored { super_bytes: super_then.bytes(), userdata_bytes: userdata.bytes() })
}
