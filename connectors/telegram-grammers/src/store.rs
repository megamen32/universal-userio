use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

pub struct Config {
    pub user: String,
    pub account: String,
    pub db: String,
    pub token_file: String,
    pub python: String,
    pub helper: String,
}

impl Config {
    pub fn from_environment() -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let required = |name| -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
            let value = std::env::var(name)?;
            if value.trim().is_empty() { return Err(format!("{name} is empty").into()); }
            Ok(value)
        };
        Ok(Self {
            user: required("USERIO_CONNECTOR_USER")?, account: required("USERIO_CONNECTOR_ACCOUNT")?,
            db: required("USERIO_CONNECTOR_DB")?, token_file: required("USERIO_CONNECTOR_TOKEN_FILE")?,
            python: required("USERIO_CONNECTOR_PYTHON")?, helper: required("USERIO_CONNECTOR_READ_HELPER")?,
        })
    }

    pub fn read(&self, target: &Value) -> Result<Value, ()> {
        let mut child = Command::new(&self.python).arg(&self.helper)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| ())?;
        let input = json!({"db":self.db,"user":self.user,"account":self.account,"target":target});
        child.stdin.take().ok_or(())?.write_all(input.to_string().as_bytes()).map_err(|_| ())?;
        let output = child.wait_with_output().map_err(|_| ())?;
        if !output.status.success() || output.stdout.len() > 2_000_000 { return Err(()); }
        serde_json::from_slice(&output.stdout).map_err(|_| ())
    }
}
