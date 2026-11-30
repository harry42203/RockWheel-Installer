//! Where the Last.fm session is kept: the macOS Keychain, the Windows
//! Credential Manager, the Linux desktop's keyring (the Secret Service:
//! GNOME Keyring, KWallet), or memory (tests). The session key never goes
//! into a file of ours, a log or a report.

use crate::api::Session;
use std::sync::Mutex;

/// The Keychain service, the Credential Manager target and the keyring
/// item's `service` attribute
pub const SERVICE: &str = "io.github.ssarkisy.rockwheel-installer.lastfm";

pub trait SessionStore {
    fn load(&self) -> Result<Option<Session>, String>;
    fn save(&self, s: &Session) -> Result<(), String>;
    fn clear(&self) -> Result<(), String>;
}

#[cfg_attr(not(any(target_os = "macos", windows, target_os = "linux")), allow(dead_code))]
fn to_blob(s: &Session) -> Vec<u8> {
    serde_json::to_vec(s).expect("a session serialises")
}

#[cfg_attr(not(any(target_os = "macos", windows, target_os = "linux")), allow(dead_code))]
fn from_blob(b: &[u8]) -> Result<Session, String> {
    serde_json::from_slice(b).map_err(|_| "the stored Last.fm session is unreadable".to_string())
}

/// For tests and dry runs
#[derive(Default)]
pub struct MemoryStore(Mutex<Option<Session>>);

impl SessionStore for MemoryStore {
    fn load(&self) -> Result<Option<Session>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, s: &Session) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(s.clone());
        Ok(())
    }
    fn clear(&self) -> Result<(), String> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

/// The store of this system
pub fn system_store() -> Box<dyn SessionStore> {
    #[cfg(target_os = "macos")]
    return Box::new(keychain::Keychain);
    #[cfg(windows)]
    return Box::new(credman::CredentialManager);
    #[cfg(target_os = "linux")]
    return Box::new(keyring::Keyring);
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    return Box::new(Unsupported);
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
struct Unsupported;

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
impl SessionStore for Unsupported {
    fn load(&self) -> Result<Option<Session>, String> {
        Err("no session store on this system".into())
    }
    fn save(&self, _: &Session) -> Result<(), String> {
        Err("no session store on this system".into())
    }
    fn clear(&self) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(target_os = "macos")]
pub mod keychain {
    //! A generic password in the login keychain: service [`SERVICE`],
    //! account "session", the session as JSON. macOS ties access to the
    //! program that created the item: a differently signed build asks the
    //! person once.
    use super::*;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    const ACCOUNT: &str = "session";
    /// errSecItemNotFound
    const NOT_FOUND: i32 = -25300;

    pub struct Keychain;

    impl SessionStore for Keychain {
        fn load(&self) -> Result<Option<Session>, String> {
            match get_generic_password(SERVICE, ACCOUNT) {
                Ok(b) => from_blob(&b).map(Some),
                Err(e) if e.code() == NOT_FOUND => Ok(None),
                Err(e) => Err(format!("Keychain: {e}")),
            }
        }
        fn save(&self, s: &Session) -> Result<(), String> {
            set_generic_password(SERVICE, ACCOUNT, &to_blob(s)).map_err(|e| format!("Keychain: {e}"))
        }
        fn clear(&self) -> Result<(), String> {
            match delete_generic_password(SERVICE, ACCOUNT) {
                Ok(()) => Ok(()),
                Err(e) if e.code() == NOT_FOUND => Ok(()),
                Err(e) => Err(format!("Keychain: {e}")),
            }
        }
    }
}

#[cfg(windows)]
pub mod credman {
    //! A generic credential, target [`SERVICE`], kept on this computer for
    //! this Windows user (`CRED_PERSIST_LOCAL_MACHINE`, not roamed). The
    //! user-name field shows the Last.fm name in Credential Manager.
    use super::*;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };

    pub struct CredentialManager;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    impl SessionStore for CredentialManager {
        fn load(&self) -> Result<Option<Session>, String> {
            let target = wide(SERVICE);
            let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
            // SAFETY: target is NUL-terminated; on success cred points to a
            // block that CredFree releases, read before it is freed
            unsafe {
                if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) == 0 {
                    let err = GetLastError();
                    return if err == ERROR_NOT_FOUND {
                        Ok(None)
                    } else {
                        Err(format!("Credential Manager: error {err}"))
                    };
                }
                let c = &*cred;
                let blob = if c.CredentialBlob.is_null() {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
                        .to_vec()
                };
                CredFree(cred as *const _);
                from_blob(&blob).map(Some)
            }
        }

        fn save(&self, s: &Session) -> Result<(), String> {
            let mut target = wide(SERVICE);
            let mut user = wide(&s.name);
            let mut blob = to_blob(s);
            let cred = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: target.as_mut_ptr(),
                CredentialBlobSize: blob.len() as u32,
                CredentialBlob: blob.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                UserName: user.as_mut_ptr(),
                ..Default::default()
            };
            // SAFETY: every pointer refers to a live buffer above
            if unsafe { CredWriteW(&cred, 0) } == 0 {
                return Err(format!("Credential Manager: error {}", unsafe { GetLastError() }));
            }
            Ok(())
        }

        fn clear(&self) -> Result<(), String> {
            let target = wide(SERVICE);
            // SAFETY: target is NUL-terminated
            if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_NOT_FOUND {
                    return Err(format!("Credential Manager: error {err}"));
                }
            }
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
pub mod keyring {
    //! An item in the desktop's keyring through the Secret Service, over the
    //! session bus: GNOME Keyring, KWallet, KeePassXC, whichever the desktop
    //! runs. Attributes `service` [`SERVICE`] and `account` "session", as the
    //! Keychain item's; its label is the name keyring apps show; the
    //! session as JSON, sent encrypted on the bus (Diffie-Hellman, in Rust).
    //! A locked keyring is unlocked first: the desktop asks for its password
    //! in its own dialog.
    use super::*;
    use dbus_secret_service::{EncryptionType, Error, SecretService};
    use std::collections::HashMap;

    const ACCOUNT: &str = "session";
    /// What keyring apps (Passwords and Keys, KWalletManager) list it as
    pub const LABEL: &str = "RockWheel Last.fm";
    /// The Secret Service's own type for text: KWallet keeps nothing else
    const CONTENT_TYPE: &str = "text/plain";

    pub struct Keyring;

    fn attributes() -> HashMap<&'static str, &'static str> {
        HashMap::from([("service", SERVICE), ("account", ACCOUNT)])
    }

    fn said(e: Error) -> String {
        match e {
            Error::Unavailable => "the desktop has no keyring (Secret Service) to keep the Last.fm session in".into(),
            Error::Prompt => "the keyring stayed locked: its password wasn't given".into(),
            e => format!("Secret Service: {e}"),
        }
    }

    fn connect() -> Result<SecretService, String> {
        SecretService::connect(EncryptionType::Dh).map_err(said)
    }

    impl SessionStore for Keyring {
        fn load(&self) -> Result<Option<Session>, String> {
            let ss = connect()?;
            let found = ss.search_items(attributes()).map_err(said)?;
            let Some(item) = found.unlocked.first().or(found.locked.first()) else { return Ok(None) };
            item.ensure_unlocked().map_err(said)?;
            from_blob(&item.get_secret().map_err(said)?).map(Some)
        }

        fn save(&self, s: &Session) -> Result<(), String> {
            let ss = connect()?;
            // the default keyring ("login"), else the first there is
            let c = match ss.get_default_collection() {
                Ok(c) => c,
                Err(Error::NoResult) => ss.get_any_collection().map_err(said)?,
                Err(e) => return Err(said(e)),
            };
            c.ensure_unlocked().map_err(said)?;
            // replace: one item, whatever was signed in before
            c.create_item(LABEL, attributes(), &to_blob(s), true, CONTENT_TYPE).map_err(said)?;
            Ok(())
        }

        fn clear(&self) -> Result<(), String> {
            let ss = match connect() {
                Ok(ss) => ss,
                // no keyring, nothing kept in one
                Err(_) => return Ok(()),
            };
            let found = ss.search_items(attributes()).map_err(said)?;
            for item in found.unlocked.iter().chain(found.locked.iter()) {
                item.ensure_unlocked().map_err(said)?;
                item.delete().map_err(said)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trip() {
        let m = MemoryStore::default();
        assert_eq!(m.load().unwrap(), None);
        let s = Session { name: "someone".into(), key: "k".into() };
        m.save(&s).unwrap();
        assert_eq!(m.load().unwrap(), Some(s));
        m.clear().unwrap();
        assert_eq!(m.load().unwrap(), None);
    }

    #[test]
    fn blob_round_trip() {
        let s = Session { name: "Ä".into(), key: "k\"".into() };
        assert_eq!(from_blob(&to_blob(&s)).unwrap(), s);
        assert!(from_blob(b"garbage").is_err());
    }

    /// The desktop's keyring keeps, gives back, replaces and forgets the
    /// session. Takes the running Secret Service (a desktop session, or
    /// gnome-keyring-daemon in `dbus-run-session`); it may ask to unlock it.
    /// `cargo test -p rw-lastfm --lib store -- --ignored`
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a Secret Service on the session bus"]
    fn keyring_round_trip() {
        let k = keyring::Keyring;
        k.clear().unwrap();
        assert_eq!(k.load().unwrap(), None);
        let s = Session { name: "someone".into(), key: "k\"Ä".into() };
        k.save(&s).unwrap();
        assert_eq!(k.load().unwrap(), Some(s));
        let t = Session { name: "someone else".into(), key: "k2".into() };
        k.save(&t).unwrap();
        assert_eq!(k.load().unwrap(), Some(t));
        k.clear().unwrap();
        assert_eq!(k.load().unwrap(), None);
        k.clear().unwrap();
    }
}
