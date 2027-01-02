//! One file of an approved draft on its way to the host. UserIO sends the bytes inline; they
//! are checked and staged before anything is claimed, so a broken file reaches nobody.
use super::*;
use base64::Engine as _;

/// UserIO takes no bigger file for a draft.
const LARGEST: usize = 16 * 1024 * 1024;
/// A request with such a file in base64.
pub(super) const REQUEST: usize = LARGEST / 3 * 4 + 1024 * 1024;

/// A body above this waits for its turn.
pub(super) const SMALL: usize = 64 * 1024;
/// Big bodies are read and served one at a time in the whole process: linked accounts share its memory.
pub(super) static TURN: Mutex<()> = Mutex::new(());

/// Both account and router execute endpoints share one admission and memory bound.
/// Keep the large-body turn for the complete operation, not just JSON parsing.
pub(super) fn execute_body(req: &mut Request, execute: impl FnOnce(V) -> (u16, V)) -> (u16, V) {
    let Some(length) = req.body_length().filter(|n| *n <= REQUEST) else {
        return (404, V::Null);
    };
    let _turn = (length > SMALL).then(|| TURN.lock().unwrap_or_else(|e| e.into_inner()));
    execute(serde_json::from_reader(req.as_reader()).unwrap_or_default())
}

pub(super) struct File {
    name: String,
    mime: String,
    digest: String,
    bytes: Vec<u8>,
}

/// The only attachment of a draft. An album is a different operation of Telegram.
pub(super) fn file(input: &V) -> Result<File> {
    let [item] = input["attachments"]
        .as_array()
        .context("attachments")?
        .as_slice()
    else {
        bail!("one file")
    };
    let text = |key: &str| item[key].as_str().filter(|s| !s.trim().is_empty());
    let bytes =
        base64::engine::general_purpose::STANDARD.decode(text("data_base64").context("bytes")?)?;
    ensure!((1..=LARGEST).contains(&bytes.len()));
    let digest = format!("{:x}", Sha256::digest(&bytes));
    ensure!(item["sha256"] == digest);
    Ok(File {
        name: text("filename").context("name")?.into(),
        mime: text("mime_type").context("type")?.into(),
        digest,
        bytes,
    })
}

/// What a draft says, without the bytes: their digest already names them. The bytes are never
/// copied for it, the process has little memory.
pub(super) fn intent(input: &V) -> String {
    fn without_bytes(value: &V, inside: bool) -> V {
        match value {
            V::Object(map) => map
                .iter()
                .filter(|(key, _)| !inside || *key != "data_base64")
                .map(|(key, value)| (key.clone(), without_bytes(value, key == "attachments")))
                .collect(),
            V::Array(items) => items.iter().map(|v| without_bytes(v, inside)).collect(),
            other => other.clone(),
        }
    }
    without_bytes(input, false).to_string()
}

impl AccountApp {
    /// The arguments of `send_file` made of those of the same text.
    pub(super) fn with_file(&self, mut args: V, file: &File) -> Result<V> {
        args["upload_handle"] = json!(self.stage(&file.bytes, &file.digest)?);
        args["file_name"] = json!(file.name);
        args["mime_type"] = json!(file.mime);
        Ok(args)
    }
}
