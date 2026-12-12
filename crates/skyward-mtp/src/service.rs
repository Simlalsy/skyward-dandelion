//! Serving MTP on a thread of its own: the function's endpoints, the
//! responder answering the computer over the storage offered, and what the
//! phone asks of the thread meanwhile.

use crate::codes::{op, response};
use crate::dataset::Command;
use crate::kernel;
use crate::responder::{Device, Incoming, Outgoing, Received, Responder, Storage, DATASET_MAX};
use crate::usb::{self, Halt, Next};
use anyhow::{anyhow, ensure, Context, Result};
use jiff::tz::TimeZone;
use skyward_sys::kmsg;
use skyward_sys::worker::{self, Teller, Told};
use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::os::unix::io::RawFd;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// What init waits for, beside adbd's own, before it binds the function this
/// process serves on its own endpoints: its descriptors are written.
const FFS_READY: &str = "sys.usb.ffs.mtp.ready";

/// How long the phone waits for the thread to give a storage back.
const GIVE_BACK: Duration = Duration::from_secs(10);

/// How long init may take to hand the port to what it offers without file
/// transfer.
const PORT_SWITCH: Duration = Duration::from_secs(5);

/// The signal the phone pokes the MTP thread with when it must hear it: the
/// kernel's own MTP function keeps the thread waiting for the computer
/// inside the kernel, where nothing this side writes wakes it.
const SIGNAL: libc::c_int = libc::SIGUSR1;

/// The handler of that signal: it only breaks the wait it falls on, so the
/// thread tells it apart from what it read.
extern "C" fn nothing(_: libc::c_int) {}

/// Let that signal break the wait it falls on, once. Without `SA_RESTART`
/// the read that waits for the computer ends with `EINTR`, and the thread
/// goes back to take in what the phone said.
fn let_signals_break_the_wait() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = nothing as *const () as usize;
        action.sa_flags = 0;
        unsafe {
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(SIGNAL, &action, std::ptr::null_mut());
        }
    });
}

/// How the function is served: on the endpoints this process holds, or on
/// the kernel's own MTP function, which moves the files itself.
enum Port {
    Ffs(usb::Port),
    Kernel(kernel::Port),
}

impl Port {
    /// Set the function up: what this kernel offers decides how, and init
    /// binds it once the property says the port is ready.
    fn open(wake: RawFd) -> Result<Port> {
        if kernel::there() {
            let port = kernel::Port::open(wake)?;
            skyward_sys::set_prop(kernel::READY, "1")?;
            Ok(Port::Kernel(port))
        } else {
            let port = usb::Port::open(wake)?;
            skyward_sys::set_prop(FFS_READY, "1")?;
            Ok(Port::Ffs(port))
        }
    }

    /// The property this port tells init about.
    fn ready(&self) -> &'static str {
        match self {
            Port::Ffs(_) => FFS_READY,
            Port::Kernel(_) => kernel::READY,
        }
    }

    /// Whether answering a file's command starts the contents, or the
    /// contents are moved first and answered after: the kernel's function
    /// takes the file straight into its own hands.
    fn answers_early(&self) -> bool {
        matches!(self, Port::Ffs(_))
    }

    fn enabled(&self) -> bool {
        match self {
            Port::Ffs(p) => p.enabled(),
            Port::Kernel(p) => p.enabled(),
        }
    }

    fn wait_enabled(&mut self) -> Result<bool> {
        match self {
            Port::Ffs(p) => p.wait_enabled(),
            Port::Kernel(p) => p.wait_enabled(),
        }
    }

    fn command(&mut self, watch: Option<RawFd>) -> Result<Next, Halt> {
        match self {
            Port::Ffs(p) => p.command(watch),
            Port::Kernel(p) => p.command(watch),
        }
    }

    fn set_pending(&mut self, tail: &[u8]) {
        match self {
            Port::Ffs(p) => p.set_pending(tail),
            Port::Kernel(p) => p.set_pending(tail),
        }
    }

    fn send_data(&mut self, code: u16, transaction: u32, payload: &[u8], stop: &mut dyn FnMut() -> bool) -> Result<(), Halt> {
        match self {
            Port::Ffs(p) => p.send_data(code, transaction, payload, stop),
            Port::Kernel(p) => p.send_data(code, transaction, payload, stop),
        }
    }

    fn send_response(&mut self, code: u16, transaction: u32, params: &[u32], stop: &mut dyn FnMut() -> bool) -> Result<(), Halt> {
        match self {
            Port::Ffs(p) => p.send_response(code, transaction, params, stop),
            Port::Kernel(p) => p.send_response(code, transaction, params, stop),
        }
    }

    fn send_file(&mut self, code: u16, transaction: u32, file: &File, offset: u64, length: u64, stop: &mut dyn FnMut() -> bool) -> Result<(), Halt> {
        match self {
            Port::Ffs(p) => p.send_file(code, transaction, file, offset, length, stop),
            Port::Kernel(p) => p.send_file(code, transaction, file, offset, length, stop),
        }
    }

    fn event(&mut self, code: u16, transaction: u32, param: u32) -> io::Result<()> {
        match self {
            Port::Ffs(p) => p.event(code, transaction, param),
            Port::Kernel(p) => p.event(code, transaction, param),
        }
    }

    fn disconnected(&mut self) -> io::Result<()> {
        match self {
            Port::Ffs(p) => p.disconnected(),
            Port::Kernel(p) => p.disconnected(),
        }
    }

    /// Read the data of a command that takes a dataset, handed to `sink` as
    /// it comes: how much was read, and why the sink stopped taking it.
    fn receive_dataset(&mut self, stop: &mut dyn FnMut() -> bool, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<(u64, Option<io::Error>), Halt> {
        match self {
            Port::Ffs(p) => {
                let (_, taken, failed) = p.receive(stop, false, sink)?;
                Ok((taken, failed))
            }
            Port::Kernel(p) => p.receive_dataset(stop, sink),
        }
    }

    /// Read the data of a command that brings a file into `file` from
    /// `offset`: how much came, and why writing it failed.
    fn receive_file(&mut self, file: &File, offset: u64, unbounded: bool, stop: &mut dyn FnMut() -> bool) -> Result<(u64, Option<io::Error>), Halt> {
        match self {
            Port::Ffs(p) => {
                let mut at = offset;
                let came = p.receive(stop, unbounded, &mut |piece| {
                    file.write_all_at(piece, at)?;
                    at += piece.len() as u64;
                    Ok(())
                });
                match came {
                    Ok((_, _, failed)) => Ok((at - offset, failed)),
                    Err(halt) => Err(halt),
                }
            }
            Port::Kernel(p) => p.receive_file(file, offset, unbounded, stop),
        }
    }
}

enum Message {
    /// Offer this storage, or none; the sender hears once nothing is under
    /// way in the storage offered before.
    Offer(Option<Storage>, Sender<()>),
    Zone(TimeZone),
    Stop,
}

/// What the phone has asked of the thread, kept until it can be done.
struct Mailbox {
    /// Readable while messages wait.
    asked: Told<Message>,
    pending: VecDeque<Message>,
    /// Set while the storage is wanted back, which ends long work on files.
    stop: Arc<AtomicBool>,
}

impl Mailbox {
    /// Take in what came.
    fn collect(&mut self) {
        self.pending.extend(self.asked.take());
    }

    /// Whether what came ends a transfer under way: the storage changes, or
    /// the service stops.
    fn urgent(&self) -> bool {
        self.pending.iter().any(|m| matches!(m, Message::Offer(..) | Message::Stop))
    }
}

/// MTP served on a thread of its own.
pub struct Service {
    /// What the phone asks of the thread, each of which wakes it.
    messages: Teller<Message>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<()>>>,
    /// The thread, for the signal that breaks the kernel's waiting; nothing
    /// is poked before the thread says which it is.
    tid: Arc<AtomicI32>,
    /// The property init waits on before binding the function served here.
    ready: &'static str,
}

impl Service {
    /// Set the MTP function up and serve it: init can bind it from now on,
    /// and the computer finds no storage until one is offered.
    pub fn start(device: Device, zone: TimeZone) -> Result<Service> {
        let (messages, asked) = worker::telling().context("make the MTP thread's wake pipe")?;
        let port = Port::open(asked.fd())?;
        let ready = port.ready();
        let stop = Arc::new(AtomicBool::new(false));
        let responder = Responder::new(device, zone, stop.clone());
        let mail = Mailbox { asked, pending: VecDeque::new(), stop: stop.clone() };
        let_signals_break_the_wait();
        let tid = Arc::new(AtomicI32::new(0));
        let mine = tid.clone();
        let thread = thread::Builder::new()
            .name("mtp".into())
            .spawn(move || {
                // Where the phone's signal finds this thread, before it can
                // wait on the computer.
                mine.store(unsafe { libc::syscall(libc::SYS_gettid) } as i32, Ordering::Relaxed);
                let mut port = port;
                let served = serve(&mut port, responder, mail);
                if let Err(e) = &served {
                    let _ = kmsg(&format!("mtp: file transfer stops: {e:#}"));
                    // The port loses the function with its descriptors, and
                    // with it adb, unless it goes to what it offers without
                    // file transfer first.
                    skyward_sys::usb::set_mtp(false);
                    if skyward_sys::prop("sys.usb.state").is_some_and(|state| skyward_sys::usb::offers_mtp(&state))
                        && let Err(e) = skyward_sys::usb::switch(skyward_sys::usb::resting(), PORT_SWITCH)
                    {
                        let _ = kmsg(&format!("mtp: the port kept file transfer: {e:#}"));
                    }
                }
                drop(port);
                served
            })
            .context("start the MTP thread")?;
        Ok(Service { messages, stop, thread: Some(thread), tid, ready })
    }

    /// Whether the thread still serves; one that failed says why once
    /// stopped.
    pub fn running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    fn send(&self, message: Message) -> Result<()> {
        ensure!(self.messages.tell(message), "the MTP thread has ended");
        self.poke();
        Ok(())
    }

    /// Poke the thread, which may be waiting for the computer inside the
    /// kernel, where the wake pipe is not read: the signal ends that wait
    /// without losing what the computer sent.
    fn poke(&self) {
        let tid = self.tid.load(Ordering::Relaxed);
        if tid > 0 {
            unsafe { libc::syscall(libc::SYS_tgkill, libc::getpid(), tid as libc::c_int, SIGNAL) };
        }
    }

    /// Offer `storage`, or none. Once this returns, nothing the computer
    /// had under way in the storage offered before goes on: a transfer is
    /// broken off and long work on files stops.
    pub fn offer(&self, storage: Option<Storage>) -> Result<()> {
        let (done, given) = mpsc::channel();
        self.stop.store(true, Ordering::Relaxed);
        self.send(Message::Offer(storage, done))?;
        given.recv_timeout(GIVE_BACK).map_err(|_| anyhow!("the MTP thread has not let go of the storage"))
    }

    /// The zone the times of files are told in.
    pub fn set_zone(&self, zone: TimeZone) -> Result<()> {
        self.send(Message::Zone(zone))
    }

    /// Stop serving. The function's descriptors go with the thread, so the
    /// port must offer the function no longer before.
    pub fn stop(mut self) -> Result<()> {
        self.end()
    }

    fn end(&mut self) -> Result<()> {
        let Some(thread) = self.thread.take() else { return Ok(()) };
        self.stop.store(true, Ordering::Relaxed);
        // A thread that has ended already says why when joined.
        let _ = self.send(Message::Stop);
        let served = thread.join().expect("the MTP thread does not panic");
        skyward_sys::set_prop(self.ready, "0")?;
        served
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Err(e) = self.end() {
            let _ = kmsg(&format!("mtp: {e:#}"));
        }
    }
}

/// How a session with the computer ended.
enum Ended {
    Disconnected,
    /// The phone asked the thread to stop.
    Stop,
}

/// The thread: wait for the computer, answer it while it stays, and do what
/// the phone asks in between, until it asks the thread to stop.
fn serve(port: &mut Port, mut r: Responder, mut mail: Mailbox) -> Result<()> {
    loop {
        if !port.enabled() && !port.wait_enabled()? {
            mail.collect();
            if attend(port, &mut r, &mut mail, 0)? {
                return Ok(());
            }
            continue;
        }
        kmsg("mtp: the computer configured the function")?;
        let ended = session(port, &mut r, &mut mail);
        r.disconnected();
        port.disconnected().context("give up what was under way")?;
        match ended? {
            Ended::Stop => return Ok(()),
            Ended::Disconnected => kmsg("mtp: the computer let the function go")?,
        }
    }
}

/// Do what the phone asked; whether it asked the thread to stop.
fn attend(port: &mut Port, r: &mut Responder, mail: &mut Mailbox, transaction: u32) -> Result<bool> {
    while let Some(message) = mail.pending.pop_front() {
        match message {
            Message::Offer(storage, done) => {
                let told = r.offer(storage).context("offer the storage")?;
                mail.stop.store(false, Ordering::Relaxed);
                for e in told {
                    port.event(e.code, transaction, e.param)?;
                }
                // The phone may have given up waiting.
                let _ = done.send(());
            }
            Message::Zone(zone) => r.set_zone(zone),
            Message::Stop => return Ok(true),
        }
    }
    Ok(false)
}

/// Answer the computer's commands until it lets the function go or the
/// phone stops the thread. Changes other programs make to the folders the
/// computer has read are told as they come.
fn session(port: &mut Port, r: &mut Responder, mail: &mut Mailbox) -> Result<Ended> {
    let mut transaction = 0;
    loop {
        let bytes = match port.command(r.fd()) {
            Ok(Next::Command(bytes)) => bytes,
            Ok(Next::Changed) => {
                for e in r.changes() {
                    port.event(e.code, transaction, e.param)?;
                }
                continue;
            }
            Ok(Next::Woken) => {
                mail.collect();
                if attend(port, r, mail, transaction)? {
                    return Ok(Ended::Stop);
                }
                continue;
            }
            Err(Halt::Disconnected) => return Ok(Ended::Disconnected),
            // A read the bus broke off is started again.
            Err(Halt::Aborted(e)) => {
                // The phone's own signal ends a read that was waiting for the
                // computer: nothing failed and nothing is lost, so only a
                // break the phone did not cause is worth saying.
                if e.kind() != io::ErrorKind::Interrupted {
                    kmsg(&format!("mtp: reading a command broke off: {e}"))?;
                }
                continue;
            }
            Err(Halt::Failed(e)) => return Err(e).context("read a command"),
            Err(halt @ (Halt::Cancelled | Halt::Stopped)) => unreachable!("waiting for a command is no transaction to end: {halt:?}"),
        };
        let Some(cmd) = Command::read(&bytes) else {
            kmsg(&format!("mtp: {} bytes came that are no command", bytes.len()))?;
            continue;
        };
        // The data of a transaction may start in the packet its command came
        // in: what follows the command's parameters is the start of it.
        let at = 12 + 4 * cmd.params.len();
        let tail = bytes.get(at..).unwrap_or_default();
        kmsg(&format!(
            "mtp: {:#06x} with {} params in {} bytes, {} after them: {:02x?}",
            cmd.code, cmd.params.len(), bytes.len(), tail.len(),
            &tail[..tail.len().min(12)]
        ))?;
        if !tail.is_empty() {
            port.set_pending(tail);
        }
        transaction = cmd.transaction;
        match answer(port, r, mail, &cmd) {
            Ok(()) => {}
            Err(Halt::Cancelled) => kmsg(&format!("mtp: the computer cancelled {:#06x}", cmd.code))?,
            Err(Halt::Stopped) => kmsg(&format!("mtp: {:#06x} stopped for the storage", cmd.code))?,
            Err(Halt::Aborted(e)) => kmsg(&format!("mtp: {:#06x} given up: {e}", cmd.code))?,
            Err(Halt::Disconnected) => return Ok(Ended::Disconnected),
            Err(Halt::Failed(e)) => return Err(e).with_context(|| format!("answer {:#06x}", cmd.code)),
        }
        mail.collect();
        if attend(port, r, mail, transaction)? {
            return Ok(Ended::Stop);
        }
        // What other programs changed and what this side wrote, told as it
        // comes rather than only when the folders followed wake the thread.
        for e in r.changes() {
            port.event(e.code, transaction, e.param)?;
        }
    }
}

/// One transaction: the data that comes with the command, the answer and
/// its data, and the response.
fn answer(port: &mut Port, r: &mut Responder, mail: &mut Mailbox, cmd: &Command) -> Result<(), Halt> {
    let mut stop = || {
        mail.collect();
        mail.urgent()
    };
    let reply = match r.incoming(cmd) {
        Incoming::None => r.answer(cmd, None),
        Incoming::Dataset => {
            let mut data = Vec::new();
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
            let (_, failed) = {
                let mut waiting = || stop() || std::time::Instant::now() > deadline;
                port.receive_dataset(&mut waiting, &mut |piece| {
                    if data.len() + piece.len() > DATASET_MAX {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "the dataset is longer than any the phone takes"));
                    }
                    data.extend_from_slice(piece);
                    Ok(())
                })?
            };
            if let Some(e) = &failed {
                kmsg(&format!("mtp: {:#06x} came with {} bytes and no more: {e}", cmd.code, data.len()))
                    .map_err(|e| Halt::Failed(io::Error::other(e)))?;
            }
            r.answer(cmd, Some(&data))
        }
        Incoming::File { file, offset, unbounded } => {
            // The kernel's function takes the file's contents as soon as the
            // command comes, without an answer in between; the endpoints this
            // process holds need one, which the computer takes as the
            // go-ahead for the data.
            if port.answers_early() {
                port.send_response(response::OK, cmd.transaction, &[], &mut stop)?;
                kmsg(&format!("mtp: {:#06x} answered before its contents come", cmd.code))
                    .map_err(|e| Halt::Failed(io::Error::other(e)))?;
            }
            let came = port.receive_file(&file, offset, unbounded, &mut stop);
            drop(file);
            let (came, failed) = match came {
                Ok(came) => came,
                Err(halt) => {
                    r.received(cmd, Received::Stopped);
                    return Err(halt);
                }
            };
            kmsg(&format!("mtp: {:#06x} came with {came} bytes", cmd.code))
                .map_err(|e| Halt::Failed(io::Error::other(e)))?;
            let outcome = match failed {
                None => Received::Done(came),
                Some(e) => Received::Failed(e),
            };
            let answered = r.received(cmd, outcome);
            if !port.answers_early() {
                // The contents are in; the computer waits for the answer.
                if let Some(reply) = answered {
                    port.send_response(reply.code, cmd.transaction, &reply.params, &mut stop)?;
                }
            }
            return Ok(());
        }
        Incoming::Refused(reply) => {
            port.receive_dataset(&mut stop, &mut |_| Ok(()))?;
            reply
        }
    };
    if let Some(why) = &reply.why {
        kmsg(&format!("mtp: {:#06x} answered {:#06x}: {why}", cmd.code, reply.code)).map_err(|e| Halt::Failed(io::Error::other(e)))?;
    }
    kmsg(&format!(
        "mtp: {:#06x} in transaction {} -> {:#06x} with {} params, {} bytes of data, why {:?}",
        cmd.code,
        cmd.transaction,
        reply.code,
        reply.params.len(),
        reply.data_len(),
        reply.why
    ))
    .map_err(|e| Halt::Failed(io::Error::other(e)))?;
    if cmd.code == op::OPEN_SESSION && reply.code == response::OK {
        kmsg("mtp: the computer opened a session").map_err(|e| Halt::Failed(io::Error::other(e)))?;
    }
    match reply.data {
        Some(Outgoing::Dataset(bytes)) => port.send_data(cmd.code, cmd.transaction, &bytes, &mut stop)?,
        Some(Outgoing::File { file, offset, length }) => port.send_file(cmd.code, cmd.transaction, &file, offset, length, &mut stop)?,
        None => {}
    }
    port.send_response(reply.code, cmd.transaction, &reply.params, &mut stop)
}
