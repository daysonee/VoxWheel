use serde_json::{json, Value};
use std::{
    io::ErrorKind,
    net::{SocketAddr, TcpStream},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Error, Message, WebSocket};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub fn allowed(addr: SocketAddr) -> bool {
    match addr.ip() {
        std::net::IpAddr::V4(ip) => {
            ip.is_loopback() || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]))
        }
        _ => false,
    }
}
pub fn timeout(e: &Error) -> bool {
    matches!(e,Error::Io(i) if matches!(i.kind(),ErrorKind::WouldBlock|ErrorKind::TimedOut))
}
pub fn prep(t: &TcpStream) -> Result<()> {
    t.set_nodelay(true)?;
    t.set_read_timeout(Some(Duration::from_secs(4)))?;
    t.set_write_timeout(Some(Duration::from_secs(3)))?;
    Ok(())
}
pub fn tune(s: &mut WebSocket<TcpStream>) -> Result<()> {
    s.set_config(|c| {
        c.max_message_size = Some(2048);
        c.max_frame_size = Some(2048)
    });
    s.get_ref()
        .set_read_timeout(Some(Duration::from_millis(20)))?;
    Ok(())
}
pub fn clean(n: &str) -> String {
    n.chars().filter(|c| !c.is_control()).take(18).collect()
}
pub fn connect(addr: SocketAddr, key: &str, name: &str) -> Result<WebSocket<TcpStream>> {
    if !allowed(addr) {
        return Err("Use loopback or a private VPN address".into());
    }
    let t = TcpStream::connect_timeout(&addr, Duration::from_secs(4))?;
    prep(&t)?;
    let (mut ws, _) = tungstenite::client(format!("ws://{addr}/wheel"), t)?;
    tune(&mut ws)?;
    ws.send(Message::text(
        json!({"key":key,"name":clean(name)}).to_string(),
    ))?;
    Ok(ws)
}
pub fn receive(ws: &mut WebSocket<TcpStream>, last: &mut Instant) -> Result<Option<Value>> {
    match ws.read() {
        Ok(m) => {
            *last = Instant::now();
            match m {
                Message::Text(t) => return Ok(Some(serde_json::from_str(&t)?)),
                Message::Close(_) => return Err("closed".into()),
                _ => {
                    ws.flush()?;
                }
            }
        }
        Err(e) if timeout(&e) => {}
        Err(e) => return Err(e.into()),
    }
    if last.elapsed() > Duration::from_secs(16) {
        return Err("timeout".into());
    }
    Ok(None)
}
pub fn pulse(ws: &mut WebSocket<TcpStream>, at: &mut Instant) -> Result<()> {
    if at.elapsed() > Duration::from_secs(5) {
        ws.send(Message::Ping(Default::default()))?;
        *at = Instant::now()
    }
    Ok(())
}
#[derive(Debug)]
pub enum Event {
    Status(String, Option<String>),
    Reaction(String, usize),
}
pub struct Client {
    pub tx: SyncSender<(Instant, usize)>,
    pub rx: Receiver<Event>,
}
pub fn start(config: String, name: String, wake: impl Fn() + Send + 'static) -> Option<Client> {
    let mut lines = config.trim_start_matches('\u{feff}').lines();
    let addr = lines.next()?.trim().parse().ok()?;
    let key = lines.next()?.trim().to_owned();
    if !allowed(addr) || key.len() != 32 {
        return None;
    }
    let (tx, out) = mpsc::sync_channel::<(Instant, usize)>(8);
    let (input, rx) = mpsc::sync_channel(64);
    thread::spawn(move || {
        let mut status = String::new();
        let notify = |ev| {
            if input.try_send(ev).is_ok() {
                wake()
            }
        };
        loop {
            let session = || -> Result<()> {
                let mut ws = connect(addr, &key, &name)?;
                while out.try_recv().is_ok() {}
                let mut last = Instant::now();
                let mut ping = last;
                let mut ready = false;
                loop {
                    if let Some(v) = receive(&mut ws, &mut last)? {
                        if let Some(s) = v["status"].as_str() {
                            ready = v["ready"] == true;
                            if status != s {
                                status = s.to_owned();
                                notify(Event::Status(status.clone(), v["me"].as_str().map(clean)))
                            }
                        } else if let (Some(n), Some(i)) = (v["from"].as_str(), v["slot"].as_u64())
                        {
                            if i < 8 {
                                notify(Event::Reaction(clean(n), i as usize))
                            }
                        }
                    }
                    while let Ok((when, i)) = out.try_recv() {
                        if ready && when.elapsed() < Duration::from_millis(500) {
                            ws.send(Message::text(i.to_string()))?
                        }
                    }
                    pulse(&mut ws, &mut ping)?;
                }
            };
            let mut session = session;
            let _ = session();
            if status != "Нет связи · локальный режим" {
                status = "Нет связи · локальный режим".into();
                notify(Event::Status(status.clone(), None))
            }
            thread::sleep(Duration::from_secs(3))
        }
    });
    Some(Client { tx, rx })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_policy() {
        for (a, ok) in [
            ("127.0.0.1:42", true),
            ("100.79.1.1:42", true),
            ("0.0.0.0:42", false),
            ("8.8.8.8:42", false),
        ] {
            assert_eq!(allowed(a.parse().unwrap()), ok)
        }
    }
}
