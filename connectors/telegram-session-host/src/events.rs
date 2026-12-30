use super::*;

impl AccountApp {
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
            if op["state"] == "succeeded" {
                let Ok(confirmed) = id(&op["result"]["id"]) else {
                    continue;
                };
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

    fn save(&self, mut event: V, live: bool) -> Result<V> {
        if event["message"]["outgoing"] == true {
            event["origin"] = json!(self.origin(&event["message"])?);
        }
        if live {
            self.record(&event)?;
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
            let key = params![self.account, cursor, peer];
            // Marker zero freezes the lower bound across partial sink deliveries.
            let (mut before, floor): (i64, i64) = {
                let db = self.claims.lock().unwrap();
                db.execute(
                    "INSERT OR IGNORE INTO gap_pages VALUES(?,?,?,0,?)",
                    params![self.account, cursor, peer, last.as_i64().context("last")?],
                )?;
                db.query_row("SELECT COALESCE(MIN(NULLIF(mid,0)),0),CAST(MAX(CASE WHEN mid=0 THEN body END) AS INTEGER) FROM gap_pages WHERE account=? AND cursor=? AND peer=?", key, |r| Ok((r.get(0)?,r.get(1)?)))?
            };
            // Use only the host's native history operation, never infer missing ids.
            while before >= 0 {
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
                let mut db = self.claims.lock().unwrap();
                let tx = db.transaction()?;
                let mut complete = rows.is_empty();
                for row in rows {
                    let mid = id(&row["id"])?;
                    ensure!(before == 0 || mid < before);
                    before = mid;
                    if mid <= floor {
                        complete = true;
                        break;
                    }
                    ensure!(row["peer_id"].as_i64().context("peer")?.to_string() == *peer);
                    tx.execute(
                        "INSERT INTO gap_pages VALUES(?,?,?,?,?)",
                        params![self.account, cursor, peer, mid, row.to_string()],
                    )?;
                }
                if complete {
                    tx.execute("INSERT INTO gap_pages VALUES(?,?,?,-1,NULL)", key)?;
                    before = -1;
                }
                tx.commit()?;
            }
            loop {
                let next: Option<(i64,String)> = self.claims.lock().unwrap().query_row(
                    "SELECT mid,body FROM gap_pages WHERE account=? AND cursor=? AND peer=? AND mid>0 ORDER BY mid LIMIT 1",
                    key, |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
                let Some((mid, body)) = next else { break };
                let msg: V = serde_json::from_str(&body)?;
                if msg["service"] != true {
                    self.save(
                        json!({"event_type":"new_message","cursor":cursor,"message":msg}),
                        false,
                    )?;
                }
                self.claims.lock().unwrap().execute(
                    "DELETE FROM gap_pages WHERE account=? AND cursor=? AND peer=? AND mid=?",
                    params![self.account, cursor, peer, mid],
                )?;
            }
        }
        Ok(())
    }

    fn deliver(&self, event: &V) -> Result<()> {
        let cursor = event["cursor"].as_str().context("cursor")?;
        // Our own reading of a chat is not news for the sink, which refuses it.
        // It still has to be acknowledged, or it would hold back everything after it.
        let own_read = event["event_type"] == "message_read" && event["inbox"] == true;
        if !own_read {
            let receipt = self.save(event.clone(), true)?;
            if event["event_type"] == "gap_detected" {
                self.recover(&receipt, cursor)?;
            }
        }
        let ack = self.cloud(|_, handle| {
            Ok(self
                .client
                .post(format!("{}/events/ack", self.host))
                .json(&json!({"account_handle":handle,"cursor":cursor})))
        })?;
        ensure!(ack["acknowledged"] == true && ack["cursor"] == cursor);
        if event["event_type"] == "gap_detected" {
            self.claims.lock().unwrap().execute(
                "DELETE FROM gap_pages WHERE account=? AND cursor=?",
                params![self.account, cursor],
            )?;
        }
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
