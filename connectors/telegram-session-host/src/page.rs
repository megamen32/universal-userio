//! The page where a person allows a product to use their own Telegram account and signs in.
//! It is the only place that shows the QR code and takes the cloud password.
use super::{links::Links, *};
use base64::{engine::general_purpose::STANDARD, Engine as _};

pub(super) const PATH: &str = "/account-link/";
const PAGE: &str = include_str!("account-link.html");
const BODY: usize = 4096;

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::getrandom(&mut bytes).map_err(|_| anyhow::anyhow!("random"))?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The QR code as an image of the page's own policy (`img-src data:`).
fn image(text: &str) -> Result<String> {
    let code = qrcode::QrCode::new(text).map_err(|_| anyhow::anyhow!("qr"))?;
    let svg = code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(256, 256)
        .build();
    Ok(format!(
        "data:image/svg+xml;base64,{}",
        STANDARD.encode(svg)
    ))
}

fn header<'a>(req: &'a Request, name: &'static str) -> &'a str {
    let found = req.headers().iter().find(|h| h.field.equiv(name));
    found.map_or("", |h| h.value.as_str())
}

/// What the page is told, and the cookie that binds the link to this browser.
type Answer = Option<(V, Option<String>)>;

impl Links {
    pub(super) fn page(&self, mut req: Request, path: &str) {
        let (mut kind, mut extra) = ("application/json", vec![]);
        let (status, body) = if req.method() == &Method::Get && path == PATH {
            let Ok(nonce) = random::<18>().map(|bytes| STANDARD.encode(bytes)) else {
                return reply(req, 503, V::Null);
            };
            kind = "text/html; charset=utf-8";
            extra.push(("Content-Security-Policy", format!("default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; connect-src 'self'; img-src data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")));
            (200, PAGE.replace("__NONCE__", &nonce))
        } else if req.method() != &Method::Post {
            (405, "{}".into())
        } else if header(&req, "Origin") != self.origin
            || header(&req, "Content-Type") != "application/json"
        {
            (403, "{}".into())
        } else {
            match self.browser(&mut req, &path[PATH.len()..]) {
                Ok(Some((view, cookie))) => {
                    extra.extend(cookie.map(|c| ("Set-Cookie", c)));
                    (200, view.to_string())
                }
                Ok(None) => (403, json!({"error":"link_unavailable"}).to_string()),
                // Not a refusal: the page keeps what it shows and asks again.
                Err(_) => (503, json!({"error":"temporarily_unavailable"}).to_string()),
            }
        };
        let mut response = Response::from_string(body).with_status_code(status);
        extra.extend([
            ("Content-Type", kind.into()),
            ("Cache-Control", "no-store".into()),
            ("Referrer-Policy", "no-referrer".into()),
            ("X-Content-Type-Options", "nosniff".into()),
        ]);
        for (name, value) in extra {
            response.add_header(Header::from_bytes(name, value).unwrap());
        }
        let _ = req.respond(response);
    }

    /// `None` is a refusal, an error is an outage.
    fn browser(&self, req: &mut Request, op: &str) -> Result<Answer> {
        let known = ["claim", "status", "consent", "password", "cancel", "revoke"];
        if !known.contains(&op) || req.body_length().is_none_or(|n| n > BODY) {
            return Ok(None);
        }
        let Ok(input) = serde_json::from_reader::<_, V>(req.as_reader()) else {
            return Ok(None);
        };
        if op == "claim" {
            let cookie = hex(&random::<32>()?);
            let browser = hex(&Sha256::digest(&cookie));
            let claim = json!({"ticket":input["ticket"],"browser":browser});
            return Ok(self.core("claim", &claim)?.map(|view| {
                let id = view["request_id"].as_str().unwrap_or_default();
                let cookie = format!("__Host-link-{id}={cookie}; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=31536000");
                (view, Some(cookie))
            }));
        }
        let id = input["request_id"].as_str().unwrap_or_default();
        if !links::is_id(id) {
            return Ok(None);
        }
        let name = format!("__Host-link-{id}=");
        let mut cookies = header(req, "Cookie").split(';').map(str::trim);
        let Some(cookie) = cookies.find_map(|c| c.strip_prefix(name.as_str())) else {
            return Ok(None);
        };
        let who = json!({"request_id":id,"browser":hex(&Sha256::digest(cookie))});
        let step = if op == "password" { "status" } else { op };
        let Some(mut view) = self.core(step, &who)? else {
            return Ok(None);
        };
        // The scan starts only after the core has stored the person's consent.
        if view["state"] == "awaiting_person" && view["consent"] == true {
            let mut login = self.login.of(id)?;
            let password = input["password"].as_str().unwrap_or_default();
            if op == "password" && !password.is_empty() {
                login = self.login.password(&login, password)?;
            }
            if let Some(moved) = self.advance(id, &login)? {
                view = moved;
            } else if let Some(qr) = login["qr"].as_str() {
                view["image"] = json!(image(qr)?);
            }
            let wrong = login["state"] == "password_wrong";
            view["retry"] = json!(wrong);
            view["password_needed"] = json!(wrong || login["state"] == "password_needed");
        }
        Ok(Some((view, None)))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_code_is_a_self_contained_picture() {
        let image = super::image("tg://login?token=c3ludGhldGlj").unwrap();
        assert!(image.starts_with("data:image/svg+xml;base64,") && !image.contains("tg://"));
    }
}
