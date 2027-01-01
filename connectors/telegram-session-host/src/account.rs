use super::*;

pub(super) fn capabilities(g: &V) -> Vec<&'static str> {
    let rpc = |m| supports(g, "rpc", m);
    let mut caps = vec!["reconcile"];
    if supports(g, "events", "events.subscribe") {
        caps.extend(["account_events", "read_receipts"]);
    }
    if rpc("send_message") {
        caps.extend(["reply", "first_contact"]);
        if rpc("send_file") {
            caps.extend(["media_send", "media_inline"]);
        }
        if format::host_formats(g) {
            caps.push("formatting");
        }
    }
    if rpc("download_media") {
        caps.push("download");
    }
    if rpc("get_entity") {
        caps.extend(["profile", "contact.resolve"]);
    }
    if rpc("get_full_user") && rpc("get_profile_photos") {
        caps.push("own_profile");
        let writes = [
            "update_profile",
            "photos.uploadProfilePhoto",
            "photos.deletePhotos",
        ];
        if writes.into_iter().all(rpc) {
            caps.push("set_profile");
        }
        if showcase::READS.into_iter().all(rpc) {
            caps.push("own_showcase");
            if showcase::WRITES.into_iter().all(rpc) {
                caps.push("set_showcase");
            }
        }
    }
    if rpc("search_chats") {
        caps.push("search_groups");
        if rpc("join_channel") {
            caps.push("join_group");
        }
    }
    if rpc("get_messages") {
        caps.push("history_page");
        if rpc("send_message") {
            caps.push("group_reply");
        }
        if rpc("delete_messages") {
            caps.push("delete_own");
        }
        if rpc("forward_messages") && rpc("send_message") {
            caps.push("forward");
        }
    }
    caps
}

fn peer(v: &V) -> Result<String> {
    let n = v.as_str().context("peer")?.parse::<i64>()?;
    ensure!(n != 0);
    Ok(n.to_string())
}
/// Person ids no longer fit into 32 bits, message ids still do.
fn id64(v: &V) -> Result<i64> {
    v.as_i64().filter(|n| *n > 0).context("person")
}
fn mid(v: &V) -> Result<i64> {
    id(&json!(v.as_str().context("message")?.parse::<i64>()?))
}
fn limit(v: &V) -> Result<u64> {
    let n = v
        .get("limit")
        .unwrap_or(&json!(50))
        .as_u64()
        .context("limit")?;
    ensure!((1..=100).contains(&n));
    Ok(n)
}
fn message(m: &V) -> Result<V> {
    let peer = m["peer_id"].as_i64().context("peer")?;
    let reply = (m["reply_to_peer_id"].as_i64() == Some(peer))
        .then(|| id(&m["reply_to_msg_id"]).ok().map(|id| id.to_string()))
        .flatten();
    let reactions: Option<Vec<_>> = m["reactions"].as_array().map(|rows| {
        rows.iter()
            .map(|row| json!({"sender":row["sender_id"],"emoji":row["emoji"]}))
            .collect()
    });
    Ok(json!({
        "message_ref":id(&m["id"])?.to_string(),"peer_ref":peer.to_string(),
        "text":m["message"],"outgoing":m["outgoing"],"sender":m["sender_id"],
        "date":m["date"],"service":m["service"],"reply_to":reply,"reactions":reactions,
        "media":m["media"]
    }))
}
fn mutation(method: &str, key: &str) -> String {
    format!("uio_{:x}", Sha256::digest(format!("{method}:{key}")))
}
impl AccountApp {
    /// What may really be asked of this account. The person of a link let a product read and
    /// write, never change the profile; a stranger can be written to only once resolved.
    pub(super) fn offers(&self, g: &V) -> Vec<&'static str> {
        let mut caps = capabilities(g);
        if self.linked {
            let resolves = caps.contains(&"contact.resolve");
            caps.retain(|c| {
                !["set_profile", "set_showcase"].contains(c) && (*c != "first_contact" || resolves)
            });
        }
        caps
    }
    pub(super) fn record(&self, e: &V) -> Result<()> {
        let cursor = e["cursor"].as_str().context("cursor")?;
        let (key, body) = match e["event_type"].as_str() {
            Some("new_message") => {
                let m = message(&e["message"])?;
                (
                    format!("m:{}:{}", m["peer_ref"], m["message_ref"]),
                    json!({"type":if m["outgoing"]==true {"outgoing"} else {"incoming"},"message":m,"origin":e["origin"]}),
                )
            }
            Some("message_read") if e["inbox"] == false => (
                format!("r:{cursor}"),
                json!({"type":"read","peer_ref":e["peer_id"].as_i64().context("peer")?.to_string(),"through":id(&e["max_id"])?.to_string()}),
            ),
            Some("gap_detected") => (
                format!("g:{cursor}"),
                json!({"type":"gap","reason":e["reason"]}),
            ),
            _ => return Ok(()),
        };
        self.claims.lock().unwrap().execute(
            "INSERT OR IGNORE INTO feed(account,key,body) VALUES(?,?,?)",
            params![self.account, key, body.to_string()],
        )?;
        Ok(())
    }
    fn feed(&self, x: &V) -> Result<V> {
        let db = self.claims.lock().unwrap();
        let head: i64 = db.query_row(
            "SELECT coalesce(max(seq),0) FROM feed WHERE account=?",
            [&self.account],
            |r| r.get(0),
        )?;
        let after = match x.get("after") {
            None => head,
            Some(n) => n.as_i64().context("cursor")?,
        };
        ensure!(after >= 0);
        let mut stmt =
            db.prepare("SELECT seq,body FROM feed WHERE account=? AND seq>? ORDER BY seq LIMIT ?")?;
        let mut rows = stmt.query(params![self.account, after, limit(x)?])?;
        let mut events = vec![];
        let mut next = after.min(head);
        while let Some(row) = rows.next()? {
            next = row.get(0)?;
            let mut event: V = serde_json::from_str(&row.get::<_, String>(1)?)?;
            event["cursor"] = json!(next);
            events.push(event);
        }
        Ok(
            json!({"head":head,"next_cursor":next,"events":events,"gap":after>head,
            "restrictions":self.restrictions()?}),
        )
    }
    /// An exact username of a person. Groups and channels are not contacts.
    fn resolve(&self, x: &V) -> Result<V> {
        let name = x["username"].as_str().context("username")?;
        ensure!(name.len() <= 32 && name.bytes().any(|c| c.is_ascii_alphabetic()));
        ensure!(name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'));
        let e = self.submit("get_entity", json!({"entity":format!("@{name}")}), None)?;
        ensure!(e["group"] != true && e["broadcast"] != true && e["title"].is_null());
        let full = ["first_name", "last_name"].map(|k| e[k].as_str().unwrap_or_default());
        let known = e["name"].as_str().map(String::from);
        Ok(json!({"peer_id":id64(&e["id"])?.to_string(),
            "name":known.unwrap_or_else(|| full.join(" ").trim().to_owned()),
            "username":e["username"].as_str().unwrap_or(name)}))
    }
    fn reconcile(&self, p: &str, key: &str) -> Result<V> {
        let db = self.claims.lock().unwrap();
        let known: Option<Option<i64>> = db
            .query_row(
                "SELECT mid FROM claims WHERE account=? AND draft=? AND peer=?",
                params![self.account, key, p],
                |r| r.get(0),
            )
            .optional()?;
        let n = match known {
            Some(Some(n)) => n,
            other => {
                // The text of a forward goes out last, so finding it confirms both parts.
                let sent = match other {
                    Some(_) => key.to_owned(),
                    None => mutation("send_message", key),
                };
                let m = self.settle(self.lookup(&sent)?, "send_message")?;
                ensure!(m["peer_id"].as_i64() == Some(p.parse()?));
                let n = id(&m["id"])?;
                db.execute(
                    "UPDATE claims SET mid=? WHERE account=? AND draft=? AND peer=?",
                    params![n, self.account, key, p],
                )?;
                n
            }
        };
        Ok(json!({"status":"sent","message_ref":n.to_string(),"peer_ref":p}))
    }
    fn groups(&self, x: &V) -> Result<Vec<V>> {
        let q = x["query"].as_str().context("query")?.trim();
        ensure!(!q.is_empty());
        let list = self.submit("search_chats", json!({"query":q,"limit":limit(x)?}), None)?;
        list.as_array()
            .context("groups")?
            .iter()
            .filter(|v| v["group"] == true)
            .map(|v| {
                let n = v["id"].as_i64().context("id")?;
                ensure!(n > 0);
                let mut g = v.clone();
                g["peer_ref"] = json!((-1_000_000_000_000i64)
                    .checked_sub(n)
                    .context("group")?
                    .to_string());
                Ok(g)
            })
            .collect()
    }
    pub(super) fn mutate(&self, method: &str, args: V, key: &str) -> Result<V> {
        let intent = args.clone();
        self.mutate_with(method, &intent, key, || Ok(args))
    }
    /// `args` runs only for the first request with this key and changes nothing by itself.
    pub(super) fn mutate_with(
        &self,
        method: &str,
        intent: &V,
        key: &str,
        args: impl FnOnce() -> Result<V>,
    ) -> Result<V> {
        let k = mutation(method, key);
        let db = self.claims.lock().unwrap();
        let digest = Sha256::digest(intent.to_string());
        let inserted = db.execute(
            "INSERT OR IGNORE INTO mutations(account,key,intent) VALUES(?,?,?)",
            params![self.account, k, &digest[..]],
        )?;
        if inserted == 0 {
            db.query_row(
                "SELECT 1 FROM mutations WHERE account=? AND key=? AND intent=?",
                params![self.account, k, &digest[..]],
                |_| Ok(()),
            )?;
            return self.settle(self.lookup(&k)?, method);
        }
        let args = args().inspect_err(|_| {
            // Nothing was submitted: the same key may try again.
            let _ = db.execute(
                "DELETE FROM mutations WHERE account=? AND key=?",
                params![self.account, k],
            );
        })?;
        // A file may take a minute to reach Telegram; the feed and the messages do not wait for it.
        let _held = (patience(method) == SHORT).then_some(db);
        self.submit(method, args, Some(&k))
    }
    pub(super) fn account_op(&self, op: &str, x: &V) -> Result<V> {
        ensure!(self.offers(&self.refresh(None)?).contains(&op));
        if op == "account_events" {
            return self.feed(x);
        }
        if op == "search_groups" {
            return Ok(json!({"groups":self.groups(x)?}));
        }
        if op == "contact.resolve" {
            return self.resolve(x);
        }
        let key = || {
            x["request_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("request")
        };
        if op == "own_profile" {
            return Ok(json!({"profile":self.own_profile()?}));
        }
        if op == "own_showcase" {
            return Ok(json!({"showcase":self.own_showcase()?}));
        }
        if op == "set_showcase" {
            return self.set_showcase(x, key()?);
        }
        if op == "set_profile" {
            return self.set_profile(x, key()?);
        }
        if op == "download" {
            let handle = match x.get("media_handle") {
                Some(value) => {
                    // Passive voice ingress already carries the host's opaque handle.
                    ensure!(x.as_object().is_some_and(|fields| fields.len() == 1));
                    value.as_str().context("media handle")?.to_owned()
                }
                None => {
                    // The public messenger path carries the exact selected message,
                    // not the provider handle. Resolve it on this account's session.
                    let source = &x["message"]["source"];
                    let p = peer(&source["peer_id"])?;
                    let n = mid(&source["provider_message_id"])?;
                    let canonical = format!("{}|{p}:{n}", self.account);
                    let legacy = format!("{p}:{n}");
                    ensure!(
                        source["account_ref"] == self.account
                            && source["channel"] == "telegram"
                            && (source["message_id"] == canonical
                                || source["message_id"] == legacy)
                    );
                    let index = x["attachment_index"].as_u64().context("attachment index")?;
                    let media = x["message"]["media"].as_array().context("attachments")?;
                    // Telegram's message carries one native media object; routing
                    // metadata can shift the stored attachment index without adding media.
                    match media.as_slice() {
                        [] => ensure!(index == 0),
                        [attachment] => ensure!(
                            attachment["attachment_index"] == index
                                && attachment["message_id"] == source["message_id"]
                        ),
                        _ => bail!("ambiguous media"),
                    }
                    let rows = self.submit("get_messages", json!({"entity":p,"ids":[n]}), None)?;
                    let rows = rows.as_array().context("messages")?;
                    ensure!(rows.len() == 1);
                    let row = &rows[0];
                    ensure!(row["id"] == n && row["peer_id"] == p.parse::<i64>()?);
                    row["media"]["media_handle"]
                        .as_str()
                        .context("media handle")?
                        .to_owned()
                }
            };
            ensure!(!handle.is_empty() && handle.len() <= 512);
            return self.submit("download_media", json!({"media":handle}), None);
        }
        let p = peer(&x["peer_ref"])?;
        match op {
            "reconcile" => self.reconcile(&p, key()?),
            "profile" => Ok(json!({"profile":self.submit("get_entity",json!({"entity":p}),None)?})),
            "history_page" => {
                let offset = match x.get("cursor") {
                    None => 0,
                    Some(v) => mid(v)?,
                };
                let rows = self.submit(
                    "get_messages",
                    json!({"entity":p,"offset_id":offset,"limit":limit(x)?}),
                    None,
                )?;
                let messages = rows
                    .as_array()
                    .context("page")?
                    .iter()
                    .map(message)
                    .collect::<Result<Vec<_>>>()?;
                Ok(
                    json!({"next_cursor":messages.last().map(|v|&v["message_ref"]),"messages":messages}),
                )
            }
            "join_group" => {
                let member = || -> Result<bool> {
                    self.groups(x)?
                        .iter()
                        .find(|g| g["peer_ref"] == p)
                        .and_then(|g| g["member"].as_bool())
                        .context("membership")
                };
                if !member()? {
                    self.mutate("join_channel", json!({"entity":p}), key()?)?;
                }
                Ok(json!({"member":member()?}))
            }
            "delete_own" => {
                let n = mid(&x["message_ref"])?;
                let read = || self.submit("get_messages", json!({"entity":p,"ids":[n]}), None);
                let rows = read()?;
                let m = &rows[0];
                ensure!(m["id"] == n && m["peer_id"] == p.parse::<i64>()? && m["outgoing"] == true);
                self.mutate(
                    "delete_messages",
                    json!({"entity":p,"message_ids":[n],"revoke":true}),
                    key()?,
                )?;
                ensure!(read()? == json!([null]));
                Ok(json!({"deleted":true}))
            }
            "forward" => {
                let from = peer(&x["original"]["peer_ref"])?;
                let n = mid(&x["original"]["message_ref"])?;
                let text = x["text"].as_str().context("text")?;
                ensure!(!text.trim().is_empty());
                let request = key()?;
                let sent = self.mutate(
                    "forward_messages",
                    json!({"entity":p,"from_peer":from,"messages":[n],"drop_author":false}),
                    request,
                )?;
                let forwarded = id(&sent[0]["id"])?;
                let plain =
                    json!({"entity":p,"message":text,"reply_to":forwarded,"parse_mode":null});
                let args = format::styled(plain, x, &self.refresh(None)?);
                let note = self.mutate("send_message", args, request)?;
                Ok(
                    json!({"message_ref":forwarded.to_string(),"text_ref":id(&note["id"])?.to_string()}),
                )
            }
            _ => bail!("unsupported"),
        }
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;

    #[test]
    fn history_forwards_same_chat_replies_and_recent_reactions() {
        let mut row = json!({
            "id":8,"peer_id":-9,"reply_to_msg_id":7,"reply_to_peer_id":-9,
            "reactions":[{"sender_id":44,"emoji":"👍"}]
        });
        let parsed = message(&row).unwrap();
        assert_eq!(parsed["reply_to"], "7");
        assert_eq!(parsed["reactions"], json!([{"sender":44,"emoji":"👍"}]));
        row["reply_to_peer_id"] = json!(-10);
        row["reactions"] = V::Null;
        row["media"] = json!({"kind":"voice","media_handle":"voice-7"});
        let parsed = message(&row).unwrap();
        assert_eq!(parsed["media"]["kind"], "voice");
        assert!(parsed["reply_to"].is_null());
        assert!(parsed["reactions"].is_null());
    }
}
