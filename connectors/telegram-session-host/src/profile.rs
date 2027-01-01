//! The profile that people see on this account: read it, change it, put it back.
use super::*;
use base64::Engine as _;

pub(super) const NAME: usize = 64;
pub(super) const ABOUT: usize = 70;
const PHOTO: usize = 700_000;

#[derive(Debug, PartialEq)]
struct Change {
    text: Option<V>,
    photo: Option<(Vec<u8>, String)>,
    remove: Option<i64>,
}

/// Everything is checked before the first request: a wrong change must reach nobody.
fn change(x: &V) -> Result<Change> {
    let field = |key: &str, most: usize| -> Result<Option<&str>> {
        match x.get(key) {
            None | Some(V::Null) => Ok(None),
            Some(v) => {
                let text = v.as_str().context("text")?.trim();
                ensure!(text.chars().count() <= most);
                Ok(Some(text))
            }
        }
    };
    let name = field("display_name", NAME)?;
    let about = field("about", ABOUT)?;
    ensure!(name != Some(""));
    // One shown name: the second part must not keep a piece of the previous one.
    let text = (name.is_some() || about.is_some())
        .then(|| json!({"first_name":name,"last_name":name.map(|_| ""),"about":about}));
    let photo = match x.get("photo") {
        None | Some(V::Null) => None,
        Some(photo) => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(photo["data_base64"].as_str().context("photo")?)?;
            ensure!(bytes.len() <= PHOTO && bytes.starts_with(&[0xff, 0xd8, 0xff]));
            let digest = format!("{:x}", Sha256::digest(&bytes));
            ensure!(photo["sha256"] == digest);
            Some((bytes, digest))
        }
    };
    let remove = match x.get("remove_photo_ref") {
        None | Some(V::Null) => None,
        Some(v) => Some(v.as_str().context("photo ref")?.parse::<i64>()?),
    };
    ensure!(remove.is_none_or(|n| n > 0));
    ensure!(text.is_some() || photo.is_some() || remove.is_some());
    Ok(Change {
        text,
        photo,
        remove,
    })
}

impl AccountApp {
    pub(super) fn own_profile(&self) -> Result<V> {
        let full = self.submit("get_full_user", json!({"user_id":null}), None)?;
        let me = &full["user"];
        ensure!(me["id"].as_i64().is_some_and(|n| n > 0));
        let photos = self.submit(
            "get_profile_photos",
            json!({"user_id":null,"offset":0,"max_id":0,"limit":1}),
            None,
        )?;
        let name = ["first_name", "last_name"].map(|k| me[k].as_str().unwrap_or_default());
        Ok(
            json!({"display_name":name.join(" ").trim(),"about":full["full_user"]["about"].as_str().unwrap_or_default(),
                "username":me["username"],"photo_ref":photos["photos"][0]["id"].as_i64().map(|n|n.to_string()),
                "limits":{"display_name":NAME,"about":ABOUT}}),
        )
    }

    /// Each part has a key of its own, so a repeated request finishes what is missing and
    /// never uploads the same photo twice.
    pub(super) fn set_profile(&self, x: &V, key: &str) -> Result<V> {
        let change = change(x)?;
        if let Some(text) = change.text {
            self.mutate("update_profile", text, key)?;
        }
        let mut uploaded = None;
        if let Some((bytes, digest)) = change.photo {
            let photo = self.mutate_with(
                "photos.uploadProfilePhoto",
                &json!({"sha256":digest}),
                key,
                || Ok(json!({"upload_handle":self.stage(&bytes, &digest)?,"file_name":"profile.jpg"})),
            )?;
            uploaded = Some(photo["id"].as_i64().context("photo")?.to_string());
        }
        if let Some(id) = change.remove {
            self.mutate("photos.deletePhotos", json!({"ids":[id]}), key)?;
        }
        Ok(json!({"profile":self.own_profile()?,"photo_ref":uploaded}))
    }

    /// Hand the bytes to the host in its chunks. Nothing is visible to people yet.
    pub(super) fn stage(&self, bytes: &[u8], digest: &str) -> Result<String> {
        let staged = self.cloud(|g, handle| {
            Ok(self.client.post(format!("{}/uploads", self.host)).json(
                &json!({"account_handle":handle,"grant_epoch":g["grant_epoch"],
                    "total_bytes":bytes.len(),"sha256":format!("sha256:{digest}")}),
            ))
        })?;
        let handle = staged["upload_handle"].as_str().context("upload")?;
        let size = staged["chunk_size"].as_u64().context("chunk")? as usize;
        ensure!(size > 0);
        let url = format!("{}/uploads/{handle}", self.host);
        for (n, chunk) in bytes.chunks(size).enumerate() {
            let from = n * size;
            let to = from + chunk.len() - 1;
            self.cloud(|_, _| {
                Ok(self
                    .client
                    .put(&url)
                    .header(
                        "Content-Range",
                        format!("bytes {from}-{to}/{}", bytes.len()),
                    )
                    .header(
                        "X-Chunk-Sha256",
                        format!("sha256:{:x}", Sha256::digest(chunk)),
                    )
                    .body(chunk.to_vec()))
            })?;
        }
        self.cloud(|_, _| Ok(self.client.post(format!("{url}/complete")).json(&json!({}))))?;
        Ok(handle.to_owned())
    }
}
