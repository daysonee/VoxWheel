#![windows_subsystem = "windows"]
use std::{
    fs,
    mem::*,
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Gdi::*, GdiPlus::*},
    Media::Audio::*,
    System::{LibraryLoader::*, Threading::*},
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
const EVENT: u32 = WM_APP + 10;
unsafe extern "system" fn proc(h: HWND, m: u32, a: usize, b: isize) -> isize {
    if m == EVENT && (b as u32 == WM_RBUTTONUP || b as u32 == WM_LBUTTONUP) {
        PostMessageW(h, WM_APP, 0, 0);
        return 0;
    }
    if m == WM_CLOSE {
        PostQuitMessage(0);
        return 0;
    }
    DefWindowProcW(h, m, a, b)
}
struct Layer {
    h: HWND,
    dc: HDC,
    g: *mut GpGraphics,
    image: *mut GpBitmap,
    font: *mut GpFont,
    brush: *mut GpSolidFill,
    size: SIZE,
    bmp: HBITMAP,
    old: HGDIOBJ,
}
impl Layer {
    unsafe fn new(width: i32, height: i32, font_size: f32) -> Self {
        let h = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            wide("VoxWheel").as_ptr(),
            wide("VoxWheel").as_ptr(),
            WS_POPUP,
            0,
            0,
            width,
            height,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        assert!(!h.is_null());
        let dc = CreateCompatibleDC(null_mut());
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as _,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..zeroed()
        };
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let old = SelectObject(dc, bmp);
        let (mut image, mut g, mut family, mut font, mut brush) =
            (null_mut(), null_mut(), null_mut(), null_mut(), null_mut());
        assert_eq!(
            GdipCreateBitmapFromScan0(width, height, width * 4, 0xe200b, bits.cast(), &mut image),
            0
        );
        assert_eq!(GdipGetImageGraphicsContext(image.cast(), &mut g), 0);
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetTextRenderingHint(g, TextRenderingHintAntiAliasGridFit);
        GdipCreateFontFamilyFromName(wide("Segoe UI").as_ptr(), null_mut(), &mut family);
        assert_eq!(
            GdipCreateFont(family, font_size, 1, UnitPixel, &mut font),
            0
        );
        GdipDeleteFontFamily(family);
        GdipCreateSolidFill(0, &mut brush);
        Self {
            h,
            dc,
            g,
            image,
            font,
            brush,
            size: SIZE {
                cx: width,
                cy: height,
            },
            bmp,
            old,
        }
    }
    unsafe fn paint(&self, c: u32) -> *mut GpBrush {
        GdipSetSolidFillColor(self.brush, c);
        self.brush.cast()
    }
    unsafe fn circle(&self, x: f32, y: f32, r: f32, c: u32) {
        GdipFillEllipse(self.g, self.paint(c), x - r, y - r, r * 2., r * 2.);
    }
    unsafe fn width(&self, s: &str) -> f32 {
        let mut b = RectF::default();
        GdipMeasureString(
            self.g,
            wide(s).as_ptr(),
            -1,
            self.font,
            &RectF::default(),
            null(),
            &mut b,
            null_mut(),
            null_mut(),
        );
        b.Width
    }
    unsafe fn label(&self, s: &str, x: f32, y: f32, c: u32) {
        let t = wide(s);
        let alpha = c >> 24;
        for (dx, dy, color) in [
            (0., 2., (alpha * 204 / 255) << 24),
            (1., 1., (alpha * 153 / 255) << 24),
            (0., 0., c),
        ] {
            GdipDrawString(
                self.g,
                t.as_ptr(),
                -1,
                self.font,
                &RectF {
                    X: x + dx,
                    Y: y + dy,
                    ..zeroed()
                },
                null(),
                self.paint(color),
            );
        }
    }
    unsafe fn show(&self, x: i32, y: i32, alpha: f32) {
        GdipFlush(self.g, 1);
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: (alpha * 255.) as u8,
            AlphaFormat: 1,
        };
        assert_ne!(
            UpdateLayeredWindow(
                self.h,
                null_mut(),
                &POINT { x, y },
                &self.size,
                self.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA
            ),
            0
        );
        if IsWindowVisible(self.h) == 0 {
            ShowWindow(self.h, SW_SHOWNOACTIVATE);
        }
    }
}
impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            GdipDeleteBrush(self.brush.cast());
            GdipDeleteFont(self.font);
            GdipDeleteGraphics(self.g);
            GdipDisposeImage(self.image.cast());
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
            DestroyWindow(self.h);
        }
    }
}
#[derive(Clone, Copy, Default)]
struct Hit {
    x: f32,
    y: f32,
    w: f32,
}
fn pick(dx: f32, dy: f32, old: Option<usize>, boxes: &[Hit; 8]) -> Option<usize> {
    if dx.hypot(dy) < if old.is_some() { 28. } else { 37. } {
        return None;
    }
    if let Some(i) = boxes
        .iter()
        .position(|b| dx >= b.x - 8. && dx <= b.x + b.w + 8. && (dy - b.y).abs() <= 21.)
    {
        return Some(i);
    }
    let a = dx.atan2(-dy).to_degrees();
    if let Some(i) = old {
        if ((a - i as f32 * 45. + 540.) % 360. - 180.).abs() < 26. {
            return old;
        }
    }
    Some(((a / 45.).round() as i32).rem_euclid(8) as usize)
}
unsafe fn draw(
    l: &Layer,
    s: f32,
    names: &[String],
    boxes: &[Hit; 8],
    sel: Option<usize>,
    angle: f32,
) {
    let x = l.size.cx as f32 / 2.;
    let y = l.size.cy as f32 / 2.;
    GdipGraphicsClear(l.g, 0);
    for k in 0..24 {
        let r = (225. - k as f32 * 7.) * s;
        l.circle(x, y, r, 0x0d05090d);
        if sel.is_some() {
            GdipFillPie(
                l.g,
                l.paint(0x10eeeeee),
                x - r,
                y - r,
                2. * r,
                2. * r,
                angle - 112.5,
                45.,
            );
        }
    }
    for (r, c) in [
        (47., 0xc0111519),
        (44., 0xff868b90),
        (37., 0xffdddddd),
        (35.5, 0xff292f36),
    ] {
        l.circle(x, y, r * s, c)
    }
    let a = angle.to_radians();
    let d = if sel.is_some() { 21. * s } else { 0. };
    l.circle(x + d * a.sin(), y - d * a.cos(), 7. * s, 0xffffa542);
    for (i, b) in boxes.iter().enumerate() {
        let active = sel == Some(i);
        let tx = x + b.x * s;
        let ty = y + b.y * s;
        l.circle(
            tx + 6. * s,
            ty + 2. * s,
            4. * s,
            if active { 0xffffa542 } else { 0xbbad7741 },
        );
        l.label(
            &names[i],
            tx + 14. * s,
            ty - 15. * s,
            if active { 0xffffffff } else { 0xb3dedfe0 },
        )
    }
}
unsafe fn screen() -> (POINT, RECT) {
    let mut p = POINT::default();
    GetCursorPos(&mut p);
    let mut m = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as _,
        ..zeroed()
    };
    GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut m);
    (p, m.rcMonitor)
}
unsafe fn notice(s: &str) {
    MessageBoxW(
        null_mut(),
        wide(s).as_ptr(),
        wide("VoxWheel").as_ptr(),
        MB_OK | MB_ICONINFORMATION,
    );
}
fn main() {
    unsafe {
        let exe = std::env::current_exe().unwrap();
        std::env::set_current_dir(exe.parent().unwrap()).unwrap();
        let _mutex = CreateMutexW(null(), 0, wide("Local\\VoxWheelPrototype01").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            notice("VoxWheel уже запущен. Нажмите на значок в трее.");
            return;
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut token = 0;
        assert_eq!(
            GdiplusStartup(
                &mut token,
                &GdiplusStartupInput {
                    GdiplusVersion: 1,
                    ..zeroed()
                },
                null_mut()
            ),
            0
        );
        let class = wide("VoxWheel");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: class.as_ptr(),
            ..zeroed()
        });
        run();
        GdiplusShutdown(token);
    }
}
unsafe fn run() {
    let smoke = std::env::args().any(|a| a == "--smoke");
    let check = std::env::args().any(|a| a == "--check");
    let cfg = fs::read_to_string("settings.txt")
        .unwrap_or_else(|_| include_str!("../settings.txt").to_owned());
    let mut lines = cfg.trim_start_matches('\u{feff}').lines();
    let key = lines
        .next()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|v| (1..=11).contains(v))
        .unwrap_or(8);
    let nick = lines
        .next()
        .unwrap_or("Вы")
        .chars()
        .take(14)
        .collect::<String>();
    let names: Vec<_> = (0..8)
        .map(|_| {
            lines
                .next()
                .unwrap_or("Звук")
                .trim()
                .chars()
                .take(26)
                .collect::<String>()
        })
        .collect();
    let mut mon = screen().1;
    let s = ((mon.bottom - mon.top) as f32 / 860.)
        .min((mon.right - mon.left) as f32 / 1280.)
        .clamp(0.45, 2.);
    let wheel = Layer::new((1240. * s) as _, (480. * s) as _, 21. * s);
    let chat = Layer::new((900. * s) as _, (205. * s) as _, 19. * s);
    let h = wheel.h;
    let mut boxes = [Hit::default(); 8];
    let mut labels = names.clone();
    for (i, b) in boxes.iter_mut().enumerate() {
        let a = (i as f32 * 45.).to_radians();
        let max = if i % 4 == 0 { 235. } else { 447. };
        while wheel.width(&labels[i]) / s > max {
            labels[i].pop();
            labels[i].pop();
            labels[i].push('…')
        }
        let width = wheel.width(&labels[i]) / s + 14.;
        *b = Hit {
            x: 141. * a.sin()
                - if i % 4 == 0 {
                    width / 2.
                } else if i > 4 {
                    width
                } else {
                    0.
                },
            y: -149. * a.cos(),
            w: width,
        };
    }
    if check {
        for i in 0..8 {
            let b = boxes[i];
            for x in [b.x, b.x + b.w / 2., b.x + b.w] {
                assert_eq!(pick(x, b.y, None, &boxes), Some(i))
            }
            draw(&wheel, s, &labels, &boxes, Some(i), i as f32 * 45.);
            assert!(wheel.width(&labels[i]) > 0.);
            assert!(fs::read(format!("sounds/{}.wav", i + 1))
                .unwrap()
                .starts_with(b"RIFF"));
        }
        wheel.show(mon.left, mon.top, 0.);
        let mut data = vec![0u8; (wheel.size.cx * wheel.size.cy * 4) as usize];
        GdiFlush();
        GetBitmapBits(wheel.bmp, data.len() as _, data.as_mut_ptr().cast());
        assert!(data.chunks_exact(4).filter(|p| p[3] > 80).count() > 1000);
        fs::write("check.bgra", data).unwrap();
        fs::write("check.txt", format!("{} {}", wheel.size.cx, wheel.size.cy)).unwrap();
        return;
    }
    let vk = 0x6f + key;
    if RegisterHotKey(h, 1, MOD_NOREPEAT, vk) == 0 {
        notice(&format!(
            "F{key} занята. Измените первую строку settings.txt и запустите снова."
        ));
        return;
    }
    let mut pixels = [0u32; 32 * 32];
    for i in 0..pixels.len() {
        let x = (i % 32) as f32 - 15.5;
        let y = (i / 32) as f32 - 15.5;
        let r = x.hypot(y);
        pixels[i] = if r > 15.5 {
            0
        } else if r > 13.5 {
            0xffd0dbdd
        } else if r < 4. || (y < -5. && x.abs() < -y * 0.44) {
            0xffffad48
        } else {
            0xff20272c
        };
    }
    let icon = CreateIcon(
        GetModuleHandleW(null()),
        32,
        32,
        1,
        32,
        [0u8; 128].as_ptr(),
        pixels.as_ptr().cast(),
    );
    let mut tray = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as _,
        hWnd: h,
        uID: 1,
        uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
        uCallbackMessage: EVENT,
        hIcon: if icon.is_null() {
            LoadIconW(null_mut(), IDI_APPLICATION)
        } else {
            icon
        },
        ..zeroed()
    };
    let tip = wide(&format!("VoxWheel  •  F{key} — колесо  •  дважды — смех"));
    tray.szTip[..tip.len()].copy_from_slice(&tip);
    if Shell_NotifyIconW(NIM_ADD, &tray) == 0 {
        notice("Не удалось добавить значок в трей.");
        return;
    }
    let clock = Instant::now();
    let mut msg: MSG = zeroed();
    let mut saved = POINT::default();
    let mut center = saved;
    let mut held = false;
    let mut start = 0.;
    let mut last = -1.;
    let mut used = false;
    let mut sel = None;
    let mut angle = 0f32;
    let mut fade = -1.;
    let mut dirty = false;
    let mut muted = false;
    let mut rows: Vec<(f64, String, String)> = vec![];
    let hwnd = h as usize;
    let network = if smoke {
        None
    } else {
        fs::read_to_string("network.txt").ok().and_then(|cfg| {
            voxwheel::start(cfg, nick.clone(), move || {
                PostMessageW(hwnd as HWND, WM_APP + 2, 0, 0);
            })
        })
    };
    let mut status = if network.is_some() {
        "Подключение…"
    } else {
        "Локальный режим"
    }
    .to_owned();
    let mut who = nick.clone();
    let mut fg = null_mut();
    let mut pending = Some(format!(
        "F{key} — колесо   ·   дважды — смех   ·   Esc — отмена"
    ));
    SetTimer(h, 1, 15, None);
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        let now = clock.elapsed().as_secs_f64();
        if smoke && now > 0.6 {
            fs::write(
                "smoke.txt",
                format!("tray + hotkey + chat visible: {}", IsWindowVisible(chat.h)),
            )
            .unwrap();
            break;
        }
        if msg.message == WM_APP + 2 {
            if let Some(net) = &network {
                while let std::result::Result::Ok(event) = net.rx.try_recv() {
                    match event {
                        voxwheel::Event::Status(t, me) => {
                            who = me.unwrap_or_else(|| nick.clone());
                            status = t.clone();
                            rows.push((now, "VoxWheel".into(), t))
                        }
                        voxwheel::Event::Reaction(n, i) => {
                            rows.push((now, n, play(&names, i, muted)))
                        }
                    }
                    dirty = true;
                }
                SetTimer(h, 1, 15, None);
            }
        } else if msg.message == WM_APP {
            let menu = CreatePopupMenu();
            for (id, text) in [
                (1, format!("VoxWheel 0.2   •   F{key}")),
                (6, status.clone()),
                (
                    2,
                    if muted {
                        "Включить звук"
                    } else {
                        "Выключить звук"
                    }
                    .into(),
                ),
                (3, "Настройки".into()),
                (4, "Папка звуков".into()),
                (5, "Выход".into()),
            ] {
                AppendMenuW(
                    menu,
                    if id == 1 || id == 6 {
                        MF_GRAYED
                    } else {
                        MF_STRING
                    },
                    id,
                    wide(&text).as_ptr(),
                );
            }
            let p = screen().0;
            SetForegroundWindow(h);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                p.x,
                p.y,
                0,
                h,
                null(),
            );
            DestroyMenu(menu);
            PostMessageW(h, WM_NULL, 0, 0);
            match cmd {
                2 => muted = !muted,
                3 | 4 => {
                    ShellExecuteW(
                        null_mut(),
                        wide("open").as_ptr(),
                        wide(if cmd == 3 { "settings.txt" } else { "sounds" }).as_ptr(),
                        null(),
                        null(),
                        SW_SHOWNORMAL,
                    );
                }
                5 => break,
                _ => {}
            }
        } else if msg.message == WM_HOTKEY && !held {
            (saved, mon) = screen();
            center = POINT {
                x: (mon.left + mon.right) / 2,
                y: (mon.top + mon.bottom) / 2,
            };
            fg = GetForegroundWindow();
            held = true;
            used = false;
            sel = None;
            start = now;
            fade = -1.;
            SetCursorPos(center.x, center.y);
            SetTimer(h, 1, 15, None);
        } else if msg.message != WM_TIMER {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            continue;
        }
        if held {
            let mut p = POINT::default();
            let cancel = GetCursorPos(&mut p) == 0
                || GetAsyncKeyState(VK_ESCAPE as i32) < 0
                || fg != GetForegroundWindow()
                || now - start > 20.;
            let before = sel;
            sel = pick(
                (p.x - center.x) as f32 / s,
                (p.y - center.y) as f32 / s,
                sel,
                &boxes,
            );
            used |= sel.is_some();
            let target = sel.unwrap_or(0) as f32 * 45.;
            let delta = (target - angle + 540.).rem_euclid(360.) - 180.;
            if before.is_none() {
                angle = target
            } else {
                angle += if delta.abs() < 0.5 {
                    delta
                } else {
                    delta * 0.43
                }
            }
            if cancel || GetAsyncKeyState(vk as i32) >= 0 {
                held = false;
                if fg == GetForegroundWindow() {
                    SetCursorPos(saved.x, saved.y);
                }
                fade = now;
                let send = release(&mut last, now, now - start, used, cancel, sel);
                if let Some(i) = send {
                    if let Some(net) = &network {
                        let _ = net.tx.try_send((Instant::now(), i));
                    }
                    rows.push((now, who.clone(), play(&names, i, muted)));
                    dirty = true;
                }
            } else if before != sel
                || delta.abs() > 0.01
                || now - start < 0.14
                || IsWindowVisible(h) == 0
            {
                draw(&wheel, s, &labels, &boxes, sel, angle);
                wheel.show(
                    center.x - wheel.size.cx / 2,
                    center.y - wheel.size.cy / 2,
                    ((now - start) * 12.).min(1.) as f32,
                );
            }
        }
        if !held && fade >= 0. {
            let a = ((fade - start) * 12.).min(1.) - (now - fade) * 10.;
            if a <= 0. {
                ShowWindow(h, SW_HIDE);
                fade = -1.
            } else if IsWindowVisible(h) != 0 {
                wheel.show(
                    center.x - wheel.size.cx / 2,
                    center.y - wheel.size.cy / 2,
                    a as f32,
                )
            }
        }
        if let Some(t) = pending.take() {
            rows.push((now, "VoxWheel".into(), t));
            dirty = true
        }
        while rows.len() > 6 {
            rows.remove(0);
        }
        let n = rows.len();
        rows.retain(|(t, ..)| now - t < 5.);
        if dirty || n != rows.len() || rows.iter().any(|(t, ..)| now - t > 4.65) {
            dirty = false;
            GdipGraphicsClear(chat.g, 0);
            for (i, (t, name, text)) in rows.iter().rev().enumerate() {
                let y = (170. - i as f32 * 32.) * s;
                let alpha = (((5. - now + t) / 0.35).min(1.) * 255.) as u32;
                chat.label(name, 0., y, (alpha << 24) | color(name));
                chat.label(text, chat.width(name), y, (alpha << 24) | 0xffffff);
            }
            if rows.is_empty() {
                ShowWindow(chat.h, SW_HIDE);
            } else {
                chat.show(
                    mon.left + (42. * s) as i32,
                    mon.bottom - (300. * s) as i32,
                    1.,
                )
            }
        }
        if !held && fade < 0. && rows.is_empty() {
            KillTimer(h, 1);
        }
    }
    Shell_NotifyIconW(NIM_DELETE, &tray);
    DestroyIcon(icon);
    UnregisterHotKey(h, 1);
    KillTimer(h, 1);
}
#[test]
fn sectors() {
    let b = [Hit::default(); 8];
    for i in 0..8 {
        let a = (45. * i as f32).to_radians();
        assert_eq!(pick(65. * a.sin(), -65. * a.cos(), None, &b), Some(i))
    }
    assert_eq!(pick(20., 0., Some(2), &b), None);
    assert_eq!(pick(44., -100., Some(0), &b), Some(0));
}

fn release(
    last: &mut f64,
    now: f64,
    duration: f64,
    used: bool,
    cancel: bool,
    sel: Option<usize>,
) -> Option<usize> {
    let prev = *last;
    *last = -1.;
    if cancel {
        return None;
    }
    if !used && duration < 0.22 {
        if now - prev < 0.36 {
            return Some(0);
        }
        *last = now;
    }
    sel
}
#[test]
fn gestures() {
    let mut last = -1.;
    assert_eq!(release(&mut last, 1., 0.08, false, false, None), None);
    assert_eq!(release(&mut last, 1.2, 0.07, false, false, None), Some(0));
    assert_eq!(release(&mut last, 1.4, 0.1, true, true, Some(3)), None);
    assert_eq!(release(&mut last, 1.5, 0.08, true, false, None), None);
    assert_eq!(release(&mut last, 1.6, 0.1, true, false, Some(5)), Some(5));
}

unsafe fn play(names: &[String], i: usize, muted: bool) -> String {
    let path = wide(&format!("sounds/{}.wav", i + 1));
    let ok = muted
        || PlaySoundW(
            path.as_ptr(),
            null_mut(),
            SND_FILENAME | SND_ASYNC | SND_NODEFAULT,
        ) != 0;
    let text = if i == 0 && names[i] == "Смех" {
        "Ха-ха-ха-ха!"
    } else {
        &names[i]
    };
    format!("{}  {}", if ok { "»" } else { "[нет звука]" }, text)
}
fn color(name: &str) -> u32 {
    let h = name
        .bytes()
        .fold(0usize, |x, b| x.wrapping_mul(31).wrapping_add(b as usize));
    [
        0x8bef64, 0xd78aff, 0x68d8ff, 0xffbd66, 0xff8995, 0x8eeed4, 0xffde76, 0x93abff,
    ][h % 8]
}
