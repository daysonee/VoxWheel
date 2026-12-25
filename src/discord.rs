use super::*;
fn voice(h: &mut Hub, d: &Value) {
    let Some(id) = d["user_id"].as_str() else {
        return;
    };
    if let Some(c) = d["channel_id"].as_str() {
        let m = &d["member"];
        let u = &m["user"];
        let n = m["nick"]
            .as_str()
            .or(u["global_name"].as_str())
            .or(u["username"].as_str())
            .unwrap_or("Игрок");
        h.voice.insert(id.into(), (c.into(), clean(n)));
    } else {
        h.voice.remove(id);
    }
}
pub(super) fn dispatch(h: &mut Hub, guild: &str, kind: &str, d: &Value) {
    match kind {
        "GUILD_CREATE" if d["id"] == guild => {
            h.voice.clear();
            h.online = d["unavailable"] != true;
            if let Some(arr) = d["voice_states"].as_array() {
                for s in arr {
                    voice(h, s)
                }
            }
            println!("Discord: голосовые каналы синхронизированы");
        }
        "GUILD_DELETE" if d["id"] == guild => {
            h.online = false;
            h.voice.clear()
        }
        "VOICE_STATE_UPDATE" if d["guild_id"] == guild => voice(h, d),
        "MESSAGE_CREATE" if d["guild_id"].is_null() && d["author"]["bot"] != true && h.online => {
            let Some(id) = d["author"]["id"].as_str() else {
                return;
            };
            let Some(code) = d["content"]
                .as_str()
                .and_then(|s| s.trim().strip_prefix("!vox "))
            else {
                return;
            };
            if !h.voice.contains_key(id) || h.ids.values().any(|uid| uid == id) {
                return;
            }
            if let Some((&i, _)) = h.peers.iter().find(|(i, p)| {
                !h.ids.contains_key(i)
                    && p.joined.elapsed().as_secs() < 300
                    && p.code.eq_ignore_ascii_case(code.trim())
            }) {
                let mut links = h.ids.clone();
                links.insert(i, id.into());
                if fs::write(
                    "private/links.tmp",
                    serde_json::to_vec(
                        &links
                            .iter()
                            .map(|(i, id)| (&h.keys[*i], id))
                            .collect::<HashMap<_, _>>(),
                    )
                    .unwrap(),
                )
                .and_then(|_| fs::rename("private/links.tmp", "private/links.json"))
                .is_ok()
                {
                    h.ids = links
                }
            }
        }
        _ => {}
    }
}
fn session(state: &Shared, guild: &str, token: &str) -> Result<()> {
    let (mut ws, _) = tungstenite::connect("wss://gateway.discord.gg/?v=10&encoding=json")?;
    if let tungstenite::stream::MaybeTlsStream::NativeTls(t) = ws.get_ref() {
        let sock = t.get_ref();
        sock.set_write_timeout(Some(Duration::from_secs(5)))?;
        sock.set_read_timeout(Some(Duration::from_millis(750)))?;
    }
    let mut seq = None::<u64>;
    let mut due = Instant::now() + Duration::from_secs(12);
    let mut interval = Duration::ZERO;
    let mut ack = true;
    loop {
        if Instant::now() >= due {
            if !ack || interval.is_zero() {
                return Err("heartbeat".into());
            }
            ws.send(Message::text(json!({"op":1,"d":seq}).to_string()))?;
            ack = false;
            due = Instant::now() + interval;
        }
        let msg = match ws.read() {
            Ok(v) => v,
            Err(e) if timeout(&e) => continue,
            Err(e) => return Err(e.into()),
        };
        if let Message::Close(frame) = msg {
            if frame.is_some_and(|f| matches!(u16::from(f.code), 4004 | 4010..=4014)) {
                return Ok(());
            }
            return Err("closed".into());
        }
        let Message::Text(t) = msg else {
            ws.flush()?;
            continue;
        };
        let v: Value = serde_json::from_str(&t)?;
        let d = &v["d"];
        seq = v["s"].as_u64().or(seq);
        match v["op"].as_u64().unwrap_or(99) {
            10 => {
                interval =
                    Duration::from_millis(d["heartbeat_interval"].as_u64().ok_or("heartbeat")?);
                due = Instant::now() + interval.mul_f32(rand::random::<f32>());
                ws.send(Message::text(json!({"op":2,"d":{"token":token,"intents":4225,"properties":{"os":std::env::consts::OS,"browser":"VoxWheel","device":"VoxWheel"}}}).to_string()))?
            }
            0 => dispatch(
                &mut state.lock().unwrap(),
                guild,
                v["t"].as_str().unwrap_or(""),
                d,
            ),
            1 => ws.send(Message::text(json!({"op":1,"d":seq}).to_string()))?,
            11 => ack = true,
            7 | 9 => return Err("reconnect".into()),
            _ => {}
        }
    }
}
pub(super) fn run(state: Shared, guild: String, token: String) {
    let mut delay = 8;
    loop {
        let start = Instant::now();
        let fatal = session(&state, &guild, &token).is_ok();
        {
            let mut h = state.lock().unwrap();
            h.online = false;
            h.voice.clear()
        }
        if fatal {
            eprintln!("Discord: проверьте токен и настройки бота");
            break;
        }
        if start.elapsed().as_secs() > 120 {
            delay = 8
        }
        eprintln!("Discord недоступен. Повтор через {delay} с");
        thread::sleep(Duration::from_secs(delay));
        delay = (delay * 2).min(180)
    }
}
