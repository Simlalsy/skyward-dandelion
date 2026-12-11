//! Making super as long as its own metadata says, or as long as asked.
//!
//! The partition table can be edited on the disk itself: this recovery
//! carries no `sgdisk`, and the two things that have to change — the table
//! at the start and end of the disk, and the liblp metadata inside super —
//! are checked and written here. The work is done in this order so that a
//! failure leaves the phone in the state that can be read and repaired:
//! contents are copied and the space that is to be erased is erased first,
//! then the table is written, then the metadata, and each step is read back.
//!
//! `super` is where the system lives, so anything that moves it takes the
//! room of `cache` and `userdata` with it: their contents are not moved,
//! they are erased, and the page says so before it starts.

use anyhow::{Context, Result, bail, ensure};
use skyward_super::{Facts as SuperFacts, LEAST_USERDATA, SECTOR, Table, bytes_of_mib, megabyte, plan};
use std::fs::{File, OpenOptions};
use std::os::unix::fs::FileExt;

/// The disk whose table says where everything is.
const DISK: &str = "/dev/block/mmcblk0";
/// What is unmounted before the table is written, since they sit where the
/// table is about to move.
const UNMOUNT: [&str; 4] = ["/data", "/metadata", "/cache", "/sdcard"];
/// How much of super's start is read: its geometry and every metadata copy.
const SUPER_HEAD: usize = 1024 * 1024;
/// Where the table that is replaced is kept, on a partition the table does
/// not move.
const BACKUP: &str = "/cache/recovery";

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

/// What the phone holds now: the room super has, and the room its own
/// metadata thinks it has.
pub fn facts() -> Result<SuperFacts> {
    let disk = File::open(DISK).with_context(|| format!("open {DISK}"))?;
    let table = read_table(&disk)?;
    let Some(super_entry) = table.find("super") else {
        bail!("the table has no partition called super");
    };
    let head = read_at(&disk, super_entry.first * SECTOR, SUPER_HEAD)?;
    let recorded = skyward_super::liblp_recorded(&head).map_err(|why| anyhow::anyhow!(why))?;
    Ok(SuperFacts { real: super_entry.bytes(), recorded: recorded.bytes, copies: recorded.copies })
}

/// The size super's metadata records, written as the size the partition
/// really has — the repair for a super that was made longer at the table's
/// level alone.
pub fn record_real(report: &mut dyn FnMut(&str)) -> Result<String> {
    let disk = OpenOptions::new().read(true).write(true).open(DISK).with_context(|| format!("open {DISK}"))?;
    let table = read_table(&disk)?;
    let super_entry = table.find("super").context("the table has no partition called super")?;
    let real = super_entry.bytes();
    let head = read_at(&disk, super_entry.first * SECTOR, SUPER_HEAD)?;
    let recorded = skyward_super::liblp_recorded(&head).map_err(|why| anyhow::anyhow!(why))?;
    if recorded.bytes == real {
        return Ok(format!("super records {real} bytes already"));
    }
    ensure!(recorded.bytes < real, "super records more room than the partition has");
    report(&format!("writing {} into {} metadata copies", megabyte(real), recorded.copies));
    let (_, writes) = skyward_super::liblp_repointed(&head, real).map_err(|why| anyhow::anyhow!(why))?;
    for (at, bytes) in &writes {
        write_at(&disk, super_entry.first * SECTOR + at, bytes)?;
    }
    let after = read_at(&disk, super_entry.first * SECTOR, SUPER_HEAD)?;
    let now = skyward_super::liblp_recorded(&after).map_err(|why| anyhow::anyhow!(why))?;
    ensure!(now.bytes == real, "the metadata reads back as {} bytes", now.bytes);
    let said = format!("super records {} now", megabyte(now.bytes));
    report(&said);
    Ok(said)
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

/// The table that was replaced, kept so that it can be put back by hand.
fn keep(table: &Table) -> Result<String> {
    std::fs::create_dir_all(BACKUP).ok();
    let name = format!("{BACKUP}/skyward-table-{}.bin", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs());
    let sealed = table.sealed();
    let mut bytes = Vec::new();
    for (label, blob) in [("primary", &sealed.primary), ("entries", &sealed.entries), ("backup", &sealed.backup), ("backup entries", &sealed.backup_entries)] {
        bytes.extend_from_slice(format!("{label}: {}\n", blob.len()).as_bytes());
        bytes.extend_from_slice(blob);
    }
    std::fs::write(&name, &bytes).with_context(|| format!("keep the old table in {name}"))?;
    Ok(name)
}

/// Making super `mib` megabytes long: what follows it moves, and cache and
/// userdata are erased.
pub fn resize(mib: u32, report: &mut dyn FnMut(&str)) -> Result<String> {
    ensure!((1024..=262_144).contains(&mib), "a super of {mib} MiB is not one this recovery offers");
    let target = bytes_of_mib(mib);
    let disk = OpenOptions::new().read(true).write(true).open(DISK).with_context(|| format!("open {DISK}"))?;
    let mut table = read_table(&disk)?;
    let super_entry = table.find("super").context("the table has no partition called super")?;
    let head = read_at(&disk, super_entry.first * SECTOR, SUPER_HEAD)?;
    let recorded = skyward_super::liblp_recorded(&head).map_err(|why| anyhow::anyhow!(why))?;
    let plan = plan(&table, target, recorded.bytes).map_err(|why| anyhow::anyhow!(why))?;
    if plan.super_bytes() == super_entry.bytes() {
        return Ok(format!("super is {} already", megabyte(target)));
    }
    report(&format!("super {} → {}", megabyte(super_entry.bytes()), megabyte(plan.super_bytes())));
    let kept = keep(&table)?;
    report(&format!("the old table is in {kept}"));

    // The contents that move: vbmeta alone sits between super and the two
    // partitions that are erased.
    let vbmeta_bytes = read_at(&disk, plan.vbmeta_from * SECTOR, usize::try_from(plan.vbmeta_sectors() * SECTOR)?)?;
    report(&format!("moving vbmeta to sector {}", plan.vbmeta_first));
    write_at(&disk, plan.vbmeta_first * SECTOR, &vbmeta_bytes)?;

    unmount_all();
    report("erasing the first megabyte of cache and userdata");
    let zeros = vec![0u8; 1024 * 1024];
    write_at(&disk, plan.cache_first * SECTOR, &zeros)?;
    write_at(&disk, plan.userdata_first * SECTOR, &zeros)?;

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
    report("writing the partition table");
    for (at, bytes) in [(sealed.entries_at, &sealed.entries), (sealed.primary_at, &sealed.primary)] {
        write_at(&disk, at * SECTOR, bytes)?;
    }
    for (at, bytes) in [(sealed.backup_entries_at, &sealed.backup_entries), (sealed.backup_at, &sealed.backup)] {
        write_at(&disk, at * SECTOR, bytes)?;
    }

    let after_table = read_table(&disk)?;
    let now = after_table.find("super").context("the table reads back without super")?;
    ensure!(now.first == plan.super_first && now.last == plan.super_last, "the table reads back as {} sectors", now.sectors());
    let otp = after_table.find("otp").context("the table reads back without otp")?;
    let userdata = after_table.find("userdata").context("the table reads back without userdata")?;
    ensure!(userdata.last + 1 == otp.first, "userdata does not end where otp begins");

    // The room super now has, written where super keeps it.
    report(&format!("writing {} into the metadata", megabyte(target)));
    let head = read_at(&disk, plan.super_first * SECTOR, SUPER_HEAD)?;
    let (_, writes) = skyward_super::liblp_repointed(&head, target).map_err(|why| anyhow::anyhow!(why))?;
    for (at, bytes) in &writes {
        write_at(&disk, plan.super_first * SECTOR + at, bytes)?;
    }
    let after = read_at(&disk, plan.super_first * SECTOR, SUPER_HEAD)?;
    let recorded = skyward_super::liblp_recorded(&after).map_err(|why| anyhow::anyhow!(why))?;
    ensure!(recorded.bytes == target, "the metadata reads back as {} bytes", recorded.bytes);
    let userdata = after_table.find("userdata").expect("userdata survived the read back");
    ensure!(userdata.bytes() >= LEAST_USERDATA, "userdata reads back as {} bytes", userdata.bytes());
    let said = format!(
        "super is {} now; {} left for data; reboot to recovery to use it",
        megabyte(target),
        megabyte(userdata.bytes())
    );
    report(&said);
    Ok(said)
}
