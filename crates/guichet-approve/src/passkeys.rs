//! The passkeys that can approve, and how one is added.
//!
//! Adding one takes a code that a command prints on the machine itself. The
//! page alone can't add any.

use crate::Clock;
use crate::files;
use crate::journal::{self, Entry, Event};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use eyre::{Result, WrapErr, bail, ensure, eyre};
use jiff::{SignedDuration, Timestamp};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use webauthn_rs::prelude::{AuthenticationResult, CredentialID, Passkey, Uuid};

const FILE: &str = "passkeys.json";
const INVITATION: &str = "invitation.json";
pub const INVITATION_TIME: SignedDuration = SignedDuration::from_mins(10);

#[derive(Clone)]
pub struct Passkeys {
    dir: PathBuf,
    clock: Clock,
}

#[derive(Serialize, Deserialize)]
pub struct Saved {
    /// Tells browsers that all of them belong to the same person.
    pub user: Uuid,
    pub passkeys: Vec<Named>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Named {
    pub name: String,
    pub added: Timestamp,
    pub passkey: Passkey,
}

impl Named {
    pub fn id(&self) -> String {
        BASE64_URL_SAFE_NO_PAD.encode(self.passkey.cred_id())
    }
}

/// Permission to add one passkey. The code itself isn't saved.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invitation {
    pub name: String,
    pub expires: Timestamp,
    code: String,
}

impl Passkeys {
    pub fn new(dir: &Path, clock: Clock) -> Self {
        Self {
            dir: dir.to_path_buf(),
            clock,
        }
    }

    pub fn load(&self) -> Result<Saved> {
        Ok(read(&self.dir.join(FILE))?.unwrap_or_else(|| Saved {
            user: Uuid::new_v4(),
            passkeys: Vec::new(),
        }))
    }

    fn save(&self, saved: &Saved) -> Result<()> {
        files::replace(&self.dir.join(FILE), &serde_json::to_vec_pretty(saved)?)
    }

    /// Allow one passkey to be added. Returns the code for the page.
    pub fn invite(&self, name: &str) -> Result<String> {
        ensure!(
            (1..=40).contains(&name.len())
                && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || b" -_.".contains(&b)),
            "a name has at most 40 letters, digits, spaces, dots, dashes and underscores"
        );
        let _lock = files::lock(&self.dir)?;
        self.require_new_name(&self.load()?, name)?;
        let code = new_code()?;
        let invitation = Invitation {
            name: name.to_string(),
            expires: (self.clock)() + INVITATION_TIME,
            code: hash(&code),
        };
        let path = self.dir.join(INVITATION);
        files::replace(&path, &serde_json::to_vec(&invitation)?)?;
        Ok(code)
    }

    /// The invitation that a code belongs to, unless it was used or expired.
    pub fn invitation(&self, code: &str) -> Result<Invitation> {
        let invitation = read::<Invitation>(&self.dir.join(INVITATION))?
            .filter(|i| i.expires > (self.clock)() && i.code == hash(&normalize(code)));
        invitation.ok_or_else(|| eyre!("the code is wrong or has expired"))
    }

    /// Use up an invitation and save the passkey.
    pub fn add(&self, invitation: &Invitation, passkey: Passkey, user: Uuid) -> Result<()> {
        let _lock = files::lock(&self.dir)?;
        let path = self.dir.join(INVITATION);
        let current = read::<Invitation>(&path)?;
        ensure!(
            current.as_ref() == Some(invitation) && invitation.expires > (self.clock)(),
            "the code has expired or was used"
        );
        std::fs::remove_file(&path).wrap_err("could not use up the code")?;

        let mut saved = self.load()?;
        self.require_new_name(&saved, &invitation.name)?;
        ensure!(
            !saved.passkeys.iter().any(|p| p.passkey == passkey),
            "this passkey was already added"
        );
        let named = Named {
            name: invitation.name.clone(),
            added: (self.clock)(),
            passkey,
        };
        self.log(Event::PasskeyAdded, &named)?;
        saved.user = user;
        saved.passkeys.push(named);
        self.save(&saved)
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        let _lock = files::lock(&self.dir)?;
        let mut saved = self.load()?;
        let Some(index) = saved.passkeys.iter().position(|p| p.name == name) else {
            bail!("there is no passkey called {name:?}");
        };
        let removed = saved.passkeys.remove(index);
        self.save(&saved)?;
        self.log(Event::PasskeyRemoved, &removed)
    }

    /// Note that a passkey was used, and return it.
    ///
    /// It has to be there still: it may have been removed since the challenge.
    pub fn used(&self, result: &AuthenticationResult) -> Result<Named> {
        let _lock = files::lock(&self.dir)?;
        let mut saved = self.load()?;
        let id: &CredentialID = result.cred_id();
        let named = saved
            .passkeys
            .iter_mut()
            .find(|p| p.passkey.cred_id() == id)
            .ok_or_else(|| eyre!("this passkey was removed"))?;
        let changed = named.passkey.update_credential(result) == Some(true);
        let named = named.clone();
        if changed {
            self.save(&saved)?;
        }
        Ok(named)
    }

    fn require_new_name(&self, saved: &Saved, name: &str) -> Result<()> {
        ensure!(
            !saved.passkeys.iter().any(|p| p.name == name),
            "there already is a passkey called {name:?}"
        );
        Ok(())
    }

    fn log(&self, event: Event, named: &Named) -> Result<()> {
        let entry = Entry {
            at: (self.clock)(),
            event,
            passkey: named.name.clone(),
            passkey_id: named.id(),
            confirmation: None,
            repository: None,
            number: None,
            commit: None,
            on: Vec::new(),
            check_run: None,
            detail: None,
        };
        journal::append(&self.dir, &entry)
    }
}

/// `None` if there is no such file. A damaged one is an error, never empty.
fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match std::fs::read(path) {
        Ok(text) => serde_json::from_slice(&text)
            .map(Some)
            .wrap_err_with(|| format!("{} is damaged", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).wrap_err_with(|| format!("could not read {}", path.display())),
    }
}

/// Without letters that look like digits.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// 60 random bits, which is far more than anyone can try in ten minutes.
fn new_code() -> Result<String> {
    let mut random = [0; 12];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| eyre!("the system has no random numbers"))?;
    Ok(random
        .iter()
        .map(|b| ALPHABET[usize::from(b % 32)] as char)
        .collect())
}

fn normalize(code: &str) -> String {
    code.chars()
        .filter(|c| !matches!(c, ' ' | '-'))
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect()
}

/// Comparing hashes gives nothing away through the time it takes.
fn hash(code: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(digest(&SHA256, code.as_bytes()))
}

/// The code in groups, which are easier to copy by hand.
pub fn grouped(code: &str) -> String {
    let groups: Vec<_> = code
        .as_bytes()
        .chunks(4)
        .map(String::from_utf8_lossy)
        .collect();
    groups.join("-")
}
