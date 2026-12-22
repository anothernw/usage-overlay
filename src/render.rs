//! Menggambar panel dengan GDI+ ke bitmap 32-bit lalu ke layered window.

use crate::providers::{Kind, Limit, Reset};
use crate::time::Local;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Graphics::GdiPlus::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, HICON, ULW_ALPHA};

const PARGB32: i32 = 0x000E_200B;
const BASE_WIDTH: f32 = 224.0; // di luar kolom label
const PAD: f32 = 12.0;
const HEADER: f32 = 22.0;
const ROW: f32 = 19.0;
const GAP: f32 = 8.0;
/// Tinggi baris judul yang memuat tombol.
const TOP: f32 = 28.0;
const BUTTON: f32 = 18.0;

const BACKGROUND: u32 = 0xF516_181D;
const TEXT: u32 = 0xFFF1_F3F5;
const MUTED: u32 = 0xFF9A_A3AF;
const TRACK: u32 = 0xFF33_3841;
const ERROR: u32 = 0xFFFF_8A80;

/// Data satu agent yang siap ditampilkan.
#[derive(Clone)]
pub struct Section {
    pub kind: Kind,
    pub limits: Vec<Limit>,
    pub updated: Option<Local>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Button {
    Compact,
    Close,
}

/// Semua yang menentukan isi dan ukuran panel.
pub struct View {
    pub sections: Vec<Section>,
    pub compact: bool,
    pub click_through: bool,
    pub hover: Option<Button>,
    pub scale: f32,
    pub opacity_percent: u8,
}

/// Limit yang mewakili agent dalam mode ringkas, beserta label barisnya. Bila
/// agent tidak punya limit 5 jam, limit pertamanya dipakai dan disebut namanya.
fn summary(s: &Section) -> (String, Option<&Limit>) {
    let name = s.kind.name();
    if let Some(l) = s.limits.iter().find(|l| l.label == "5 jam") {
        return (name.into(), Some(l));
    }
    match s.limits.first() {
        Some(l) => (format!("{name} {}", l.label.to_lowercase()), Some(l)),
        None => (name.into(), None),
    }
}

impl View {
    /// Kolom label melebar hanya bila ada label panjang seperti "Claude/GPT mingguan".
    fn label_width(&self) -> f32 {
        let long = |s: &str| s.chars().count() > 10;
        let any = if self.compact {
            self.sections.iter().any(|s| long(&summary(s).0))
        } else {
            self.sections
                .iter()
                .flat_map(|s| &s.limits)
                .any(|l| long(&l.label))
        };
        if any {
            136.0
        } else {
            68.0
        }
    }

    fn width(&self) -> f32 {
        BASE_WIDTH + self.label_width()
    }

    fn height(&self) -> f32 {
        if self.sections.is_empty() {
            return TOP + HEADER + PAD;
        }
        if self.compact {
            return TOP + ROW * self.sections.len() as f32 + PAD - 3.0;
        }
        let rows = |s: &Section| HEADER + ROW * s.limits.len() as f32 + GAP;
        TOP + self.sections.iter().map(rows).sum::<f32>() - GAP + PAD - 3.0
    }

    /// Ukuran panel dalam piksel fisik.
    pub fn size(&self) -> (i32, i32) {
        let px = |v: f32| (v * self.scale).ceil() as i32;
        (px(self.width()), px(self.height()))
    }

    fn button_rect(&self, button: Button) -> [f32; 4] {
        let from_right = match button {
            Button::Close => BUTTON,
            Button::Compact => BUTTON * 2.0 + 4.0,
        };
        [self.width() - 8.0 - from_right, 6.0, BUTTON, BUTTON]
    }

    /// Apakah titik (piksel fisik, relatif terhadap panel) ada di baris judul.
    pub fn in_title(&self, x: i32, y: i32) -> bool {
        let title = (TOP * self.scale) as i32;
        (0..self.size().0).contains(&x) && (0..title).contains(&y)
    }

    /// Tombol di bawah titik (piksel fisik, relatif terhadap panel).
    pub fn button_at(&self, x: i32, y: i32) -> Option<Button> {
        let (x, y) = (x as f32 / self.scale, y as f32 / self.scale);
        [Button::Compact, Button::Close].into_iter().find(|b| {
            let [bx, by, w, h] = self.button_rect(*b);
            // Sedikit lebih besar dari gambarnya agar mudah diklik.
            (bx - 2.0..bx + w + 2.0).contains(&x) && (by - 4.0..by + h + 2.0).contains(&y)
        })
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn startup() {
    unsafe {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        let mut token = 0;
        GdiplusStartup(&mut token, &input, null_mut());
    }
}

fn color(remaining: f32) -> u32 {
    match remaining {
        r if r >= 50.0 => 0xFF4A_DE80,
        r if r >= 20.0 => 0xFFFB_BF24,
        _ => 0xFFF8_7171,
    }
}

struct Canvas {
    g: *mut GpGraphics,
    regular: *mut GpFont,
    bold: *mut GpFont,
    near: *mut GpStringFormat,
    far: *mut GpStringFormat,
}

impl Canvas {
    unsafe fn new(bitmap: *mut GpBitmap, scale: f32) -> Self {
        let mut c = Canvas {
            g: null_mut(),
            regular: null_mut(),
            bold: null_mut(),
            near: null_mut(),
            far: null_mut(),
        };
        GdipGetImageGraphicsContext(bitmap as _, &mut c.g);
        GdipSetSmoothingMode(c.g, 4); // anti-alias
        GdipSetTextRenderingHint(c.g, 3); // anti-alias + grid fit
        GdipScaleWorldTransform(c.g, scale, scale, 0);
        let mut family = null_mut();
        GdipCreateFontFamilyFromName(wide("Segoe UI").as_ptr(), null_mut(), &mut family);
        GdipCreateFont(family, 11.5, 0, 2, &mut c.regular);
        GdipCreateFont(family, 12.5, 1, 2, &mut c.bold);
        GdipDeleteFontFamily(family);
        for (format, align) in [(&mut c.near, 0), (&mut c.far, 2)] {
            GdipCreateStringFormat(0x1000, 0, format); // satu baris
            GdipSetStringFormatAlign(*format, align);
            GdipSetStringFormatLineAlign(*format, 1);
            GdipSetStringFormatTrimming(*format, 3); // elipsis
        }
        c
    }

    unsafe fn text(&self, s: &str, bold: bool, right: bool, argb: u32, rect: [f32; 4]) {
        let mut brush = null_mut();
        GdipCreateSolidFill(argb, &mut brush);
        let r = RectF {
            X: rect[0],
            Y: rect[1],
            Width: rect[2],
            Height: rect[3],
        };
        let font = if bold { self.bold } else { self.regular };
        let format = if right { self.far } else { self.near };
        GdipDrawString(self.g, wide(s).as_ptr(), -1, font, &r, format, brush as _);
        GdipDeleteBrush(brush as _);
    }

    unsafe fn round_rect(&self, argb: u32, [x, y, w, h]: [f32; 4], radius: f32) {
        let d = (radius * 2.0).min(w).min(h);
        let (mut path, mut brush) = (null_mut(), null_mut());
        GdipCreatePath(0, &mut path);
        GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
        GdipCreateSolidFill(argb, &mut brush);
        GdipFillPath(self.g, brush as _, path);
        GdipDeleteBrush(brush as _);
        GdipDeletePath(path);
    }

    unsafe fn line(&self, argb: u32, [x1, y1, x2, y2]: [f32; 4]) {
        let mut pen = null_mut();
        GdipCreatePen1(argb, 1.4, 2, &mut pen);
        GdipDrawLine(self.g, pen, x1, y1, x2, y2);
        GdipDeletePen(pen);
    }

    unsafe fn button(&self, view: &View, button: Button) {
        let rect = view.button_rect(button);
        let hover = view.hover == Some(button);
        if hover {
            let argb = if button == Button::Close {
                0xFFDC_2626
            } else {
                TRACK
            };
            self.round_rect(argb, rect, 4.0);
        }
        let argb = if hover { TEXT } else { MUTED };
        let (l, t) = (rect[0] + 5.0, rect[1] + 5.0);
        let (r, b) = (rect[0] + BUTTON - 5.0, rect[1] + BUTTON - 5.0);
        let middle = rect[1] + BUTTON / 2.0;
        match button {
            Button::Close => {
                self.line(argb, [l, t, r, b]);
                self.line(argb, [l, b, r, t]);
            }
            // Kotak berarti "kembalikan ke ukuran penuh".
            Button::Compact if view.compact => {
                self.line(argb, [l, t, r, t]);
                self.line(argb, [r, t, r, b]);
                self.line(argb, [r, b, l, b]);
                self.line(argb, [l, b, l, t]);
            }
            Button::Compact => self.line(argb, [l, middle, r, middle]),
        }
    }

    /// Batang, persentase, dan `note` di kolom paling kanan.
    unsafe fn meter(&self, view: &View, y: f32, remaining: f32, note: &str, note_argb: u32) {
        let x = PAD + view.label_width() + 2.0;
        let bar = [x, y + 7.0, 72.0, 6.0];
        self.round_rect(TRACK, bar, 3.0);
        if remaining > 0.0 {
            let w = (bar[2] * remaining / 100.0).max(6.0);
            self.round_rect(color(remaining), [x, bar[1], w, bar[3]], 3.0);
        }
        let pct = format!("{}%", remaining.floor());
        self.text(&pct, true, true, color(remaining), [x + 70.0, y, 44.0, ROW]);
        let note_x = x + 110.0;
        self.text(
            note,
            false,
            true,
            note_argb,
            [note_x, y, view.width() - PAD - note_x, ROW],
        );
    }

    unsafe fn panel(&self, view: &View) {
        let width = view.width();
        let inner = width - PAD * 2.0;
        self.round_rect(BACKGROUND, [0.0, 0.0, width, view.height()], 10.0);
        let title = if view.click_through {
            "Sisa kuota · klik tembus"
        } else {
            "Sisa kuota"
        };
        self.text(title, false, false, MUTED, [PAD, 6.0, 170.0, BUTTON]);
        self.button(view, Button::Compact);
        self.button(view, Button::Close);

        let now = Local::now();
        let mut y = TOP;
        if view.sections.is_empty() {
            let msg = "Tidak ada agent yang ditampilkan";
            self.text(msg, false, false, MUTED, [PAD, y, inner, HEADER]);
        }
        for s in &view.sections {
            if view.compact {
                self.compact_row(view, s, y, &now);
                y += ROW;
                continue;
            }
            self.text(s.kind.name(), true, false, TEXT, [PAD, y, 90.0, HEADER]);
            let (status, argb) = match (&s.error, &s.updated) {
                (Some(e), Some(t)) => (format!("{e} · data {}", t.clock()), ERROR),
                (Some(e), None) => (e.clone(), ERROR),
                (None, Some(t)) => (format!("diperbarui {}", t.clock()), MUTED),
                (None, None) => ("memuat…".into(), MUTED),
            };
            self.text(
                &status,
                false,
                true,
                argb,
                [PAD + 80.0, y, inner - 80.0, HEADER],
            );
            y += HEADER;
            for l in &s.limits {
                self.text(
                    &l.label,
                    false,
                    false,
                    MUTED,
                    [PAD, y, view.label_width(), ROW],
                );
                self.meter(view, y, l.remaining, &reset_text(l, &now), MUTED);
                y += ROW;
            }
            y += GAP;
        }
    }

    unsafe fn compact_row(&self, view: &View, s: &Section, y: f32, now: &Local) {
        let (label, limit) = summary(s);
        self.text(
            &label,
            true,
            false,
            TEXT,
            [PAD, y, view.label_width() + 2.0, ROW],
        );
        match (limit, &s.error, &s.updated) {
            (Some(l), None, _) => self.meter(view, y, l.remaining, &reset_text(l, now), MUTED),
            // Pengambilan terakhir gagal: tandai bahwa angkanya data lama.
            (Some(l), Some(_), t) => {
                let clock = t.map(|t| t.clock()).unwrap_or_default();
                self.meter(view, y, l.remaining, &format!("data {clock}"), ERROR);
            }
            (None, error, _) => {
                let x = PAD + view.label_width() + 2.0;
                let rect = [x, y, view.width() - PAD - x, ROW];
                match error {
                    Some(e) => self.text(e, false, true, ERROR, rect),
                    None => self.text("memuat…", false, true, MUTED, rect),
                }
            }
        }
    }
}

fn reset_text(l: &Limit, now: &Local) -> String {
    match &l.reset {
        Reset::At(t) => format!("↻ {}", t.short(now)),
        Reset::Text(t) => format!("↻ {t}"),
        Reset::Unknown => String::new(),
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            GdipDeleteFont(self.regular);
            GdipDeleteFont(self.bold);
            GdipDeleteStringFormat(self.near);
            GdipDeleteStringFormat(self.far);
            GdipDeleteGraphics(self.g);
        }
    }
}

/// Gambar panel sekaligus pindahkan pojok kiri atasnya ke `position`.
pub fn draw(hwnd: HWND, view: &View, position: (i32, i32)) {
    let (w, h) = view.size();
    unsafe {
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let dc = CreateCompatibleDC(null_mut());
        let mut bits = null_mut();
        let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if dib.is_null() {
            DeleteDC(dc);
            return;
        }
        let old = SelectObject(dc, dib);

        let mut bitmap = null_mut();
        GdipCreateBitmapFromScan0(w, h, w * 4, PARGB32, bits as _, &mut bitmap);
        Canvas::new(bitmap, view.scale).panel(view);
        GdipDisposeImage(bitmap as _);
        GdiFlush();

        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (view.opacity_percent.clamp(20, 100) as u32 * 255 / 100) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let (dims, origin) = (SIZE { cx: w, cy: h }, POINT { x: 0, y: 0 });
        let target = POINT {
            x: position.0,
            y: position.1,
        };
        UpdateLayeredWindow(
            hwnd,
            null_mut(),
            &target,
            &dims,
            dc,
            &origin,
            0,
            &blend,
            ULW_ALPHA,
        );

        SelectObject(dc, old);
        DeleteObject(dib);
        DeleteDC(dc);
    }
}

/// Ikon tray berupa cincin yang menunjukkan sisa kuota paling sedikit.
pub fn tray_icon(lowest: Option<f32>) -> HICON {
    unsafe {
        let (mut bitmap, mut g, mut icon) = (null_mut(), null_mut(), null_mut());
        GdipCreateBitmapFromScan0(32, 32, 0, PARGB32, null(), &mut bitmap);
        GdipGetImageGraphicsContext(bitmap as _, &mut g);
        GdipSetSmoothingMode(g, 4);
        let arc = |argb: u32, sweep: f32| {
            let mut pen = null_mut();
            GdipCreatePen1(argb, 7.0, 2, &mut pen);
            GdipDrawArc(g, pen, 5.0, 5.0, 22.0, 22.0, -90.0, sweep);
            GdipDeletePen(pen);
        };
        arc(0xFF6B_7280, 360.0);
        if let Some(r) = lowest {
            arc(color(r), (r * 3.6).max(12.0));
        }
        GdipCreateHICONFromBitmap(bitmap, &mut icon);
        GdipDeleteGraphics(g);
        GdipDisposeImage(bitmap as _);
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(limits: &[&str], compact: bool) -> View {
        let limit = |l: &&str| Limit {
            label: l.to_string(),
            remaining: 50.0,
            reset: Reset::Unknown,
        };
        let limits = limits.iter().map(limit).collect();
        let section = Section {
            kind: Kind::Codex,
            limits,
            updated: None,
            error: None,
        };
        View {
            sections: vec![section],
            compact,
            click_through: false,
            hover: None,
            scale: 1.5,
            opacity_percent: 90,
        }
    }

    #[test]
    fn compact_uses_five_hour_limit() {
        let v = view(&["Mingguan", "5 jam"], true);
        let (label, limit) = summary(&v.sections[0]);
        assert_eq!(
            (label.as_str(), limit.unwrap().label.as_str()),
            ("Codex", "5 jam")
        );
        let v = view(&["Mingguan"], true);
        assert_eq!(summary(&v.sections[0]).0, "Codex mingguan");
        assert!(summary(&view(&[], true).sections[0]).1.is_none());
    }

    #[test]
    fn buttons_follow_scale() {
        let v = view(&["5 jam"], false);
        let center = |b| {
            let [x, y, w, h] = v.button_rect(b);
            (
                ((x + w / 2.0) * v.scale) as i32,
                ((y + h / 2.0) * v.scale) as i32,
            )
        };
        for b in [Button::Compact, Button::Close] {
            let (x, y) = center(b);
            assert_eq!(v.button_at(x, y), Some(b));
        }
        assert_eq!(v.button_at(20, 20), None);
        assert!(v.in_title(20, 20) && !v.in_title(20, 60) && !v.in_title(-1, 20));
    }

    #[test]
    fn colors_by_remaining() {
        assert!(color(50.0) != color(49.9) && color(20.0) != color(19.9));
    }
}
