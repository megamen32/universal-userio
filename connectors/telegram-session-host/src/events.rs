use super::*;

impl App {
    fn origin(&self, message: &V) -> Result<&'static str> {
        let peer = message["peer_id"].as_i64().context("peer")?.to_string();
        let mid = id(&message["id"])?;
        // The writer holds this lock from before admission through receipt storage.
        // After a crash only a read of the original key can resolve a pending send.
        let db = self.claims.lock().unwrap();
        let mut stmt = db.prepare("SELECT draft,mid FROM claims WHERE account=? AND peer=? AND (mid=? OR mid IS NULL) ORDER BY mid IS NULL")?;
        let pending = stmt
            .query_map(params![self.account, peer, mid], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (key, known) in pending {
            if known == Some(mid) {
                return Ok("connector");
            }
            let Ok(op) = self.lookup(&key) else { continue };
            if matches!(op["state"].as_str(), Some("queued" | "running")) {
                bail!("awaiting receipt");
            }
            if op["state"] == "succeeded" {
                let confirmed = id(&op["result"]["id"])?;
                db.execute(
                    "UPDATE claims SET mid=? WHERE account=? AND draft=?",
                    params![confirmed, self.account, key],
                )?;
                if confirmed == mid {
                    return Ok("connector");
                }
            }
        }
        Ok("unattributed")
    }

    fn save(&self, mut event: V) -> Result<V> {
        if event["message"]["outgoing"] == true {
            event["origin"] = json!(self.origin(&event["message"])?);
        }
        let receipt: V = self
            .client
            .post(&self.sink)
            .bearer_auth(&self.inbound)
            .json(&json!({"account_id":self.account,"route_id":"telegram","event":event}))
            .send()?
            .error_for_status()?
            .json()?;
        ensure!(receipt["account_id"] == self.account && receipt["cursor"] == event["cursor"]);
        Ok(receipt)
    }

    fn recover(&self, receipt: &V, cursor: &str) -> Result<()> {
        if !supports(&self.refresh(None)?, "rpc", "get_messages") {
            return Ok(());
        }
        for (peer, last) in receipt["peers"].as_object().context("gap peers")? {
            let mut before = 0;
            let mut messages = Vec::new();
            // Use only the host's native history operation, never infer missing ids.
            loop {
                let page = match self.submit(
                    "get_messages",
                    json!({"entity":peer,"limit":100,"offset_id":before}),
                    None,
                ) {
                    // Older hosts accept only explicit ids. Keep the durable gap;
                    // never guess ids or stall unrelated events on that version.
                    Err(e) if e.to_string() == "invalid_arguments" && before == 0 => return Ok(()),
                    other => other?,
                };
                let rows = page.as_array().context("history")?;
                if rows.is_empty() {
                    break;
                }
                for row in rows {
                    let mid = id(&row["id"])?;
                    ensure!(before == 0 || mid < before);
                    before = mid;
                    if mid <= last.as_i64().context("last")? {
                        break;
                    }
                    ensure!(row["peer_id"].as_i64().context("peer")?.to_string() == *peer);
                    if row["service"] != true {
                        messages.push(row.clone());
                    }
                }
                if before <= last.as_i64().context("last")? {
                    break;
                }
            }
            for msg in messages.into_iter().rev() {
                self.save(json!({"event_type":"new_message","cursor":cursor,"message":msg}))?;
            }
        }
        Ok(())
    }

    fn deliver(&self, event: &V) -> Result<()> {
        let cursor = event["cursor"].as_str().context("cursor")?;
        let receipt = self.save(event.clone())?;
        if event["event_type"] == "gap_detected" {
            self.recover(&receipt, cursor)?;
        }
        let ack = self.cloud(|_, handle| {
            Ok(self
                .client
                .post(format!("{}/events/ack", self.host))
                .json(&json!({"account_handle":handle,"cursor":cursor})))
        })?;
        ensure!(ack["acknowledged"] == true && ack["cursor"] == cursor);
        Ok(())
    }

    pub(super) fn poll(&self) -> Result<()> {
        let page = self.cloud(|g, handle| {
            ensure!(supports(g, "events", "events.subscribe"));
            Ok(self.client.get(format!("{}/events", self.host)).query(&[
                ("account_handle", handle),
                ("timeout", "30"),
                ("limit", "500"),
            ]))
        })?;
        if page["gap"] == true {
            return self.deliver(
                &json!({"event_type":"gap_detected","reason":"retention","cursor":page["cursor"]}),
            );
        }
        for event in page["events"].as_array().context("events")? {
            self.deliver(event)?;
        }
        Ok(())
    }
}
