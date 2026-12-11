//! Keeping what logd holds in a file, so that a reboot does not take it.
//!
//! logd keeps the entries programs write to `/dev/socket/logdw` in memory,
//! and Android's own system writes a copy to disk through a `logcatd`
//! service this ramdisk does not carry. What logd holds can be read the way
//! liblog's own reader does it: a line of text on the packet socket
//! `/dev/socket/logdr` asking for the entries, then one packet per entry
//! back. This module does that and appends the entries to a file on a
//! partition the phone's own table mounts, so that what a boot logged is
//! still there when the next one starts.
//!
//! The times in the file are UTC, as the clock the recovery sets from the
//! RTC is: the phone's own logd keeps its entries in UTC too, and a reader
//! converts them to the zone it shows.

use std::path::PathBuf;

/// The buffers a reader asks for: the main one, the system's and the crash
/// buffer's. The event and statistics buffers hold binary records, not the
/// priority, tag and text this file keeps, and the kernel buffer is empty
/// here — the recovery's own lines go to the kernel log and are kept by
/// [`skyward_sys::keep_log`] already.
const LIDS: &str = " lids=0,3,4";

/// The bytes logd puts before the priority, the tag and the text of an
/// entry it hands a reader: its length, the header's own length, who wrote
/// it, when, which buffer it went to, and as whom.
const HEADER: usize = 28;

/// The name this run's entries are kept under, and the name the run before
/// keeps, as Android's own recovery names them.
#[cfg(target_os = "android")]
pub const LOG: &str = "log";
#[cfg(target_os = "android")]
pub const LAST_LOG: &str = "last_log";

/// The most bytes one file is let grow to before it turns over: the cache
/// partition holds far more, but a log nothing prunes should not fill it.
#[cfg(target_os = "android")]
pub const TURNS_OVER: u64 = 4 * 1024 * 1024;

/// An entry as logd holds it: who wrote it, when, and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub pid: i32,
    pub tid: u32,
    /// Realtime seconds since 1970, as the writer's clock said.
    pub seconds: u32,
    pub nanoseconds: u32,
    /// `ANDROID_LOG_*`: the priority the text was written at.
    pub priority: u8,
    pub tag: String,
    pub text: String,
}

/// The entry in `packet`, or `None` when the packet is not one logd would
/// send: a reader's packet holds at least the header, the header's own
/// length says where the priority, the tag and the text begin, and the tag
/// and the text are written with a nul after each.
pub fn parse(packet: &[u8]) -> Option<Entry> {
    if packet.len() < HEADER {
        return None;
    }
    let hdr = u16::from_ne_bytes(packet[2..4].try_into().ok()?) as usize;
    if hdr < HEADER || hdr >= packet.len() {
        return None;
    }
    let pid = i32::from_ne_bytes(packet[4..8].try_into().ok()?);
    let tid = u32::from_ne_bytes(packet[8..12].try_into().ok()?);
    let seconds = u32::from_ne_bytes(packet[12..16].try_into().ok()?);
    let nanoseconds = u32::from_ne_bytes(packet[16..20].try_into().ok()?);
    let body = &packet[hdr..];
    let (&priority, rest) = body.split_first()?;
    // The tag ends at its first nul, and the text follows it, up to the
    // packet's end when it has no nul of its own.
    let tag_end = rest.iter().position(|b| *b == 0)?;
    let tag = String::from_utf8_lossy(&rest[..tag_end]).into_owned();
    let after = &rest[tag_end + 1..];
    let text_end = after.iter().position(|b| *b == 0).unwrap_or(after.len());
    let text = String::from_utf8_lossy(&after[..text_end]).into_owned();
    Some(Entry { pid, tid, seconds, nanoseconds, priority, tag, text })
}

/// What the priority letter is in a log line, as logcat writes it.
fn priority_letter(priority: u8) -> char {
    match priority & 7 {
        3 => 'D',
        4 => 'I',
        5 => 'W',
        6 => 'E',
        7 => 'F',
        _ => 'V',
    }
}

/// The year, month, day, hour, minute and second `seconds` names, in UTC.
/// Howard Hinnant's `civil_from_days`, which is the arithmetic a date needs
/// and nothing more.
pub fn civil(seconds: u32) -> (i64, u32, u32, u32, u32, u32) {
    let secs = seconds as i64;
    let days = secs.div_euclid(86_400);
    let of_day = secs.rem_euclid(86_400);
    let (hour, minute, second) = (of_day / 3_600, of_day % 3_600 / 60, of_day % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month as u32, day as u32, hour as u32, minute as u32, second as u32)
}

/// Puts `entry` in the one line the file keeps for it, as logcat would show
/// it: the time, the writer, the priority letter, the tag and the text.
pub fn line(entry: &Entry) -> String {
    let (year, month, day, hour, minute, second) = civil(entry.seconds);
    let text: String = entry.text.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
    format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.{ms:03} {pid:>5} {tid:>5} {p} {tag}: {text}",
        ms = entry.nanoseconds / 1_000_000,
        pid = entry.pid,
        tid = entry.tid,
        p = priority_letter(entry.priority),
        tag = entry.tag,
        text = text.trim_end(),
    )
}

/// Where this run's entries are kept, once the partition they are on is
/// mounted and the file a run before kept has been turned over.
#[cfg(target_os = "android")]
pub fn keep(logs: &skyward_config::Logs) -> anyhow::Result<PathBuf> {
    use anyhow::{ensure, Context};

    let partition = skyward_block::fstab::mount(&logs.partition)?;
    let folder = PathBuf::from(&logs.folder);
    ensure!(
        folder.starts_with(&partition),
        "[logs] folder {} is not on {}, which {} mounts",
        folder.display(),
        logs.partition,
        partition.display()
    );
    std::fs::create_dir_all(&folder).with_context(|| format!("make {}", folder.display()))?;
    // What the run before left is turned over rather than appended to, so
    // that one boot's log is read as one boot's.
    let log = folder.join(LOG);
    if log.exists() {
        std::fs::rename(&log, folder.join(LAST_LOG)).with_context(|| format!("turn over {}", log.display()))?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .with_context(|| format!("open {}", log.display()))?;
    let kept = folder.clone();
    std::thread::Builder::new().name("logfile".into()).spawn(move || {
        if let Err(e) = follow(&kept, file) {
            let _ = skyward_sys::kmsg(&format!("the log is not kept in {}: {e:#}", kept.display()));
        }
    })?;
    Ok(log)
}

/// Ask logd for the entries it holds from before this reader connected, then
/// every entry after, and put each in the file.
#[cfg(target_os = "android")]
fn follow(folder: &std::path::Path, mut log: std::fs::File) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::Write;

    let mut written = log.metadata().map(|m| m.len()).unwrap_or(0);
    let mut packet = [0u8; 4096];
    {
        // What it held before this reader was there: the boot's own start,
        // the kernel's lines and the phone's first programs among them.
        let mut dump = reader().context("open logd's reader socket")?;
        dump.write_all(format!("dumpAndClose{LIDS}").as_bytes()).context("ask for what logd holds")?;
        loop {
            let n = std::io::Read::read(&mut dump, &mut packet).context("read what logd holds")?;
            if n == 0 {
                break;
            }
            put(folder, &mut log, &mut written, &packet[..n])?;
        }
    }
    // And everything from here on.
    let mut stream = reader().context("open logd's reader socket again")?;
    stream.write_all(format!("stream{LIDS}").as_bytes()).context("ask logd to follow")?;
    loop {
        let n = std::io::Read::read(&mut stream, &mut packet).context("read what logd writes")?;
        if n == 0 {
            return Ok(()); // logd stopped, or closed the reader
        }
        put(folder, &mut log, &mut written, &packet[..n])?;
    }
}

/// Put one packet in the file, turning it over when it has grown to
/// [`TURNS_OVER`]: what this run kept so far then becomes `last_log`.
#[cfg(target_os = "android")]
fn put(folder: &std::path::Path, log: &mut std::fs::File, written: &mut u64, packet: &[u8]) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::Write;

    let Some(entry) = parse(packet) else { return Ok(()) };
    let mut line = line(&entry);
    line.push('\n');
    if *written + line.len() as u64 > TURNS_OVER {
        let log_path = folder.join(LOG);
        let _ = std::fs::rename(&log_path, folder.join(LAST_LOG));
        *log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .with_context(|| format!("open {}", log_path.display()))?;
        *written = 0;
    }
    log.write_all(line.as_bytes()).context("write a line of the log")?;
    log.flush().context("flush the log")?;
    *written += line.len() as u64;
    Ok(())
}

/// A reader's socket to logd, which is a packet socket: liblog's own reader
/// makes one the same way, since the standard library's streams are streams.
#[cfg(target_os = "android")]
fn reader() -> std::io::Result<std::os::unix::net::UnixStream> {
    use std::os::unix::io::FromRawFd;

    const AT: &str = "/dev/socket/logdr";
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (at, b) in AT.bytes().enumerate() {
        address.sun_path[at] = b as libc::c_char;
    }
    let address_len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    let connected = unsafe { libc::connect(fd, &address as *const _ as *const libc::sockaddr, address_len) };
    if connected < 0 {
        let e = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(e);
    }
    Ok(unsafe { std::os::unix::net::UnixStream::from_raw_fd(fd) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A packet of the shape logd hands a reader: the header, then the
    /// priority, the tag and the text with a nul after each.
    fn packet(priority: u8, tag: &str, text: &str) -> Vec<u8> {
        let mut body = vec![priority];
        body.extend_from_slice(tag.as_bytes());
        body.push(0);
        body.extend_from_slice(text.as_bytes());
        body.push(0);
        let mut packet = vec![0u8; HEADER];
        packet[2..4].copy_from_slice(&(HEADER as u16).to_ne_bytes());
        packet[4..8].copy_from_slice(&981i32.to_ne_bytes());
        packet[8..12].copy_from_slice(&981u32.to_ne_bytes());
        packet[12..16].copy_from_slice(&1_796_989_329u32.to_ne_bytes());
        packet[16..20].copy_from_slice(&735_238_186u32.to_ne_bytes());
        packet.extend_from_slice(&body);
        packet
    }

    #[test]
    fn a_packet_logd_hands_a_reader_is_read_whole() {
        let entry = parse(&packet(4, "skyward", "skyward logd probe")).unwrap();
        assert_eq!((entry.pid, entry.tid), (981, 981));
        assert_eq!(entry.priority, 4);
        assert_eq!(entry.tag, "skyward");
        assert_eq!(entry.text, "skyward logd probe");
    }

    #[test]
    fn a_packet_that_is_not_one_is_refused() {
        assert_eq!(parse(&[]), None, "no header");
        assert_eq!(parse(&[0u8; HEADER]), None, "a header saying where the text begins, with none");
        let mut short = packet(4, "t", "x");
        short[2..4].copy_from_slice(&(4u16).to_ne_bytes());
        assert_eq!(parse(&short), None, "the text does not begin inside the packet");
    }

    #[test]
    fn a_date_is_the_one_the_seconds_name() {
        assert_eq!((civil(0).0, civil(0).1, civil(0).2), (1970, 1, 1));
        let (year, month, day, hour, minute, second) = civil(1_796_989_329);
        assert_eq!((year, month, day, hour, minute, second), (2026, 12, 11, 11, 42, 9), "in UTC");
    }

    #[test]
    fn a_line_says_the_time_who_and_what() {
        let entry = parse(&packet(4, "skyward", "skyward logd probe")).unwrap();
        assert_eq!(
            line(&entry),
            "2026-12-11 11:42:09.735   981   981 I skyward: skyward logd probe",
            "as logcat writes it"
        );
    }

    #[test]
    fn a_text_of_several_lines_stays_one_line() {
        let entry = parse(&packet(5, "init", "first\nsecond")).unwrap();
        assert_eq!(line(&entry), "2026-12-11 11:42:09.735   981   981 W init: first second");
    }
}