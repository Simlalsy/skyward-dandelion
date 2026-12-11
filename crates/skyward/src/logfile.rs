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
pub const LOG: &str = "log";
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
    let text: String = entry.text.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
    row(entry.seconds as u64, entry.nanoseconds, entry.pid, entry.tid as i64, priority_letter(entry.priority), &entry.tag, &text)
}

/// One line of the file, which every writer in it shares the shape of: the
/// time, who wrote it, the priority letter, the tag and the text, with the
/// text kept to a line of its own.
fn row(seconds: u64, nanoseconds: u32, pid: i32, tid: i64, letter: char, tag: &str, text: &str) -> String {
    let (year, month, day, hour, minute, second) = civil(u32::try_from(seconds).unwrap_or(u32::MAX));
    format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.{ms:03} {pid:>5} {tid:>5} {letter} {tag}: {text}",
        ms = nanoseconds / 1_000_000,
        pid = pid,
        tid = tid,
        letter = letter,
        tag = tag,
        text = text.trim_end(),
    )
}

/// A record of the kernel's own log, as `/dev/kmsg` hands it a reader: the
/// priority as the kernel numbers it, the record's own number, the
/// microseconds since the phone started, and the text after the semicolon
/// that ends the header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kernel {
    /// The kernel's own level, `KERN_*`: 0 is an emergency and 7 a debug
    /// line.
    pub level: u8,
    /// The record's number, which every piece of one record shares.
    pub seq: u64,
    pub microseconds: u64,
    pub text: String,
}

/// The record in `line`, or `None` when the line is not one `/dev/kmsg`
/// would send: `pri,seq,usec,flags;text`.
pub fn kernel_record(line: &str) -> Option<Kernel> {
    let (head, text) = line.split_once(';')?;
    let mut fields = head.split(',');
    let priority: u32 = fields.next()?.trim().parse().ok()?;
    let seq: u64 = fields.next()?.trim().parse().ok()?;
    let microseconds: u64 = fields.next()?.trim().parse().ok()?;
    let _flags = fields.next()?;
    Some(Kernel { level: (priority & 7) as u8, seq, microseconds, text: text.trim_start().to_string() })
}

/// The pieces of the kernel's records put back together. A record longer
/// than the reader's buffer comes as more than one line, and every line of
/// it carries the record's number: a line with the number of the one before
/// is part of that record, and a line with a new number means the record
/// before it is whole.
#[derive(Default)]
struct Records {
    held: Option<Kernel>,
}

impl Records {
    /// The completed record, when `next` begins a new one: what was held is
    /// returned and `next` takes its place, or the text of `next` is added
    /// to what is held when it is another piece of the same record.
    fn push(&mut self, next: Kernel) -> Option<Kernel> {
        match &mut self.held {
            Some(held) if held.seq == next.seq => {
                held.text.push_str(&next.text);
                None
            }
            _ => self.held.replace(next),
        }
    }

    /// The record still held: it is whole when nothing follows it.
    fn flush(&mut self) -> Option<Kernel> {
        self.held.take()
    }
}

/// The kernel's levels put in the letters logcat uses: its emergencies,
/// alerts and criticals are failures, its errors are errors, and its debug
/// lines are debug.
fn kernel_letter(level: u8) -> char {
    match level & 7 {
        0..=2 => 'F',
        3 => 'E',
        4 => 'W',
        5 | 6 => 'I',
        _ => 'D',
    }
}

/// The line the file keeps for a kernel record. The kernel does not say
/// which process a record is about, so the writer's columns are zero, as
/// logcat shows them for a line that came from the kernel.
pub fn kernel_line(record: &Kernel, boot: u64) -> String {
    let seconds = boot + record.microseconds / 1_000_000;
    // The record names microseconds; the line's milliseconds are a thousand
    // of those, and the rest of the microsecond is below what it shows.
    let nanoseconds = ((record.microseconds % 1_000_000) * 1_000) as u32;
    let text: String = record.text.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
    row(seconds, nanoseconds, 0, 0, kernel_letter(record.level), "kernel", &text)
}

/// Turn the files over: this run's `log` becomes `last_log`, the runs before
/// it move down one name each — `last_log.1`, `last_log.2` — and the oldest
/// is deleted, so that a folder nothing prunes holds `previous` runs besides
/// this one.
pub fn turn_over(folder: &std::path::Path, previous: usize) -> anyhow::Result<std::path::PathBuf> {
    use anyhow::Context;

    let named = |runs: usize| {
        if runs == 0 {
            folder.join(LAST_LOG)
        } else {
            folder.join(format!("{LAST_LOG}.{runs}"))
        }
    };
    let _ = std::fs::remove_file(named(previous.saturating_sub(1)));
    for runs in (1..previous).rev() {
        if named(runs - 1).exists() {
            let _ = std::fs::rename(named(runs - 1), named(runs));
        }
    }
    let log = folder.join(LOG);
    if log.exists() {
        std::fs::rename(&log, named(0)).with_context(|| format!("turn over {}", log.display()))?;
    }
    Ok(log)
}

/// Where this run's entries are kept, once the partition they are on is
/// mounted and the file a run before kept has been turned over.
#[cfg(target_os = "android")]
pub fn keep(logs: &skyward_config::Logs) -> anyhow::Result<std::path::PathBuf> {
    use anyhow::{ensure, Context};

    let partition = skyward_block::fstab::mount(&logs.partition)?;
    let folder = std::path::PathBuf::from(&logs.folder);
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
    let log = turn_over(&folder, logs.previous)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .with_context(|| format!("open {}", log.display()))?;
    let written = file.metadata().map(|m| m.len()).unwrap_or(0);
    let kept = std::sync::Arc::new(Kept {
        folder: folder.clone(),
        log: std::sync::Mutex::new(file),
        written: std::sync::Mutex::new(written),
    });

    // The kernel's own log first: it is the part logd's buffers do not hold.
    // Its records name the time since the phone started, and the clock the
    // file is written in is the realtime one, so where the two meet is the
    // moment the phone started. What the ring holds from before this reader
    // is put in the file here, before the thread that follows it is started,
    // so that a file opens with the kernel's first words.
    let boot = boot_epoch();
    let mut ring = kernel_start(&kept, boot).context("start the kernel's log")?;
    let following = kept.clone();
    std::thread::Builder::new().name("kernel log".into()).spawn(move || {
        if let Err(e) = kernel_follow(&mut ring, &following, boot) {
            let _ = skyward_sys::kmsg(&format!("the kernel's log is not kept in {}: {e:#}", following.folder.display()));
        }
    })?;

    let following = kept.clone();
    std::thread::Builder::new().name("logfile".into()).spawn(move || {
        if let Err(e) = follow(&following) {
            let _ = skyward_sys::kmsg(&format!("the log is not kept in {}: {e:#}", following.folder.display()));
        }
    })?;
    Ok(log)
}

/// The file this run's lines go in, shared by the two writers: the kernel's
/// own log and what logd holds. Each line is written whole, and the file is
/// turned over when it has grown to [`TURNS_OVER`].
#[cfg(target_os = "android")]
struct Kept {
    folder: std::path::PathBuf,
    log: std::sync::Mutex<std::fs::File>,
    written: std::sync::Mutex<u64>,
}

#[cfg(target_os = "android")]
impl Kept {
    /// Put one line in the file, turning it over when it has grown to
    /// [`TURNS_OVER`]: what this run kept so far then becomes `last_log`.
    fn put(&self, line: &str) -> anyhow::Result<()> {
        use anyhow::Context;
        use std::io::Write;

        let mut text = String::with_capacity(line.len() + 1);
        text.push_str(line);
        text.push('\n');
        // The kernel's writer and logd's are two threads, and a line is not
        // to be cut in two by the other's: the counters and the file are
        // taken one after the other.
        let mut written = self.written.lock().expect("the count is not poisoned");
        let mut log = self.log.lock().expect("the log is not poisoned");
        if *written + text.len() as u64 > TURNS_OVER {
            let path = self.folder.join(LOG);
            let _ = std::fs::rename(&path, self.folder.join(LAST_LOG));
            *log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .with_context(|| format!("open {}", path.display()))?;
            *written = 0;
        }
        log.write_all(text.as_bytes()).context("write a line of the log")?;
        log.flush().context("flush the log")?;
        *written += text.len() as u64;
        Ok(())
    }
}

/// Where `/dev/kmsg` hands its records: the kernel's ring buffer, which is
/// what `/proc/kmsg` copies but which more than one reader may follow.
#[cfg(target_os = "android")]
const KMSG: &str = "/dev/kmsg";

/// The same path, as the kernel's `open` takes it.
#[cfg(target_os = "android")]
const DEVKMSG: &std::ffi::CStr = c"/dev/kmsg";

/// The most of the kernel's log the file starts with. The ring may hold more
/// than this and the whole of it would crowd out what the phone's programs
/// logged, so only its last part is kept.
#[cfg(target_os = "android")]
const KERNEL_AT_START: usize = 1024 * 1024;

/// The epoch second the phone started in, as its own clock tells it.
#[cfg(target_os = "android")]
fn boot_epoch() -> u64 {
    let mut now: libc::timespec = unsafe { std::mem::zeroed() };
    let mut up: libc::timespec = unsafe { std::mem::zeroed() };
    let read = unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut now) };
    let since = unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut up) };
    if read != 0 || since != 0 {
        return 0;
    }
    (now.tv_sec as u64).saturating_sub(up.tv_sec.max(0) as u64)
}

/// Open the kernel's log and put what its ring still holds from the boot's
/// start in the file, then hand the ring on to [`kernel_follow`]: it is read
/// without blocking until it is empty, so that the start is taken and no
/// record is waited for.
#[cfg(target_os = "android")]
fn kernel_start(kept: &Kept, boot: u64) -> anyhow::Result<std::fs::File> {
    use anyhow::Context;
    use std::os::unix::io::FromRawFd;

    let fd = unsafe { libc::open(DEVKMSG.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("open {KMSG}"));
    }
    let mut ring = unsafe { std::fs::File::from_raw_fd(fd) };
    let mut buffer = vec![0u8; 8192];
    let mut records = Records::default();

    // What the ring holds from before this reader was here.
    let mut start: Vec<String> = Vec::new();
    let mut held = 0usize;
    let hold = |start: &mut Vec<String>, held: &mut usize, record: Kernel| {
        let line = kernel_line(&record, boot);
        *held += line.len() + 1;
        start.push(line);
    };
    loop {
        match std::io::Read::read(&mut ring, &mut buffer) {
            Ok(n) if n > 0 => {
                for line in String::from_utf8_lossy(&buffer[..n]).lines() {
                    let Some(record) = kernel_record(line) else { continue };
                    if let Some(done) = records.push(record) {
                        hold(&mut start, &mut held, done);
                    }
                }
                // The ring is a ring: what is over the file's share of it
                // goes from the front, the newest being what a reader wants.
                while held > KERNEL_AT_START && !start.is_empty() {
                    held -= start.remove(0).len() + 1;
                }
            }
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => return Err(e).context("read the kernel's log"),
        }
    }
    // Nothing follows what is still held, so it is whole.
    if let Some(record) = records.flush() {
        hold(&mut start, &mut held, record);
    }
    for line in &start {
        kept.put(line)?;
    }
    // What the ring held is behind the reader now: a read waits for the next
    // record rather than finding the old ones again.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags >= 0 {
        unsafe { libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) };
    }
    Ok(ring)
}

/// Follow the kernel's own log from where [`kernel_start`] left it, putting
/// each record in the file as the kernel writes it.
#[cfg(target_os = "android")]
fn kernel_follow(ring: &mut std::fs::File, kept: &Kept, boot: u64) -> anyhow::Result<()> {
    use anyhow::Context;

    let mut buffer = vec![0u8; 8192];
    let mut records = Records::default();
    loop {
        let n = std::io::Read::read(ring, &mut buffer).context("read the kernel's log")?;
        if n == 0 {
            return Ok(()); // the ring is gone
        }
        for line in String::from_utf8_lossy(&buffer[..n]).lines() {
            let Some(record) = kernel_record(line) else { continue };
            if let Some(done) = records.push(record) {
                kept.put(&kernel_line(&done, boot))?;
            }
        }
    }
}

/// Ask logd for the entries it holds from before this reader connected, then
/// every entry after, and put each in the file.
#[cfg(target_os = "android")]
fn follow(kept: &Kept) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::Write;

    let mut packet = [0u8; 4096];
    {
        // What it held before this reader was there: the boot's own start
        // and the phone's first programs among it.
        let mut dump = reader().context("open logd's reader socket")?;
        dump.write_all(format!("dumpAndClose{LIDS}").as_bytes()).context("ask for what logd holds")?;
        loop {
            let n = std::io::Read::read(&mut dump, &mut packet).context("read what logd holds")?;
            if n == 0 {
                break;
            }
            if let Some(entry) = parse(&packet[..n]) {
                kept.put(&line(&entry))?;
            }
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
        if let Some(entry) = parse(&packet[..n]) {
            kept.put(&line(&entry))?;
        }
    }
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

    #[test]
    fn a_kernel_record_is_read_for_its_level_its_number_and_its_age() {
        // As /dev/kmsg hands one: the priority, the record's number, the
        // microseconds since the phone started, the flags and the text.
        let record = kernel_record("6,1234,4567890,-;[mtk] charger ready").unwrap();
        assert_eq!((record.level, record.seq, record.microseconds), (6, 1234, 4_567_890));
        assert_eq!(record.text, "[mtk] charger ready");
        assert_eq!(kernel_record("no header here"), None);
    }

    #[test]
    fn a_record_too_long_for_one_read_is_put_back_together() {
        // The pieces of one record carry the same number; the record is
        // whole when a line with a new number starts.
        let mut records = Records::default();
        assert_eq!(records.push(kernel_record("4,7,1000,-;first part ").unwrap()), None);
        assert_eq!(records.push(kernel_record("4,7,1000,-;second part").unwrap()), None);
        assert_eq!(records.flush().unwrap().text, "first part second part");
        // A record that follows returns the one before it.
        assert_eq!(records.push(kernel_record("4,8,2000,-;one").unwrap()), None);
        let done = records.push(kernel_record("4,9,3000,-;two").unwrap()).unwrap();
        assert_eq!((done.seq, done.text.as_str()), (8, "one"));
        assert_eq!(records.flush().unwrap().text, "two");
    }

    #[test]
    fn a_kernel_line_says_the_time_the_phone_started_and_what_the_kernel_said() {
        // The kernel counts from the start of the phone, the file from 1970.
        let boot = 1_796_989_329 - 90; // ninety seconds into the phone's life
        let record = kernel_record("4,77,90123456,-;[mtk] charger ready").unwrap();
        // 90 seconds and 123 milliseconds, as the microseconds name them.
        assert_eq!(kernel_line(&record, boot), "2026-12-11 11:42:09.123     0     0 W kernel: [mtk] charger ready");
    }

    #[test]
    fn the_kernels_levels_are_letters_as_logcat_writes_them() {
        assert_eq!(kernel_letter(0), 'F', "an emergency");
        assert_eq!(kernel_letter(3), 'E', "an error");
        assert_eq!(kernel_letter(4), 'W', "a warning");
        assert_eq!(kernel_letter(6), 'I', "a notice");
        assert_eq!(kernel_letter(7), 'D', "a debug line");
    }

    #[test]
    fn the_run_before_is_kept_and_the_one_before_that_when_asked() {
        let folder = std::env::temp_dir().join(format!("skyward-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();

        // First run: there is nothing to turn over.
        turn_over(&folder, 2).unwrap();
        std::fs::write(folder.join("log"), "first").unwrap();

        // Second run: the first becomes last_log.
        turn_over(&folder, 2).unwrap();
        assert_eq!(std::fs::read_to_string(folder.join("last_log")).unwrap(), "first");
        std::fs::write(folder.join("log"), "second").unwrap();

        // Third run: the first moves down to last_log.1.
        turn_over(&folder, 2).unwrap();
        assert_eq!(std::fs::read_to_string(folder.join("last_log")).unwrap(), "second");
        assert_eq!(std::fs::read_to_string(folder.join("last_log.1")).unwrap(), "first");
        std::fs::write(folder.join("log"), "third").unwrap();

        // Fourth: the oldest goes rather than being kept for ever.
        turn_over(&folder, 2).unwrap();
        assert_eq!(std::fs::read_to_string(folder.join("last_log")).unwrap(), "third");
        assert_eq!(std::fs::read_to_string(folder.join("last_log.1")).unwrap(), "second");
        assert!(!folder.join("last_log.2").exists(), "two runs are kept, and no more");

        let _ = std::fs::remove_dir_all(&folder);
    }
}