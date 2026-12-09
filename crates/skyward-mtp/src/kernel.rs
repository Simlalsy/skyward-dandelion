//! MTP on the kernel's own function.
//!
//! MediaTek's kernels here carry the Media Transfer Protocol in `f_mtp`:
//! once `mtp.gs0` is bound, the function moves the bus and the bulk data
//! itself, and user space meets it at `/dev/mtp_usb`. Reading the node hands
//! over what the computer sent, writing sends back, and two ioctls move a
//! file's contents without copying them through this process. That is the
//! difference from the functionfs backend, where every byte passes through
//! the endpoints this process holds.

use crate::codes::container;
use crate::dataset::{self, Header};
use crate::usb::{Halt, Next};
use anyhow::{Context, Result};
use skyward_sys::kmsg;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::os::unix::io::{AsRawFd, RawFd};
use std::time::{Duration, Instant};

/// Where the kernel's MTP function is met once init has made it.
pub const NODE: &str = "/dev/mtp_usb";

/// The property init waits for before it binds the function: this process
/// has the node open and can answer from the moment the port is configured.
pub const READY: &str = "sys.usb.mtp.ready";

/// Where init makes the function, which is how this backend is found.
const FUNCTION: &str = "/config/usb_gadget/g1/functions/mtp.gs0";

/// How long the node may take to appear after the function was made.
const APPEAR: Duration = Duration::from_secs(10);

/// One transfer the kernel hands over, which it caps at its own buffer.
const BULK: usize = 16 * 1024;

/// Whether this kernel offers the function, which init makes at `on fs`.
pub fn there() -> bool {
    std::path::Path::new(FUNCTION).exists()
}

/// `struct mtp_file_range`, as the kernel lays it out on a 64-bit build:
/// `int fd`, `loff_t offset`, `int64_t length`, `uint16_t command`,
/// `uint32_t transaction_id` 鈥?thirty-two bytes with its padding.
#[repr(C)]
#[derive(Debug, Default)]
struct FileRange {
    fd: i32,
    offset: i64,
    length: i64,
    command: u16,
    transaction_id: u32,
}

/// `struct mtp_event`: how long the data is, and where it is.
#[repr(C)]
struct Event {
    length: usize,
    data: *mut u8,
}

// `_IOW('M', number, structure)` as the kernel's headers expand it on a
// 64-bit build: the direction in the top bits, the structure's size next,
// then the letter and the number. `mtp_file_range` is thirty-two bytes and
// `mtp_event` sixteen.
const MTP_RECEIVE_FILE: libc::c_int = 0x4020_4D01;
const MTP_SEND_EVENT: libc::c_int = 0x4010_4D03;
const MTP_SEND_FILE_WITH_HEADER: libc::c_int = 0x4020_4D04;
// `MTP_SEND_FILE` (number 0) sends a file's contents without a data header,
// which no answer here needs: every file goes with a header.

/// What waiting on the node ended with.
enum Ready {
    /// The computer sent something.
    Command,
    /// The phone has something to ask.
    Woken,
    /// The folders followed changed.
    Changed,
}

/// The kernel's MTP function, met at its node.
pub struct Port {
    node: File,
    /// Readable while the phone has something to ask of the function.
    wake: RawFd,
    /// What came after a command in the transfer it came in.
    pending: Vec<u8>,
}

impl Port {
    /// Open the function's node; `wake` is what the phone wakes the
    /// function's thread with.
    pub fn open(wake: RawFd) -> Result<Port> {
        let start = Instant::now();
        let node = loop {
            match OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_CLOEXEC)
                .open(NODE)
            {
                Ok(node) => break node,
                Err(_) if start.elapsed() < APPEAR => {
                    // init makes the function at `on fs`; the node comes with
                    // it, but the two need not be there at the same moment.
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(e).with_context(|| format!("open {NODE}")),
            }
        };
        Ok(Port { node, wake, pending: Vec::new() })
    }

    /// Whether the computer has configured the function. The kernel's node
    /// answers only once it has, so this is not asked of it.
    pub fn enabled(&self) -> bool {
        true
    }

    /// Wait until the computer configures the function, or the phone has
    /// something to ask: the node blocking on its own says the former.
    pub fn wait_enabled(&mut self) -> Result<bool> {
        Ok(true)
    }

    /// Poll the node, the phone's wake pipe and, where given, the folders
    /// followed.
    fn wait(&mut self, watch: Option<RawFd>) -> Result<Ready, Halt> {
        loop {
            let mut fds = [
                libc::pollfd { fd: self.node.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: self.wake, events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: watch.unwrap_or(-1), events: libc::POLLIN, revents: 0 },
            ];
            let n = unsafe { libc::poll(fds.as_mut_ptr(), 3, -1) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(Halt::Failed(e));
            }
            if fds[1].revents != 0 {
                return Ok(Ready::Woken);
            }
            if fds[2].revents != 0 {
                return Ok(Ready::Changed);
            }
            if fds[0].revents != 0 {
                return Ok(Ready::Command);
            }
        }
    }

    /// Take one transfer from the node, once it has one.
    fn transfer(&mut self) -> Result<Option<Vec<u8>>, Halt> {
        let mut buf = vec![0u8; BULK];
        match (&self.node).read(&mut buf) {
            Ok(0) => Ok(None),
            Ok(n) => {
                buf.truncate(n);
                Ok(Some(buf))
            }
            // The phone's signal broke the wait for the computer: nothing the
            // computer sent is lost, and the thread takes in what the phone
            // asked before it reads again.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(Halt::Aborted(e)),
            Err(e) => Err(halt(e)),
        }
    }

    /// The next command, or what came before it: the phone waking the
    /// thread, or `watch` having something.
    pub fn command(&mut self, watch: Option<RawFd>) -> Result<Next, Halt> {
        loop {
            match self.wait(watch)? {
                Ready::Woken => return Ok(Next::Woken),
                Ready::Changed => return Ok(Next::Changed),
                Ready::Command => {}
            }
            if let Some(bytes) = self.transfer()? && !bytes.is_empty() {
                let _ = kmsg(&format!("mtp: a command transfer of {} bytes", bytes.len()));
                return Ok(Next::Command(bytes));
            }
        }
    }

    /// The computer sends the data of a transaction in the transfer after
    /// the command: what came with the command itself is the start of it.
    pub fn set_pending(&mut self, tail: &[u8]) {
        self.pending.clear();
        self.pending.extend_from_slice(tail);
    }

    /// One transfer taken while the phone may ask the thread to stop.
    fn piece(&mut self, stop: &mut dyn FnMut() -> bool) -> Result<Vec<u8>, Halt> {
        loop {
            match self.wait(None)? {
                Ready::Woken => {
                    if stop() {
                        return Err(Halt::Stopped);
                    }
                }
                Ready::Changed | Ready::Command => {
                    if let Some(bytes) = self.transfer()? && !bytes.is_empty() {
                        return Ok(bytes);
                    }
                }
            }
        }
    }

    /// The first transfer of a data phase, which may have come with the
    /// command it belongs to.
    fn first_piece(&mut self, stop: &mut dyn FnMut() -> bool) -> Result<Vec<u8>, Halt> {
        if self.pending.is_empty() {
            self.piece(stop)
        } else {
            Ok(std::mem::take(&mut self.pending))
        }
    }

    /// Read the data phase of a command that takes a dataset: its header, and
    /// the payload after it, handed to `sink` whole.
    pub fn receive_dataset(
        &mut self,
        stop: &mut dyn FnMut() -> bool,
        sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<(u64, Option<io::Error>), Halt> {
        let first = self.first_piece(stop)?;
        let Some(header) = Header::read(&first).filter(|h| h.kind == container::DATA) else {
            self.halt();
            return Err(Halt::Aborted(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} bytes came where a data phase starts", first.len()),
            )));
        };
        // The header counts itself, and says the largest length when it
        // counts more than four GiB.
        let total = if header.length == u32::MAX { None } else { Some(u64::from(header.length)) };
        let mut bytes = first;
        while total.is_some_and(|t| (bytes.len() as u64) < t) {
            let more = self.piece(stop)?;
            if more.is_empty() {
                break;
            }
            bytes.extend_from_slice(&more);
        }
        let end = total.map_or(bytes.len(), |t| bytes.len().min(t as usize));
        let payload = &bytes[dataset::HEADER..end];
        let _ = kmsg(&format!("mtp: a dataset came with {} bytes, {} after its header", bytes.len(), payload.len()));
        let failed = sink(payload).err();
        Ok((payload.len() as u64, failed))
    }

    /// Read the data phase of a command that brings a file: its header and
    /// the first bytes, which go to `file` here, and the rest, which the
    /// kernel moves straight into it.
    pub fn receive_file(
        &mut self,
        file: &File,
        offset: u64,
        unbounded: bool,
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<(u64, Option<io::Error>), Halt> {
        let first = self.first_piece(stop)?;
        let Some(header) = Header::read(&first).filter(|h| h.kind == container::DATA) else {
            self.halt();
            return Err(Halt::Aborted(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} bytes came where a data phase starts", first.len()),
            )));
        };
        let initial = first.len() - dataset::HEADER;
        let failed = file.write_all_at(&first[dataset::HEADER..], offset).err();
        if failed.is_some() {
            // The bytes cannot go where the computer wants them: the rest
            // would only fill the disk.
            self.halt();
            return Ok((0, failed));
        }
        // What is still to come: everything, where the size is not known
        // before the contents end with a short transfer.
        let rest = if unbounded || header.length == u32::MAX {
            0xFFFF_FFFF_u64
        } else {
            u64::from(header.length)
                .saturating_sub(dataset::HEADER as u64)
                .saturating_sub(initial as u64)
        };
        if rest == 0 {
            return Ok((initial as u64, None));
        }
        let mut range = FileRange {
            fd: file.as_raw_fd(),
            offset: (offset + initial as u64) as i64,
            length: rest as i64,
            command: 0,
            transaction_id: 0,
        };
        // Safety: the structure lives for the call, and the file it names
        // stays open while the kernel has it.
        let r = unsafe { libc::ioctl(self.node.as_raw_fd(), MTP_RECEIVE_FILE, &mut range) };
        if r < 0 {
            let e = io::Error::last_os_error();
            return Ok((initial as u64, Some(e)));
        }
        Ok((initial as u64 + rest, None))
    }

    /// The data phase of a command, as one transfer.
    pub fn send_data(
        &mut self,
        code: u16,
        transaction: u32,
        payload: &[u8],
        _stop: &mut dyn FnMut() -> bool,
    ) -> Result<(), Halt> {
        let mut bytes = Vec::with_capacity(dataset::HEADER + payload.len());
        bytes.extend_from_slice(&dataset::data_header(code, transaction, payload.len() as u64));
        bytes.extend_from_slice(payload);
        self.whole(&bytes)
    }

    /// A response, which fits in a transfer.
    pub fn send_response(
        &mut self,
        code: u16,
        transaction: u32,
        params: &[u32],
        _stop: &mut dyn FnMut() -> bool,
    ) -> Result<(), Halt> {
        let bytes = dataset::short(container::RESPONSE, code, transaction, params);
        self.whole(&bytes)
    }

    /// The data phase of a command that sends a file, whose header the
    /// kernel puts in front of the contents.
    pub fn send_file(
        &mut self,
        code: u16,
        transaction: u32,
        file: &File,
        offset: u64,
        length: u64,
        _stop: &mut dyn FnMut() -> bool,
    ) -> Result<(), Halt> {
        let mut range = FileRange {
            fd: file.as_raw_fd(),
            offset: offset as i64,
            length: length as i64,
            command: code,
            transaction_id: transaction,
        };
        // Safety: as for the file coming in.
        let r = unsafe { libc::ioctl(self.node.as_raw_fd(), MTP_SEND_FILE_WITH_HEADER, &mut range) };
        if r < 0 {
            return Err(Halt::Failed(io::Error::last_os_error()));
        }
        Ok(())
    }

    /// Send `bytes` whole; the kernel ends them with a packet of nothing
    /// where they fill their last packet.
    fn whole(&mut self, bytes: &[u8]) -> Result<(), Halt> {
        (&self.node).write_all(bytes).map_err(Halt::Failed)
    }

    /// Tell the computer `code` about `param`, once it polls.
    pub fn event(&mut self, code: u16, transaction: u32, param: u32) -> io::Result<()> {
        let bytes: [u8; 16] = dataset::short(container::EVENT, code, transaction, &[param])
            .try_into()
            .expect("an event with one parameter is sixteen bytes");
        let mut event = Event { length: bytes.len(), data: bytes.as_ptr() as *mut u8 };
        // Safety: the structure and the data it names live for the call.
        let r = unsafe { libc::ioctl(self.node.as_raw_fd(), MTP_SEND_EVENT, &mut event) };
        if r < 0 {
            let e = io::Error::last_os_error();
            // No interrupt request free, or no cable: an event that cannot
            // go now is not worth stopping the service for.
            if matches!(e.raw_os_error(), Some(libc::ETIME | libc::ENODEV | libc::ECANCELED)) {
                return Ok(());
            }
            return Err(e);
        }
        Ok(())
    }

    /// The connection ended: what came with the last command goes.
    pub fn disconnected(&mut self) -> io::Result<()> {
        self.pending.clear();
        Ok(())
    }

    /// Give up whatever is under way; the kernel takes the endpoints back
    /// when the computer lets the function go.
    fn halt(&mut self) {
        self.pending.clear();
    }
}

/// Why reading the node failed.
fn halt(e: io::Error) -> Halt {
    match e.raw_os_error() {
        // The computer cancelled the transaction, configured the port again,
        // or went away: the session is over either way.
        Some(libc::ECANCELED | libc::ENODEV | libc::ESHUTDOWN | libc::EIO | libc::EPIPE) => Halt::Disconnected,
        _ => Halt::Failed(e),
    }
}
