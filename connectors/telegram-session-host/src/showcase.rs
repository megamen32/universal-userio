//! What a profile shows besides its texts: the birthday, own stories and music.
use super::*;
use base64::Engine as _;

pub(super) const READS: [&str; 3] = ["get_full_user", "get_own_stories", "get_own_music"];
pub(super) const WRITES: [&str; 5] = [
    "update_birthday",
    "stories.sendStory",
    "stories.deleteStories",
    "account.saveMusic",
    "account.unsaveMusic",
];
const FILE: usize = 10 * 1024 * 1024;

/// A file on its way: its bytes, their digest and the arguments of the host without the upload.
#[derive(Debug, PartialEq)]
struct Media {
    bytes: Vec<u8>,
    digest: String,
    args: V,
}

#[derive(Debug, PartialEq)]
enum Change {
    Plain(&'static str, V),
    File(&'static str, Media),
}

fn media(x: &V, name: &str, types: &[&str], args: V) -> Result<Media> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(x["data_base64"].as_str().context("file")?)?;
    ensure!((1..=FILE).contains(&bytes.len()));
    let digest = format!("{:x}", Sha256::digest(&bytes));
    ensure!(x["sha256"] == digest);
    let mime = x["mime_type"].as_str().context("type")?;
    ensure!(types.contains(&mime));
    let mut args = args;
    args["mime_type"] = json!(mime);
    let ending = match mime {
        "audio/mpeg" => "mp3",
        "audio/mp4" => "m4a",
        _ => mime.rsplit('/').next().unwrap_or_default(),
    };
    args["file_name"] = json!(format!("{name}.{ending}"));
    Ok(Media {
        bytes,
        digest,
        args,
    })
}

fn reference(v: &V) -> Result<V> {
    let n = v.as_str().context("ref")?.parse::<i64>()?;
    ensure!(n > 0);
    Ok(json!({"ids":[n]}))
}

/// One change per request: each has one key, and a repeated request can't do half of it again.
fn change(x: &V) -> Result<Change> {
    let asked: Vec<_> = [
        "birthday",
        "remove_birthday",
        "story",
        "remove_story_ref",
        "music",
        "remove_music_ref",
    ]
    .into_iter()
    .filter(|key| x.get(key).is_some_and(|v| !v.is_null()))
    .collect();
    let [key] = asked[..] else {
        bail!("one change")
    };
    let v = &x[key];
    let text = |name: &str, most: usize| -> Result<&str> {
        let text = v[name].as_str().context("text")?.trim();
        ensure!((1..=most).contains(&text.chars().count()));
        Ok(text)
    };
    Ok(match key {
        "birthday" => {
            ensure!(v["day"].is_i64() && v["month"].is_i64());
            Change::Plain(
                "update_birthday",
                json!({"day":v["day"],"month":v["month"],"year":v["year"]}),
            )
        }
        "remove_birthday" => {
            ensure!(v == true);
            Change::Plain(
                "update_birthday",
                json!({"day":null,"month":null,"year":null}),
            )
        }
        "remove_story_ref" => Change::Plain("stories.deleteStories", reference(v)?),
        "remove_music_ref" => Change::Plain("account.unsaveMusic", reference(v)?),
        "story" => {
            let caption = v.get("caption").and_then(V::as_str).unwrap_or_default();
            let types = ["image/jpeg", "image/png", "image/webp", "video/mp4"];
            let args = json!({"caption":caption.trim(),"keep":v["keep"] == true});
            Change::File("stories.sendStory", media(v, "story", &types, args)?)
        }
        _ => {
            let seconds = v["seconds"].as_i64().context("length")?;
            let args = json!({"title":text("title",128)?,"performer":text("performer",128)?,
                "seconds":seconds});
            let types = ["audio/mpeg", "audio/mp4"];
            Change::File("account.saveMusic", media(v, "music", &types, args)?)
        }
    })
}

/// The provider's rows with their ids as references.
fn rows(list: &V, name: &str) -> Result<Vec<V>> {
    list.as_array()
        .context("list")?
        .iter()
        .map(|row| {
            let mut row = row.clone();
            let id = row["id"].as_i64().context("id")?;
            let fields = row.as_object_mut().context("row")?;
            fields.remove("id");
            fields.insert(name.into(), json!(id.to_string()));
            Ok(row)
        })
        .collect()
}

impl AccountApp {
    pub(super) fn own_showcase(&self) -> Result<V> {
        let full = self.submit("get_full_user", json!({"user_id":null}), None)?;
        let stories = self.submit("get_own_stories", json!({}), None)?;
        let music = self.submit("get_own_music", json!({}), None)?;
        Ok(json!({"birthday":full["full_user"]["birthday"],
            "stories":rows(&stories["stories"], "story_ref")?,
            "music":rows(&music["music"], "music_ref")?}))
    }

    pub(super) fn set_showcase(&self, x: &V, key: &str) -> Result<V> {
        let done = match change(x)? {
            Change::Plain(method, args) => self.mutate(method, args, key)?,
            Change::File(method, media) => {
                let mut intent = media.args.clone();
                intent["sha256"] = json!(media.digest);
                self.mutate_with(method, &intent, key, || {
                    let mut args = media.args.clone();
                    args["upload_handle"] = json!(self.stage(&media.bytes, &media.digest)?);
                    Ok(args)
                })?
            }
        };
        ensure!(done["accepted"] != false);
        ensure!(done["not_deleted"].as_array().is_none_or(Vec::is_empty));
        // The change is made: a failed reading must not look like a failed change.
        Ok(json!({"showcase":self.own_showcase().unwrap_or(V::Null),
            "ref":done["id"].as_i64().map(|n| n.to_string())}))
    }
}
