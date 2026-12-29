//! Challenge state stays inside one Durable Object, never in the browser.
use super::*;
use wasm_bindgen::prelude::*;

/// Dropping the object also invalidates the outstanding confirmation.
#[wasm_bindgen]
pub struct Challenge {
    webauthn: Webauthn,
    state: PasskeyAuthentication,
    options: String,
}

#[wasm_bindgen]
impl Challenge {
    #[wasm_bindgen(constructor)]
    pub fn new(origin: &str, enrolled: &str) -> Result<Challenge, JsError> {
        let webauthn =
            relying_party(&Url::parse(origin)?).map_err(|_| JsError::new("bad origin"))?;
        let passkey: Passkey = serde_json::from_str(enrolled)?;
        let (options, state) = webauthn.start_passkey_authentication(&[passkey])?;
        Ok(Self {
            webauthn,
            state,
            options: serde_json::to_string(&options)?,
        })
    }
    pub fn options(&self) -> String {
        self.options.clone()
    }
    pub fn lifetime(&self) -> u32 {
        CHALLENGE_SECONDS as u32
    }
    pub fn finish(self, response: &str) -> Result<u32, JsError> {
        let credential = serde_json::from_str(response)?;
        let result = verify(&self.webauthn, &credential, &self.state)
            .map_err(|_| JsError::new("passkey refused"))?;
        Ok(result.counter())
    }
}
