use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        mpsc::{self, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::Message;
use voxwheel::*;
#[path = "../discord.rs"]
mod discord;
type Shared = Arc<Mutex<Hub>>;
struct Peer {
    tx: SyncSender<String>,
    name: String,
    code: String,
    joined: Instant,
}
#[derive(Default)]
struct Hub {
    keys: Vec<String>,
    peers: HashMap<usize, Peer>,
    discord: bool,
    online: bool,
    ids: HashMap<usize, String>,
    voice: HashMap<String, (String, String)>,
}
impl Hub {
    fn member(&self, i: usize) -> Option<(&str, &str)> {
        let p = self.peers.get(&i)?;
        if !self.discord {
            return Some(("demo", &p.name));
        }
        if !self.online {
            return None;
        }
        let (room, n) = self.voice.get(self.ids.get(&i)?)?;
        Some((room, n))
    }
    fn status(&self, i: usize) -> (String, bool) {
        if let Some((r, n)) = self.member(i) {
            let count = self
                .peers
                .keys()
                .filter(|j| self.member(**j).is_some_and(|x| x.0 == r))
                .count();
            return (
                format!(
                    "{} · {n} · в сети: {count}",
                    if self.discord {
                        "Discord"
                    } else {
                        "Тестовая комната"
                    }
                ),
                true,
            );
        }
        if !self.online {
            return ("Discord недоступен · только локально".into(), false);
        }
        if !self.ids.contains_key(&i) {
            let p = &self.peers[&i];
            return (
                if p.joined.elapsed().as_secs() < 300 {
                    format!("Войдите в войс и отправьте боту в ЛС: !vox {}", p.code)
                } else {
                    "Код истёк · перезапустите клиент".into()
                },
                false,
            );
        }
        ("Войдите в голосовой канал · пока локально".into(), false)
    }
    fn route(&self, i: usize, slot: u64) {
        let Some((room, name)) = self.member(i) else {
            return;
        };
        if slot >= 8 {
            return;
        }
        let msg = json!({"from":name,"slot":slot}).to_string();
        for (&j, p) in &self.peers {
            if i != j && self.member(j).is_some_and(|x| x.0 == room) {
                let _ = p.tx.try_send(msg.clone());
            }
        }
    }
}
fn serve(t: TcpStream, shared: Shared) -> Result<()> {
    prep(&t)?;
    let mut ws = tungstenite::accept(t)?;
    tune(&mut ws)?;
    let mut last = Instant::now();
    let mut ping = last;
    let v = loop {
        if let Some(v) = receive(&mut ws, &mut last)? {
            break v;
        }
        if ping.elapsed().as_secs() > 3 {
            return Err("no hello".into());
        }
    };
    let key = v["key"].as_str().ok_or("no key")?;
    let name = clean(v["name"].as_str().unwrap_or("Гость"));
    let (tx, rx) = mpsc::sync_channel(16);
    let i = {
        let mut hub = shared.lock().unwrap();
        let id = hub.keys.iter().position(|k| k == key);
        if id.is_none() || hub.peers.contains_key(&id.unwrap()) {
            drop(hub);
            ws.send(Message::text(
                json!({"status":"Ключ неверен или уже используется","ready":false}).to_string(),
            ))?;
            thread::sleep(Duration::from_secs(2));
            return Ok(());
        }
        let i = id.unwrap();
        hub.peers.insert(
            i,
            Peer {
                tx,
                name,
                code: format!("{:08X}", rand::random::<u32>()),
                joined: Instant::now(),
            },
        );
        i
    };
    println!("+ #{}", i + 1);
    let result = (|| -> Result<()> {
        let mut status = String::new();
        let mut recent = std::collections::VecDeque::<Instant>::new();
        loop {
            let ((next, ready), me) = {
                let h = shared.lock().unwrap();
                (h.status(i), h.member(i).map(|x| x.1.to_string()))
            };
            if next != status {
                ws.send(Message::text(
                    json!({"status":next,"ready":ready,"me":me}).to_string(),
                ))?;
                status = next
            }
            while let Ok(m) = rx.try_recv() {
                ws.send(Message::text(m))?
            }
            if let Some(v) = receive(&mut ws, &mut last)? {
                recent.retain(|t| t.elapsed() < Duration::from_secs(2));
                if recent.len() < 6 {
                    if let Some(slot) = v.as_u64() {
                        recent.push_back(Instant::now());
                        shared.lock().unwrap().route(i, slot)
                    }
                }
            }
            pulse(&mut ws, &mut ping)?;
        }
    })();
    shared.lock().unwrap().peers.remove(&i);
    println!("- #{}", i + 1);
    result
}
fn main() -> Result<()> {
    std::env::set_current_dir(std::env::current_exe()?.parent().unwrap())?;
    if !std::path::Path::new("server.txt").exists() {
        fs::write("server.txt", "127.0.0.1:39421\n")?
    }
    let cfg = fs::read_to_string("server.txt")?;
    let mut l = cfg.trim_start_matches('\u{feff}').lines().map(str::trim);
    let addr: SocketAddr = l.next().ok_or("server.txt")?.parse()?;
    if !allowed(addr) {
        return Err("Use loopback or your private VPN address".into());
    }
    let guild = l.next().unwrap_or("").to_string();
    let discord = !guild.is_empty();
    if discord {
        guild.parse::<u64>()?;
    }
    let listener = TcpListener::bind(addr)?;
    fs::create_dir_all("private")?;
    let mut hub = Hub {
        discord,
        ..Hub::default()
    };
    for i in 1..=12 {
        let path = format!("private/player-{i:02}.txt");
        let key = if std::path::Path::new(&path).exists() {
            fs::read_to_string(&path)?
                .lines()
                .nth(1)
                .ok_or("invite")?
                .to_owned()
        } else {
            format!("{:032x}", rand::random::<u128>())
        };
        if key.len() != 32 || hub.keys.contains(&key) {
            return Err("Invalid invite".into());
        }
        let data = format!("{addr}\n{key}\n");
        fs::write(path, &data)?;
        if i == 1 {
            fs::write("network.txt", data)?
        }
        hub.keys.push(key);
    }
    if let Ok(data) = fs::read_to_string("private/links.json") {
        let links: HashMap<String, String> = serde_json::from_str(&data)?;
        for (i, key) in hub.keys.iter().enumerate() {
            if let Some(id) = links.get(key) {
                hub.ids.insert(i, id.clone());
            }
        }
    }
    let shared = Arc::new(Mutex::new(hub));
    if discord {
        let token = fs::read_to_string("private/bot-token.txt")?
            .trim()
            .to_owned();
        if token.is_empty() {
            return Err("Empty bot token".into());
        }
        let state = shared.clone();
        thread::spawn(move || discord::run(state, guild, token));
    }
    println!(
        "VoxWheel 0.2 | {addr} | {} | Ctrl+C — выход",
        if discord {
            "Discord"
        } else {
            "Тестовая комната"
        }
    );
    for t in listener.incoming().flatten() {
        if Arc::strong_count(&shared) > 24 {
            continue;
        }
        let state = shared.clone();
        thread::spawn(move || {
            let _ = serve(t, state);
        });
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn wait_status(c: &Client, n: usize) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while let Ok(ev) =
            c.rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            if let Event::Status(s, _) = ev {
                if s.ends_with(&format!("в сети: {n}")) {
                    return;
                }
            }
        }
        panic!("missing status")
    }
    #[test]
    fn websocket_clients() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let keys: Vec<_> = (1..=2).map(|i| format!("{i:032x}")).collect();
        let shared = Arc::new(Mutex::new(Hub {
            keys: keys.clone(),
            ..Hub::default()
        }));
        thread::spawn(move || {
            for t in l.incoming().take(4) {
                let s = shared.clone();
                thread::spawn(move || {
                    let _ = serve(t.unwrap(), s);
                });
            }
        });
        let a = start(format!("{addr}\n{}", keys[0]), "Егор".into(), || {}).unwrap();
        wait_status(&a, 1);
        let b = start(format!("{addr}\n{}", keys[1]), "Саня".into(), || {}).unwrap();
        wait_status(&b, 2);
        wait_status(&a, 2);
        for k in [&keys[0][..], "bad"] {
            let mut c = connect(addr, k, "Друг").unwrap();
            let mut last = Instant::now();
            loop {
                if let Some(v) = receive(&mut c, &mut last).unwrap() {
                    assert_eq!(v["ready"], false);
                    break;
                }
            }
        }
        a.tx.send((Instant::now(), 0)).unwrap();
        assert!(
            matches!(b.rx.recv_timeout(Duration::from_secs(2)),Ok(Event::Reaction(n,0)) if n=="Егор")
        );
        b.tx.send((Instant::now(), 4)).unwrap();
        assert!(
            matches!(a.rx.recv_timeout(Duration::from_secs(2)),Ok(Event::Reaction(n,4)) if n=="Саня")
        );
        assert!(b.rx.recv_timeout(Duration::from_millis(150)).is_err());
    }
    #[test]
    fn reconnect() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        thread::spawn(move || {
            for _ in 0..2 {
                let mut ws = tungstenite::accept(l.accept().unwrap().0).unwrap();
                ws.read().unwrap();
                ws.send(Message::text(
                    json!({"status":"в сети: 1","ready":true}).to_string(),
                ))
                .unwrap();
                thread::sleep(Duration::from_millis(120));
            }
        });
        let c = start(format!("{addr}\n{:032x}", 8), "Тест".into(), || {}).unwrap();
        wait_status(&c, 1);
        assert!(
            matches!(c.rx.recv_timeout(Duration::from_secs(2)),Ok(Event::Status(s,_)) if s.contains("Нет связи"))
        );
        assert!(
            matches!(c.rx.recv_timeout(Duration::from_secs(6)),Ok(Event::Status(s,_)) if s.contains("в сети"))
        );
    }
    #[test]
    fn voice_changes() {
        let mut hub = Hub {
            discord: true,
            ..Hub::default()
        };
        let mut receivers = Vec::new();
        for i in 0..3 {
            let (tx, rx) = mpsc::sync_channel(5);
            receivers.push(rx);
            hub.peers.insert(
                i,
                Peer {
                    tx,
                    name: "fake".into(),
                    code: String::new(),
                    joined: Instant::now(),
                },
            );
            hub.ids.insert(i, i.to_string());
        }
        let state = |i: u32, ch: &str| json!({"guild_id":"g","user_id":i.to_string(),"channel_id":ch,"member":{"nick":"Даня"}});
        discord::dispatch(
            &mut hub,
            "g",
            "GUILD_CREATE",
            &json!({"id":"g","voice_states":[state(0,"a"),state(1,"a"),state(2,"b")]}),
        );
        hub.route(0, 7);
        assert!(receivers[1].try_recv().unwrap().contains("Даня"));
        assert!(receivers[2].try_recv().is_err());
        assert!(receivers[0].try_recv().is_err());
        discord::dispatch(&mut hub, "g", "VOICE_STATE_UPDATE", &state(1, "b"));
        hub.route(0, 0);
        assert!(receivers[1].try_recv().is_err());
        hub.route(1, 8);
        assert!(receivers[2].try_recv().is_err());
        hub.route(1, 0);
        assert!(receivers[2].try_recv().is_ok());
        discord::dispatch(
            &mut hub,
            "g",
            "VOICE_STATE_UPDATE",
            &json!({"guild_id":"g","user_id":"1","channel_id":null}),
        );
        assert!(hub.member(1).is_none());
        discord::dispatch(&mut hub, "g", "GUILD_DELETE", &json!({"id":"g"}));
        assert!(hub.member(2).is_none());
    }
}
