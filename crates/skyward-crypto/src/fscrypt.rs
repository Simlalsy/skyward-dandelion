//! Letting a key into a filesystem, so the files it was used on can be
//! read. The kernel keeps the key for the filesystem, not for any one
//! file, and names it by a hash it works out itself.

use anyhow::{bail, Context, Result};
use std::path::Path;

/// How long the name the kernel gives a key is.
pub const NAME_BYTES: usize = 16;

/// Let `raw` into the filesystem mounted at `mount`, and give the name the
/// kernel knows it by. Every file whose directory names that key can be
/// read from then on. A kernel too old for the filesystem key store (4.19,
/// FBE v1) takes the key into a session keyring instead, named by a
/// descriptor worked out from the key itself, as vold does.
#[cfg(target_os = "android")]
pub fn add_key(mount: &Path, raw: &[u8], wrapped: bool) -> Result<[u8; NAME_BYTES]> {
    // Which kind of policy the filesystem is under decides which kind of key
    // it takes. A kernel that takes the newer kind of key while the policy is
    // the older kind still leaves the files reading as scrambled names.
    #[cfg(target_os = "android")]
    {
        if policy_is_v1(mount) {
            return add_key_v1(raw, wrapped);
        }
    }
    match add_key_v2(mount, raw, wrapped) {
        Ok(name) => Ok(name),
        Err(e) if unsupported(&e) => add_key_v1(raw, wrapped),
        Err(e) => Err(e),
    }
}

/// Whether the folder is under the older kind of policy, which names its key
/// by an eight-byte descriptor the key itself gives. A kernel too old for the
/// newer query answers with ENOTTY, and one that will not say at all is taken
/// as newer, as the newer way is the one that can be told apart.
#[cfg(target_os = "android")]
fn policy_is_v1(dir: &Path) -> bool {
    use std::os::fd::AsRawFd;
    const GET_POLICY: u32 = 0xc009_6616;
    const POLICY_BYTES: usize = 24;
    let Ok(folder) = std::fs::File::open(dir) else { return false };
    let mut policy = [0u8; 8 + POLICY_BYTES];
    policy[..8].copy_from_slice(&(POLICY_BYTES as u64).to_ne_bytes());
    if unsafe { libc::ioctl(folder.as_raw_fd(), GET_POLICY as libc::Ioctl, policy.as_mut_ptr()) } != 0 {
        return matches!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ENOTTY));
    }
    // The policy gives its version first: nought names the key by descriptor.
    policy[8] == 0
}

/// Put the key in the older way, which is the way a filesystem under the
/// older kind of policy takes it. The phone's table says which kind it is
/// long before the filesystem is mounted, and the older policy cannot be
/// asked about a partition that is not mounted yet.
#[cfg(target_os = "android")]
pub fn add_key_legacy(raw: &[u8], wrapped: bool) -> Result<[u8; NAME_BYTES]> {
    add_key_v1(raw, wrapped)
}

/// Whether a refusal means the kernel does not have the newer key store at
/// all, rather than that the key was turned down.
#[cfg(target_os = "android")]
fn unsupported(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|e| matches!(e.raw_os_error(), Some(libc::ENOTTY | libc::EOPNOTSUPP)))
}

#[cfg(target_os = "android")]
fn add_key_v2(mount: &Path, raw: &[u8], wrapped: bool) -> Result<[u8; NAME_BYTES]> {
    use std::os::fd::AsRawFd;
    /// The request's fixed part, before the key itself.
    const HEADER_BYTES: usize = 80;
    /// The key is named by what the kernel makes of it rather than by
    /// anything this side chooses.
    const BY_IDENTIFIER: u32 = 2;
    /// The key is one only the storage hardware can unwrap.
    const HARDWARE_WRAPPED: u32 = 1;
    const ADD_KEY: u32 = 0xc050_6617;

    let mut arg = vec![0u8; HEADER_BYTES + raw.len()];
    arg[0..4].copy_from_slice(&BY_IDENTIFIER.to_ne_bytes());
    arg[40..44].copy_from_slice(&(raw.len() as u32).to_ne_bytes());
    if wrapped {
        arg[76..80].copy_from_slice(&HARDWARE_WRAPPED.to_ne_bytes());
    }
    arg[HEADER_BYTES..].copy_from_slice(raw);
    let dir = std::fs::File::open(mount).with_context(|| format!("open {}", mount.display()))?;
    if unsafe { libc::ioctl(dir.as_raw_fd(), ADD_KEY as libc::Ioctl, arg.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("let a key into {}", mount.display()));
    }
    let mut name = [0u8; NAME_BYTES];
    name.copy_from_slice(&arg[8..8 + NAME_BYTES]);
    Ok(name)
}

/// The older way (FBE v1), as vold's installKeyLegacy does it: a logon key
/// in a keyring named "fscrypt" in the session keyring, named by the
/// descriptor — the first eight bytes of the double SHA-512 of the key —
/// under each filesystem's prefix. The payload is a struct fscrypt_key, not
/// the bare key.
/// Whether the phone names every key it stores by the half of the key that
/// stays across starts. A key whose second half is made anew at each start
/// is named by the first half only; a phone that keeps its keys that way
/// names the user keys the same, so the answer found for one key is used
/// for all of them.
static NAMED_BY_FIRST_HALF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Say which part of a key the phone names the older kind by.
pub fn name_by_first_half(on: bool) {
    NAMED_BY_FIRST_HALF.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the phone names the older kind of key by its first half.
pub fn named_by_first_half() -> bool {
    NAMED_BY_FIRST_HALF.load(std::sync::atomic::Ordering::Relaxed)
}

/// The name the older kind of policy gives a key: the first eight bytes of
/// the double SHA-512 of the key, or of its first half where the phone names
/// a key by the half that stays.
pub fn descriptor_v1(raw: &[u8], first_half: bool) -> [u8; 8] {
    use sha2::{Digest, Sha512};
    let hashed = match first_half {
        true => &raw[..raw.len() / 2],
        false => raw,
    };
    let twice = Sha512::digest(Sha512::digest(hashed));
    let mut descriptor = [0u8; 8];
    descriptor.copy_from_slice(&twice[..8]);
    descriptor
}

#[cfg(target_os = "android")]
fn add_key_v1(raw: &[u8], wrapped: bool) -> Result<[u8; NAME_BYTES]> {
    use std::ffi::CString;
    // A wrapped key's second half changes each boot, so only the first half
    // is hashed, as vold does; where the phone names every key that way, the
    // same rule is used for the user keys.
    let descriptor = descriptor_v1(raw, wrapped || named_by_first_half());

    // struct fscrypt_key: a mode, the raw key padded to its largest size,
    // and the size.
    const MAX_KEY: usize = 64;
    let mut fs_key = [0u8; 4 + MAX_KEY + 4];
    fs_key[4..4 + raw.len()].copy_from_slice(raw);
    fs_key[4 + MAX_KEY..].copy_from_slice(&(raw.len() as u32).to_ne_bytes());

    let ring = fscrypt_keyring()?;
    let kind = CString::new("logon").expect("no nul");
    let ref_hex = hex::encode(descriptor);
    for prefix in ["ext4", "f2fs", "fscrypt"] {
        let description = CString::new(format!("{prefix}:{ref_hex}")).expect("no nul");
        let serial = unsafe {
            libc::syscall(libc::SYS_add_key, kind.as_ptr(), description.as_ptr(), fs_key.as_ptr(), fs_key.len(), ring)
        };
        if serial < 0 {
            return Err(std::io::Error::last_os_error()).with_context(|| format!("let a key into the kernel the older way ({prefix})"));
        }
    }
    let mut name = [0u8; NAME_BYTES];
    name[..8].copy_from_slice(&descriptor);
    Ok(name)
}

/// The keyring the older fscrypt keys go in: one named "fscrypt" in the
/// session keyring, made where the recovery has none yet.
/// Makes the keyring the older keys go in while there is but one thread: a
/// keyring made later lives in the credentials of the thread that made it, and
/// every other thread still reads the names the disk keeps.
#[cfg(target_os = "android")]
pub fn prepare() -> Result<()> {
    fscrypt_keyring().map(|_| ())
}

#[cfg(target_os = "android")]
fn fscrypt_keyring() -> Result<libc::c_long> {
    use std::ffi::CString;
    const KEY_SPEC_USER_KEYRING: libc::c_int = -2;
    const KEYCTL_SEARCH: libc::c_int = 10;
    let kind = CString::new("keyring").expect("no nul");
    let name = CString::new("fscrypt").expect("no nul");
    let found = unsafe {
        libc::syscall(libc::SYS_keyctl, KEYCTL_SEARCH, KEY_SPEC_USER_KEYRING, kind.as_ptr(), name.as_ptr(), 0)
    };
    if found >= 0 {
        return Ok(found);
    }
    let made = unsafe {
        libc::syscall(libc::SYS_add_key, kind.as_ptr(), name.as_ptr(), std::ptr::null::<u8>(), 0, KEY_SPEC_USER_KEYRING)
    };
    if made < 0 {
        return Err(std::io::Error::last_os_error()).context("make the keyring the older fscrypt keys go in");
    }
    Ok(made)
}

/// Whether the names and contents under `dir` read as they are: it is not
/// encrypted, or the key it is encrypted with is in the kernel. A user's
/// own files read only once that user's key is let in.
#[cfg(target_os = "android")]
pub fn unlocked(dir: &Path) -> Result<bool> {
    use std::os::fd::AsRawFd;
    const GET_POLICY: u32 = 0xc009_6616;
    const GET_KEY_STATUS: u32 = 0xc080_661a;
    /// How the first kind of policy names its key, and how the second does.
    const BY_DESCRIPTOR: u32 = 1;
    const BY_IDENTIFIER: u32 = 2;
    /// The second kind of policy is the largest: its version, three bytes
    /// of how it encrypts, four reserved, and the key's name.
    const POLICY_BYTES: usize = 24;
    const PRESENT: u32 = 2;

    let folder = std::fs::File::open(dir).with_context(|| format!("open {}", dir.display()))?;
    let mut policy = [0u8; 8 + POLICY_BYTES];
    policy[..8].copy_from_slice(&(POLICY_BYTES as u64).to_ne_bytes());
    if unsafe { libc::ioctl(folder.as_raw_fd(), GET_POLICY as libc::Ioctl, policy.as_mut_ptr()) } != 0 {
        let e = std::io::Error::last_os_error();
        // The folder is not encrypted, or its filesystem was made without
        // the means to encrypt any, as one that holds a partition the
        // phone keeps plain may be.
        if matches!(e.raw_os_error(), Some(libc::ENODATA | libc::EOPNOTSUPP)) {
            return Ok(true);
        }
        // A kernel too old for the newer policy query (4.19, FBE v1): read
        // the older policy. Whether the key is in cannot be queried there,
        // so an encrypted folder reads as still locked.
        if matches!(e.raw_os_error(), Some(libc::ENOTTY)) {
            let mut old = [0u8; 12];
            if unsafe { libc::ioctl(folder.as_raw_fd(), 0x400c_6615u32 as libc::Ioctl, old.as_mut_ptr()) } != 0 {
                let e2 = std::io::Error::last_os_error();
                if matches!(e2.raw_os_error(), Some(libc::ENODATA | libc::EOPNOTSUPP)) {
                    return Ok(true);
                }
                return Err(e2).with_context(|| format!("read how {} is encrypted", dir.display()));
            }
            return Ok(false);
        }
        return Err(e).with_context(|| format!("read how {} is encrypted", dir.display()));
    }
    let mut status = [0u8; 128];
    match policy[8] {
        0 => {
            status[..4].copy_from_slice(&BY_DESCRIPTOR.to_ne_bytes());
            status[8..16].copy_from_slice(&policy[12..20]);
        }
        2 => {
            status[..4].copy_from_slice(&BY_IDENTIFIER.to_ne_bytes());
            status[8..8 + NAME_BYTES].copy_from_slice(&policy[16..16 + NAME_BYTES]);
        }
        other => bail!("{} is encrypted under a policy of version {other}, which is not known here", dir.display()),
    }
    if unsafe { libc::ioctl(folder.as_raw_fd(), GET_KEY_STATUS as libc::Ioctl, status.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("ask whether the key for {} is in", dir.display()));
    }
    Ok(u32::from_ne_bytes(status[64..68].try_into().expect("four bytes")) == PRESENT)
}

/// Whether what a phone says about how it encrypts its files means the
/// keys are ones only the storage hardware can unwrap.
pub fn hardware_wrapped(mode: &str) -> bool {
    mode.split(['+', ':']).any(|part| part == "wrappedkey_v0")
}

/// Read the name the phone recorded for a key it let in, to check against
/// the name the kernel works out now.
pub fn recorded_name(path: &Path) -> Result<[u8; NAME_BYTES]> {
    let raw = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let mut name = [0u8; NAME_BYTES];
    match raw.len() {
        NAME_BYTES => name.copy_from_slice(&raw),
        // The older way names a key by an eight-byte descriptor.
        8 => name[..8].copy_from_slice(&raw),
        n => bail!("{} holds {n} bytes, and a key's name is {NAME_BYTES} or the older 8", path.display()),
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both hashes are checked against SHA-512 taken outside this code, so a
    /// change to the halving or the doubling of the hash shows up here.
    #[test]
    fn a_key_is_named_by_the_whole_of_it_or_by_the_half_that_stays() {
        let key: Vec<u8> = (0..64).collect();
        assert_eq!(hex::encode(descriptor_v1(&key, false)), "04334e23057a6e2d");
        assert_eq!(hex::encode(descriptor_v1(&key, true)), "572b248e70045051");
    }

    /// The rule is off until a phone's own reference says otherwise, and it
    /// stays where it is put for the rest of the run.
    #[test]
    fn the_way_the_phone_names_a_key_is_not_assumed() {
        assert!(!named_by_first_half());
        name_by_first_half(true);
        assert!(named_by_first_half());
        name_by_first_half(false);
        assert!(!named_by_first_half());
    }

    #[test]
    fn a_phone_says_whether_the_hardware_holds_the_keys() {
        assert!(hardware_wrapped("aes-256-xts:aes-256-cts:v2+inlinecrypt_optimized+wrappedkey_v0"));
        assert!(!hardware_wrapped("aes-256-xts:aes-256-cts:v2"));
        assert!(!hardware_wrapped("aes-256-xts:aes-256-cts:v2+wrappedkey_v1"));
    }

    #[test]
    fn a_name_is_read_back_only_at_its_own_length() {
        let dir = std::env::temp_dir().join(format!("skyward-fscrypt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("ref");
        std::fs::write(&good, [7u8; NAME_BYTES]).unwrap();
        assert_eq!(recorded_name(&good).unwrap(), [7u8; NAME_BYTES]);
        let short = dir.join("short");
        std::fs::write(&short, [7u8; 8]).unwrap();
        let mut want = [0u8; NAME_BYTES];
        want[..8].copy_from_slice(&[7u8; 8]);
        assert_eq!(recorded_name(&short).unwrap(), want);
        let wrong = dir.join("wrong");
        std::fs::write(&wrong, [7u8; 12]).unwrap();
        assert!(recorded_name(&wrong).is_err());
    }
}
