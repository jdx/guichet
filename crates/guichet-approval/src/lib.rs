//! Shared passkey policy. Callers keep challenges private, single-use and bound
//! to the exact operation and credential being confirmed.
//!
//! [`done`] decides what an earlier confirmation covers.

pub mod desk;
pub mod done;
pub mod github;
pub mod journal;
pub mod later;
pub mod link;
pub mod list;
pub mod look;
pub mod page;
pub mod pending;
pub mod risk;
pub mod settings;
pub mod text;
pub mod view;

use jdx_err::{Result, WrapErr, ensure, err};
use serde::Deserialize;
pub use webauthn_rs::prelude::*;

pub const CHALLENGE_SECONDS: u64 = 120;

pub fn relying_party(origin: &Url) -> Result<Webauthn> {
    let host = origin.host_str().unwrap_or_default();
    let webauthn = WebauthnBuilder::new(host, origin)
        .and_then(|builder| {
            builder
                .rp_name("Guichet Approvals")
                .timeout(std::time::Duration::from_secs(CHALLENGE_SECONDS))
                .build()
        })
        .wrap_err("passkeys can't be used with this url")?;
    Ok(webauthn)
}

pub fn verify(
    webauthn: &Webauthn,
    credential: &PublicKeyCredential,
    challenge: &PasskeyAuthentication,
) -> Result<AuthenticationResult> {
    require_own_page(credential.response.client_data_json.as_ref())
        .wrap_err("the passkey wasn't accepted. Nothing was changed")?;
    let result = webauthn
        .finish_passkey_authentication(credential, challenge)
        .map_err(|e| err!("the passkey wasn't accepted ({e}). Nothing was changed"))?;
    ensure!(
        result.user_verified(),
        "the passkey didn't check who you are. Nothing was changed"
    );
    Ok(result)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn register(
    webauthn: &Webauthn,
    credential: &RegisterPublicKeyCredential,
    challenge: &PasskeyRegistration,
) -> Result<Passkey> {
    require_own_page(credential.response.client_data_json.as_ref())
        .wrap_err("the passkey wasn't accepted. No passkey was added")?;
    let passkey = webauthn
        .finish_passkey_registration(credential, challenge)
        .map_err(|e| err!("the passkey wasn't accepted ({e}). No passkey was added"))?;
    Ok(passkey)
}

/// Refuse an answer that was given inside another site's page.
///
/// `webauthn-rs` checks this only when a passkey is added.
fn require_own_page(client_data: &[u8]) -> Result<()> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ClientData {
        #[serde(default)]
        cross_origin: bool,
        top_origin: Option<serde_json::Value>,
    }
    let data: ClientData =
        serde_json::from_slice(client_data).wrap_err("its answer has an unexpected form")?;
    ensure!(
        !data.cross_origin && data.top_origin.is_none(),
        "it was used inside another site"
    );
    Ok(())
}

#[cfg(target_arch = "wasm32")]
mod worker;
