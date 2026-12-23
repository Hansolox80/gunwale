//! The desktop's own keyring on Linux (GNOME Keyring, KWallet, KeePassXC),
//! through the freedesktop Secret Service on the session bus.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gtk::gio::{self, DBusCallFlags, DBusConnection, DBusSignalFlags};
use gtk::glib::variant::{FromVariant, ObjectPath, ToVariant, Variant};
use gtk::glib::{self, ControlFlow, MainContext, Priority};

use crate::branding;
use crate::vault::{Keyring, KeyringError};

const SERVICE: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE_IFACE: &str = "org.freedesktop.Secret.Service";
const COLLECTION_IFACE: &str = "org.freedesktop.Secret.Collection";
const ITEM_IFACE: &str = "org.freedesktop.Secret.Item";
const SESSION_IFACE: &str = "org.freedesktop.Secret.Session";
const PROMPT_IFACE: &str = "org.freedesktop.Secret.Prompt";
/// "No object" in the answers of the Secret Service.
const NOTHING: &str = "/";
const CALL_TIMEOUT_MS: i32 = 5_000;
/// How long the system may wait for the person to answer its password dialog.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(300);

/// A secret as it travels on the bus: session, parameters, value, content type.
type Secret = (ObjectPath, Vec<u8>, Vec<u8>, String);

pub fn keyring() -> Option<&'static dyn Keyring> {
    Some(&SecretService)
}

struct SecretService;

impl Keyring for SecretService {
    fn load(&self, id: &str) -> Result<Vec<u8>, KeyringError> {
        let bus = Bus::connect()?;
        let (open, locked) = bus.search(id)?;
        let Some(item) = open.first() else {
            // Some keyrings cannot say what they hold while they are locked.
            let waiting = !locked.is_empty() || !bus.locked_collections()?.is_empty();
            return Err(if waiting { KeyringError::Locked } else { KeyringError::Missing });
        };
        let session = bus.open_session()?;
        let answer = bus.call(item, ITEM_IFACE, "GetSecret", (&session,).to_variant());
        bus.close_session(&session);
        let ((_, _, value, _),) = read::<(Secret,)>(&answer?)?;
        Ok(value)
    }

    fn unlock(&self, id: &str) -> Result<(), KeyringError> {
        let bus = Bus::connect()?;
        let (open, mut locked) = bus.search(id)?;
        if !open.is_empty() {
            return Ok(());
        }
        if locked.is_empty() {
            locked = bus.locked_collections()?;
        }
        bus.unlock(&locked)
    }

    fn store(&self, id: &str, value: &[u8], ask: bool) -> Result<(), KeyringError> {
        let bus = Bus::connect()?;
        let answer = bus.call_service("ReadAlias", ("default",).to_variant())?;
        let (collection,) = read::<(ObjectPath,)>(&answer)?;
        if collection.as_str() == NOTHING {
            return Err(KeyringError::Failed("there is no default keyring".into()));
        }
        if bus.is_locked(&collection)? {
            if !ask {
                return Err(KeyringError::Locked);
            }
            bus.unlock(std::slice::from_ref(&collection))?;
        }
        let session = bus.open_session()?;
        let properties = HashMap::from([
            (format!("{ITEM_IFACE}.Label"), branding::APP_NAME.to_variant()),
            (format!("{ITEM_IFACE}.Attributes"), attributes(id).to_variant()),
        ]);
        let secret = (&session, Vec::<u8>::new(), value.to_vec(), "application/octet-stream");
        let answer = bus.call(&collection, COLLECTION_IFACE, "CreateItem", (properties, secret, true).to_variant());
        bus.close_session(&session);
        let (_, prompt) = read::<(ObjectPath, ObjectPath)>(&answer?)?;
        bus.answer_prompt(&prompt)
    }
}

fn attributes(id: &str) -> HashMap<&str, &str> {
    HashMap::from([("xdg:schema", branding::APP_ID), ("vault", id)])
}

fn read<T: FromVariant>(answer: &Variant) -> Result<T, KeyringError> {
    answer.get().ok_or_else(|| KeyringError::Failed(format!("unexpected answer {}", answer.type_())))
}

fn failed(e: impl std::fmt::Display) -> KeyringError {
    KeyringError::Failed(e.to_string())
}

struct Bus(DBusConnection);

impl Bus {
    fn connect() -> Result<Self, KeyringError> {
        gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>).map(Self).map_err(failed)
    }

    fn call(&self, path: &str, iface: &str, method: &str, args: Variant) -> Result<Variant, KeyringError> {
        self.0
            .call_sync(
                Some(SERVICE),
                path,
                iface,
                method,
                Some(&args),
                None,
                DBusCallFlags::NONE,
                CALL_TIMEOUT_MS,
                None::<&gio::Cancellable>,
            )
            .map_err(failed)
    }

    fn call_service(&self, method: &str, args: Variant) -> Result<Variant, KeyringError> {
        self.call(SERVICE_PATH, SERVICE_IFACE, method, args)
    }

    fn property<T: FromVariant>(&self, path: &str, iface: &str, name: &str) -> Result<T, KeyringError> {
        let answer = self.call(path, "org.freedesktop.DBus.Properties", "Get", (iface, name).to_variant())?;
        let (value,) = read::<(Variant,)>(&answer)?;
        read(&value)
    }

    /// The items saved under `id`: those that can be read now, and the locked ones.
    fn search(&self, id: &str) -> Result<(Vec<ObjectPath>, Vec<ObjectPath>), KeyringError> {
        read(&self.call_service("SearchItems", (attributes(id),).to_variant())?)
    }

    fn is_locked(&self, collection: &ObjectPath) -> Result<bool, KeyringError> {
        self.property(collection, COLLECTION_IFACE, "Locked")
    }

    fn locked_collections(&self) -> Result<Vec<ObjectPath>, KeyringError> {
        let all: Vec<ObjectPath> = self.property(SERVICE_PATH, SERVICE_IFACE, "Collections")?;
        Ok(all.into_iter().filter(|c| self.is_locked(c).unwrap_or(false)).collect())
    }

    /// Secrets stay inside this user's private session bus, so they travel as they are.
    fn open_session(&self) -> Result<ObjectPath, KeyringError> {
        let args = ("plain", "".to_variant()).to_variant();
        let (_, session) = read::<(Variant, ObjectPath)>(&self.call_service("OpenSession", args)?)?;
        Ok(session)
    }

    fn close_session(&self, session: &ObjectPath) {
        let _ = self.call(session, SESSION_IFACE, "Close", ().to_variant());
    }

    fn unlock(&self, objects: &[ObjectPath]) -> Result<(), KeyringError> {
        let answer = self.call_service("Unlock", (objects,).to_variant())?;
        let (_, prompt) = read::<(Vec<ObjectPath>, ObjectPath)>(&answer)?;
        self.answer_prompt(&prompt)
    }

    /// Let the system show its own dialog and wait for the person.
    fn answer_prompt(&self, prompt: &ObjectPath) -> Result<(), KeyringError> {
        if prompt.as_str() == NOTHING {
            return Ok(());
        }
        let context = MainContext::new();
        let accepted = context
            .with_thread_default(|| {
                let answer: Rc<Cell<Option<bool>>> = Rc::default();
                let completed = Rc::clone(&answer);
                let _subscription = self.0.subscribe_to_signal(
                    Some(SERVICE),
                    Some(PROMPT_IFACE),
                    Some("Completed"),
                    Some(prompt),
                    None,
                    DBusSignalFlags::NONE,
                    move |signal| {
                        let dismissed = signal.parameters.try_child_get::<bool>(0).ok().flatten();
                        completed.set(Some(dismissed == Some(false)));
                    },
                );
                self.call(prompt, PROMPT_IFACE, "Prompt", ("",).to_variant())?;
                let expired = Arc::new(AtomicBool::new(false));
                let expire = Arc::clone(&expired);
                let timeout = glib::source::timeout_source_new(PROMPT_TIMEOUT, None, Priority::DEFAULT, move || {
                    expire.store(true, Ordering::Relaxed);
                    ControlFlow::Break
                });
                timeout.attach(Some(&context));
                while answer.get().is_none() && !expired.load(Ordering::Relaxed) {
                    context.iteration(true);
                }
                timeout.destroy();
                Ok(answer.get() == Some(true))
            })
            .map_err(failed)??;
        if accepted { Ok(()) } else { Err(KeyringError::Locked) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Talks to the real keyring of the session, so it only runs when asked to:
    /// `dbus-run-session` with an unlocked GNOME Keyring is enough.
    #[test]
    #[ignore = "needs a running, unlocked keyring"]
    fn a_key_comes_back_from_the_system_keyring() {
        let id = format!("test-{}", std::process::id());
        assert_eq!(SecretService.load(&id), Err(KeyringError::Missing));
        SecretService.store(&id, &[0, 1, 255], false).expect("store");
        SecretService.store(&id, &[7; 32], false).expect("replace");
        assert_eq!(SecretService.load(&id), Ok(vec![7; 32]));
        assert_eq!(SecretService.unlock(&id), Ok(()));
    }
}
