//! The older key service, keymaster@4.0 over HIDL, which a phone whose
//! firmware predates KeyMint serves (MediaTek's beanpod on the Helio G25).
//! It does the same AES-GCM unwrapping the newer KeyMint does, but the
//! operation is a number rather than a binder object, and the parameters are
//! structures with a union and a blob rather than the newer layout's parcels.
//!
//! The wire format is not the C++ one: structures are laid out field by field,
//! each number aligned the way the far side's writer aligns it, so a
//! KeyParameter is 32 bytes — the tag, the union's discriminant, the union's
//! eight-byte value, then the blob's 16-byte frame at offset 16. A
//! HardwareAuthToken is 56 bytes ending in its mac frame. Both were measured
//! against the phone: only this pair of sizes lets a call through.

#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use crate::token::Token;
use anyhow::{Context, Result};
use skyward_binder::driver::{Binder, Handle};
use skyward_binder::hidl::{self, Answer, Message};

pub const HARDWARE_SERVICE: &str = "android.hardware.keymaster@4.0::IKeymasterDevice";
const INSTANCE: &str = "default";
const DEVICE: &str = HARDWARE_SERVICE;

const GET_HARDWARE_INFO: u32 = 1;
const GET_KEY_CHARACTERISTICS: u32 = 9;
const UPGRADE_KEY: u32 = 12;
const BEGIN: u32 = 16;
const UPDATE: u32 = 17;
const FINISH: u32 = 18;
const ABORT: u32 = 19;

const KEY_REQUIRES_UPGRADE: i32 = -62;
const PURPOSE_DECRYPT: u32 = 1;
const BLOCK_MODE_GCM: u32 = 32;
const PADDING_NONE: u32 = 1;
const NONCE_BYTES: usize = 12;

// Tag values: TagType in the high nibble, the number in the low bits.
const TAG_BLOCK_MODE: u32 = 0x2000_0004;
const TAG_PADDING: u32 = 0x2000_0006;
const TAG_MAC_LENGTH: u32 = 0x3000_03EB;
const TAG_APPLICATION_ID: u32 = 0x9000_0259;
const TAG_NONCE: u32 = 0x9000_03E9;

// Which arm of IntegerParams a value is written as.
const DISC_BLOCK_MODE: u32 = 1;
const DISC_PADDING_MODE: u32 = 2;
const DISC_INTEGER: u32 = 12;

/// How much room one parameter takes in the array the service reads.
const PARAM_BYTES: usize = 32;

/// Where the blob's frame sits inside a parameter, which the service names
/// when it asks for those bytes among the call's addresses.
const PARAM_BLOB: u64 = 16;

/// A run as the phone's own libraries hold one in memory: where the bytes are,
/// how many there are, and whether whoever holds it frees them.
const FRAME_BYTES: usize = 16;

/// The key service's refusal, carrying its ErrorCode so the caller can tell
/// a key that needs renewing from any other refusal.
#[derive(Debug)]
struct Refused(i32);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the key service refused with code {}", self.0)
    }
}

impl std::error::Error for Refused {}

/// What the phone says about its key hardware.
pub struct Hardware {
    pub version: i32,
    pub security_level: i32,
    pub name: String,
    pub author: String,
}

pub struct Keymaster<'a> {
    device: Handle<'a>,
}

impl<'a> Keymaster<'a> {
    pub fn open(hardware: &'a Binder) -> Result<Keymaster<'a>> {
        let device = hidl::find(hardware, HARDWARE_SERVICE, INSTANCE)?
            .with_context(|| format!("{HARDWARE_SERVICE} is not running; the phone's key service has to be started first"))?;
        Ok(Keymaster { device })
    }

    pub fn hardware(&self) -> Result<Hardware> {
        let reply = self.device.transact(GET_HARDWARE_INFO, &Message::call(DEVICE)).context("ask the key service about itself")?;
        let mut read = Answer::new(reply.bytes());
        read.status().context("ask the key service about itself")?;
        let security_level = read.i32()?;
        let name = read.text().context("read the key service's name")?;
        let author = read.text().context("read the key service's author")?;
        Ok(Hardware { version: 4, security_level, name, author })
    }

    /// A keymaster@4.0 storage key is not wrapped for inline encryption, so
    /// the key the service gives back is already the one to use.
    pub fn ephemeral_storage_key(&self, key: &[u8]) -> Result<Vec<u8>> {
        Ok(key.to_vec())
    }

    /// The characteristics a key blob carries, read back from the service. A
    /// storage key's application id is among them, which is the surest way to
    /// learn what the blob was bound to when it will not open.
    pub fn authorizations(&self, key_blob: &[u8], app_id: &[u8]) -> Result<Vec<(i32, i64)>> {
        let mut call = Message::call(DEVICE);
        call.bytes(key_blob);
        call.bytes(app_id);
        call.bytes(&[]);
        let reply = self.device.transact(GET_KEY_CHARACTERISTICS, &call).context("ask what the key is bound to")?;
        let mut read = Answer::new(reply.bytes());
        read.status().context("ask what the key is bound to")?;
        let error = read.i32().context("read the key service's answer")?;
        if error != 0 {
            return Err(Refused(error)).context("ask what the key is bound to");
        }
        let sets = read.pointed().context("read the sets of characteristics")?;
        let mut out = Vec::new();
        let mut report = String::new();
        let (sets, _) = sets.as_chunks::<FRAME_BYTES>();
        for set in sets {
            let mut inner = Answer::new(set);
            let Ok(params) = inner.pointed() else { continue };
            let (params, _) = params.as_chunks::<PARAM_BYTES>();
            for param in params {
                let tag = i32::from_le_bytes(param[0..4].try_into().expect("four bytes"));
                let arm = u32::from_le_bytes(param[4..8].try_into().expect("four bytes"));
                let value = i64::from_le_bytes(param[8..16].try_into().expect("eight bytes"));
                let blob = Answer::new(&param[16..]).pointed().unwrap_or_default();
                if tag == TAG_APPLICATION_ID as i32 {
                    let hexed: String = blob.iter().map(|b| format!("{b:02x}")).collect();
                    report.push_str(&format!("application id, {} bytes: {hexed}\n", blob.len()));
                } else {
                    report.push_str(&format!("tag {tag:#x} arm {arm} value {value}\n"));
                }
                out.push((tag, value));
            }
        }
        let _ = std::fs::write("/skyward/run/characteristics.txt", report);
        Ok(out)
    }

    pub fn gcm_decrypt(&self, key_blob: &[u8], app_id: &[u8], nonce: &[u8], body: &[u8], note: Option<&Token>) -> Result<Vec<u8>> {
        let operation = match self.begin(key_blob, app_id, nonce, note) {
            Ok(operation) => operation,
            Err(e) if e.downcast_ref::<Refused>().is_some_and(|r| r.0 == KEY_REQUIRES_UPGRADE) => {
                let renewed = self.upgrade(key_blob, app_id, nonce).context("renew the key for the firmware running now")?;
                self.begin(&renewed, app_id, nonce, note)?
            }
            Err(e) => {
                // A refused blob explains itself better through what it says
                // about its own binding than through the refusal alone.
                if let Err(why) = self.authorizations(key_blob, app_id) {
                    let _ = std::fs::write("/skyward/run/characteristics.txt", format!("could not read what the key says about itself: {why:#}\n"));
                }
                return Err(e);
            }
        };
        let mut out = self.update(operation, body)?;
        out.extend_from_slice(&self.finish(operation)?);
        Ok(out)
    }

    pub fn usable(&self, key_blob: &[u8], app_id: &[u8]) -> Result<()> {
        let operation = self.begin(key_blob, app_id, &[0; NONCE_BYTES], None)?;
        self.abort(operation)
    }

    /// The parameters an AES-GCM decryption is opened with, as the array of
    /// KeyParameter structures the older service takes.
    fn gcm_params(call: &mut Message, app_id: &[u8], nonce: &[u8]) {
        let nonce_at = call.hold(nonce.to_vec());
        let app_id_at = if app_id.is_empty() { None } else { Some(call.hold(app_id.to_vec())) };
        let mut array = Vec::new();
        let mut nested = Vec::new();
        push_enum(call, &mut array, &mut nested, TAG_BLOCK_MODE, DISC_BLOCK_MODE, BLOCK_MODE_GCM);
        push_enum(call, &mut array, &mut nested, TAG_PADDING, DISC_PADDING_MODE, PADDING_NONE);
        push_enum(call, &mut array, &mut nested, TAG_MAC_LENGTH, DISC_INTEGER, 128);
        if let Some(at) = app_id_at {
            push_blob(&mut array, &mut nested, TAG_APPLICATION_ID, at, app_id.len());
        }
        push_blob(&mut array, &mut nested, TAG_NONCE, nonce_at, nonce.len());
        let count = array.len() / PARAM_BYTES;
        call.struct_vec(array, count, nested);
    }

    fn begin(&self, key_blob: &[u8], app_id: &[u8], nonce: &[u8], note: Option<&Token>) -> Result<u64> {
        let mut call = Message::call(DEVICE);
        call.u32(PURPOSE_DECRYPT);
        call.bytes(key_blob);
        Self::gcm_params(&mut call, app_id, nonce);
        auth_token(&mut call, note);
        let reply = self.device.transact(BEGIN, &call).context("start a decryption")?;
        let mut read = Answer::new(reply.bytes());
        read.status().context("start a decryption")?;
        let error = read.i32().context("read the key service's answer")?;
        if error != 0 {
            return Err(Refused(error)).context("start a decryption");
        }
        read.pointed().context("read the parameters the decryption came back with")?;
        let handle = read.u64().context("read the decryption's handle")?;
        // What went and what came back, so the layout of the answer can be
        // read off the phone itself rather than guessed at.
        let _ = std::fs::write("/skyward/run/begin.request", call.written());
        let _ = std::fs::write("/skyward/run/begin.reply", reply.bytes());
        let _ = std::fs::write("/skyward/run/begin.handle", handle.to_le_bytes());
        Ok(handle)
    }

    fn upgrade(&self, key_blob: &[u8], app_id: &[u8], nonce: &[u8]) -> Result<Vec<u8>> {
        let mut call = Message::call(DEVICE);
        call.bytes(key_blob);
        Self::gcm_params(&mut call, app_id, nonce);
        let reply = self.device.transact(UPGRADE_KEY, &call).context("renew the key")?;
        let mut read = Answer::new(reply.bytes());
        read.status().context("renew the key")?;
        let error = read.i32().context("read the key service's answer")?;
        if error != 0 {
            return Err(Refused(error)).context("renew the key");
        }
        Ok(read.pointed().context("read the renewed key")?.to_vec())
    }

    fn update(&self, operation: u64, input: &[u8]) -> Result<Vec<u8>> {
        let mut call = Message::call(DEVICE);
        call.u64(operation);
        call.struct_vec(Vec::new(), 0, Vec::new());
        call.bytes(input);
        auth_token(&mut call, None);
        verification_token(&mut call);
        let reply = self.device.transact(UPDATE, &call).context("feed the decryption")?;
        let mut read = Answer::new(reply.bytes());
        read.status().context("feed the decryption")?;
        let error = read.i32().context("read the key service's answer")?;
        if error != 0 {
            return Err(Refused(error)).context("feed the decryption");
        }
        read.i32().context("read how much the decryption took")?;
        read.pointed().context("read the parameters the decryption came back with")?;
        Ok(read.pointed().context("read what the decryption gave back")?.to_vec())
    }

    fn finish(&self, operation: u64) -> Result<Vec<u8>> {
        let mut call = Message::call(DEVICE);
        call.u64(operation);
        call.struct_vec(Vec::new(), 0, Vec::new());
        call.bytes(&[]);
        call.bytes(&[]);
        auth_token(&mut call, None);
        verification_token(&mut call);
        let reply = self.device.transact(FINISH, &call).context("close the decryption")?;
        let mut read = Answer::new(reply.bytes());
        read.status().context("close the decryption, which is where a wrong key is refused")?;
        let error = read.i32().context("read the key service's answer")?;
        if error != 0 {
            return Err(Refused(error)).context("close the decryption");
        }
        read.pointed().context("read the parameters the decryption came back with")?;
        Ok(read.pointed().context("read what the decryption ended with")?.to_vec())
    }

    fn abort(&self, operation: u64) -> Result<()> {
        let mut call = Message::call(DEVICE);
        call.u64(operation);
        let reply = self.device.transact(ABORT, &call).context("drop the decryption")?;
        let mut read = Answer::new(reply.bytes());
        read.status().context("drop the decryption")?;
        let error = read.i32().context("read the key service's answer")?;
        if error != 0 {
            return Err(Refused(error)).context("drop the decryption");
        }
        Ok(())
    }
}

/// One KeyParameter whose value is an enum or a 32-bit number, written into
/// the union arm; its blob is left empty.
fn push_enum(call: &mut Message, array: &mut Vec<u8>, nested: &mut Vec<(u64, u64, usize)>, tag: u32, disc: u32, value: u32) {
    let start = array.len();
    array.extend_from_slice(&tag.to_le_bytes());
    array.extend_from_slice(&disc.to_le_bytes());
    array.extend_from_slice(&(value as u64).to_le_bytes());
    // Even an empty blob is a child buffer the far side reads by name; without
    // its buffer object the read runs into the next parameter's and is refused.
    let at = call.hold(Vec::new());
    array.extend_from_slice(&at.to_le_bytes());
    array.extend_from_slice(&[0; 8]);
    nested.push((start as u64 + PARAM_BLOB, at, 0));
    debug_assert_eq!(array.len() - start, PARAM_BYTES);
}

/// One KeyParameter whose value is a blob; the union is left zeroed and the
/// blob's frame points at bytes the call holds, named for the driver to fix.
fn push_blob(array: &mut Vec<u8>, nested: &mut Vec<(u64, u64, usize)>, tag: u32, at: u64, len: usize) {
    let start = array.len();
    array.extend_from_slice(&tag.to_le_bytes());
    // A tag that carries bytes selects no arm of the union; both stay zero.
    array.extend_from_slice(&[0; 4]);
    array.extend_from_slice(&[0; 8]);
    array.extend_from_slice(&at.to_le_bytes());
    array.extend_from_slice(&(len as u32).to_le_bytes());
    array.extend_from_slice(&[0; 4]);
    nested.push((start as u64 + PARAM_BLOB, at, len));
    debug_assert_eq!(array.len() - start, PARAM_BYTES);
}

/// The HardwareAuthToken the service is shown: the note the secure world
/// wrote when the user answered their screen lock, or an empty one.
fn auth_token(call: &mut Message, note: Option<&Token>) {
    // The token is a buffer of its own; the mac it carries is a child buffer
    // named by the offset of its pointer field (40) within the token. Even an
    // empty mac needs that child buffer object, or the far side's read of it
    // runs off the end of the objects and refuses the whole call.
    let (challenge, user, authenticator, kind, when, mac) = match note {
        Some(t) => (t.challenge as u64, t.user as u64, t.authenticator as u64, t.kind as u32, t.when as u64, t.mac.as_slice()),
        None => (0, 0, 0, 0, 0, &[][..]),
    };
    let mut token = Vec::with_capacity(56);
    token.extend_from_slice(&challenge.to_le_bytes());
    token.extend_from_slice(&user.to_le_bytes());
    token.extend_from_slice(&authenticator.to_le_bytes());
    token.extend_from_slice(&kind.to_le_bytes());
    token.extend_from_slice(&[0; 4]);
    token.extend_from_slice(&when.to_le_bytes());
    let at = call.hold(mac.to_vec());
    token.extend_from_slice(&at.to_le_bytes());
    token.extend_from_slice(&(mac.len() as u32).to_le_bytes());
    token.extend_from_slice(&[0; 4]);
    call.embedded_struct(token, vec![(40, at, mac.len())]);
}

/// An empty VerificationToken: no parameters verified and no mac. Both are
/// frames the far side reads by name, so both need a buffer among the call's
/// addresses even when they are empty.
fn verification_token(call: &mut Message) {
    let mut token = Vec::with_capacity(56);
    token.extend_from_slice(&[0; 16]);
    let params = call.hold(Vec::new());
    token.extend_from_slice(&params.to_le_bytes());
    // The parameters' count and ownership, the security level, and the padding
    // that puts the mac's frame on an eight-byte boundary.
    token.extend_from_slice(&[0; 16]);
    let mac = call.hold(Vec::new());
    token.extend_from_slice(&mac.to_le_bytes());
    token.extend_from_slice(&[0; 8]);
    debug_assert_eq!(token.len(), 56);
    call.embedded_struct(token, vec![(16, params, 0), (40, mac, 0)]);
}