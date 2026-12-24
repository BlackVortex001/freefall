//! How the app's windows look: colours, fonts, buttons, and a picture of a
//! window for checking them (`freefall-app --shots`).

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateFontIndirectW, DC_BRUSH, DC_PEN, DEFAULT_GUI_FONT, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CENTER, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawFocusRect, DrawTextW, FW_SEMIBOLD, FillRect, GetDC,
    GetDIBits, GetStockObject, HBRUSH, HDC, HGDIOBJ, ReleaseDC, RoundRect, SRCCOPY, SelectObject, SetBkMode,
    SetDCBrushColor, SetDCPenColor, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, GetWindowTextW, NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS,
};

const fn rgb(v: u32) -> COLORREF {
    COLORREF((v & 0xFF) << 16 | v & 0xFF00 | v >> 16)
}
pub const ACCENT: COLORREF = rgb(0x1A64D6);
pub const DANGER: COLORREF = rgb(0xC42B1C);
pub const GOOD: COLORREF = rgb(0x0F7B0F);
pub const TEXT: COLORREF = rgb(0x1B1B1B);
pub const HINT: COLORREF = rgb(0x5F5F5F);
pub const BACK: COLORREF = rgb(0xF3F3F3);
pub const CARD: COLORREF = rgb(0xFFFFFF);
pub const TRAY: COLORREF = rgb(0xE5E5E5);
pub const LINE: COLORREF = rgb(0xC8C8C8);
/// The pill: light text on near black.
pub const DARK: COLORREF = rgb(0x1B1B1B);
pub const DARK_LINE: COLORREF = rgb(0x6B6B6B);
pub const DARK_HINT: COLORREF = rgb(0xC8C8C8);
pub const DARK_RED: COLORREF = rgb(0xFF6B5E);
pub const DARK_GREEN: COLORREF = rgb(0x6CCB5F);
pub const DARK_BLUE: COLORREF = rgb(0x7FB2FF);

/// `v` pixels at 96 DPI (100 %), at `dpi`.
pub fn scale(v: i32, dpi: u32) -> i32 {
    v * dpi.max(96) as i32 / 96
}

#[derive(Clone, Copy)]
pub enum Font {
    Body,
    Strong,
    /// The pill's text.
    Large,
}

/// Windows' message font (Segoe UI) at `dpi`, each made once per scale.
pub fn font(which: Font, dpi: u32) -> HGDIOBJ {
    static FONTS: Mutex<BTreeMap<(u8, u32), isize>> = Mutex::new(BTreeMap::new());
    let mut fonts = FONTS.lock().unwrap_or_else(PoisonError::into_inner);
    let font = *fonts.entry((which as u8, dpi)).or_insert_with(|| {
        let mut m = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // SAFETY: m is a NONCLIENTMETRICSW with its size set; the font lives as long as the app.
        unsafe {
            let read = SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                m.cbSize,
                Some(&mut m as *mut _ as *mut _),
                0,
                dpi,
            );
            if read.is_err() {
                return 0;
            }
            match which {
                Font::Body => {}
                Font::Strong => m.lfMessageFont.lfWeight = FW_SEMIBOLD.0 as i32,
                Font::Large => m.lfMessageFont.lfHeight = m.lfMessageFont.lfHeight * 7 / 6,
            }
            CreateFontIndirectW(&m.lfMessageFont).0 as isize
        }
    });
    if font == 0 {
        // SAFETY: the stock GUI font, never deleted.
        unsafe { GetStockObject(DEFAULT_GUI_FONT) }
    } else {
        HGDIOBJ(font as *mut _)
    }
}

/// The stock brush in `color`, for `dc` (nothing to delete).
pub fn brush(dc: HDC, color: COLORREF) -> HBRUSH {
    // SAFETY: a stock object and a colour of the caller's device context.
    unsafe {
        SetDCBrushColor(dc, color);
        HBRUSH(GetStockObject(DC_BRUSH).0)
    }
}

pub fn fill(dc: HDC, r: &RECT, color: COLORREF) {
    // SAFETY: drawing in the caller's device context.
    unsafe { FillRect(dc, r, brush(dc, color)) };
}

/// A rounded box with a one pixel edge.
pub fn card(dc: HDC, r: &RECT, inside: COLORREF, edge: COLORREF, round: i32) {
    // SAFETY: stock objects selected in the caller's device context and put back.
    unsafe {
        let old_brush = SelectObject(dc, brush(dc, inside).into());
        let old_pen = SelectObject(dc, GetStockObject(DC_PEN));
        SetDCPenColor(dc, edge);
        let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, round, round);
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
    }
}

/// Text in `r`; with DT_CALCRECT, `r` becomes the size it needs.
pub fn text(dc: HDC, s: &str, f: HGDIOBJ, color: COLORREF, r: &mut RECT, format: DRAW_TEXT_FORMAT) {
    if s.is_empty() {
        return; // DrawTextW reads the first character even when told there is none
    }
    let mut s: Vec<u16> = s.encode_utf16().collect();
    // SAFETY: drawing in the caller's device context; the font is never deleted.
    unsafe {
        let old = SelectObject(dc, f);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, color);
        DrawTextW(dc, &mut s, r, format | DT_NOPREFIX); // an & in a link is an &
        SelectObject(dc, old);
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    Primary,
    Danger,
    Plain,
    /// One of the mode buttons; true: the mode in use.
    Segment(bool),
    /// On the pill.
    Dark,
}

/// Draws a BS_OWNERDRAW button: its window text on a rounded box. `behind`
/// is the colour it sits on.
pub fn button(d: &DRAWITEMSTRUCT, kind: Kind, behind: COLORREF) {
    let (mut inside, edge, color) = match kind {
        Kind::Primary => (ACCENT, ACCENT, CARD),
        Kind::Danger => (DANGER, DANGER, CARD),
        Kind::Plain => (CARD, LINE, TEXT),
        Kind::Segment(true) => (CARD, LINE, TEXT),
        Kind::Segment(false) => (behind, behind, TEXT),
        Kind::Dark => (DARK, DARK_LINE, CARD),
    };
    if d.itemState.0 & ODS_SELECTED.0 != 0 {
        // Pressed: a step towards middle grey.
        inside = COLORREF((inside.0 >> 1 & 0x7F7F7F) + 0x404040);
    }
    let mut name = [0u16; 64];
    // SAFETY: our own button, painted in the device context Windows gave for it.
    unsafe {
        let n = GetWindowTextW(d.hwndItem, &mut name).max(0) as usize;
        let dpi = GetDpiForWindow(d.hwndItem);
        let mut r = d.rcItem;
        fill(d.hDC, &r, behind);
        let round = if matches!(kind, Kind::Dark) || behind == DARK {
            r.bottom - r.top
        } else {
            scale(8, dpi)
        };
        card(d.hDC, &r, inside, edge, round);
        let strong = !matches!(kind, Kind::Plain | Kind::Segment(false) | Kind::Dark);
        text(
            d.hDC,
            &String::from_utf16_lossy(&name[..n]),
            font(if strong { Font::Strong } else { Font::Body }, dpi),
            color,
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        if d.itemState.0 & ODS_FOCUS.0 != 0 && d.itemState.0 & ODS_NOFOCUSRECT.0 == 0 {
            let m = scale(3, dpi);
            let ring = RECT {
                left: r.left + m,
                top: r.top + m,
                right: r.right - m,
                bottom: r.bottom - m,
            };
            SetTextColor(d.hDC, color);
            let _ = DrawFocusRect(d.hDC, &ring);
        }
    }
}

/// The screen where `h` is, `margin` pixels around it, as a BMP file.
pub fn picture(h: HWND, margin: i32) -> Result<Vec<u8>, String> {
    let mut r = RECT::default();
    // SAFETY: a screen copy into a bitmap made, read and deleted here; the
    // buffer holds w*height 32-bit pixels.
    unsafe {
        GetWindowRect(h, &mut r).map_err(|e| e.to_string())?;
        let (w, height) = (r.right - r.left + 2 * margin, r.bottom - r.top + 2 * margin);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * height * 4) as usize];
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, height);
        let old = SelectObject(dc, bitmap.into());
        let copied = BitBlt(
            dc,
            0,
            0,
            w,
            height,
            Some(screen),
            r.left - margin,
            r.top - margin,
            SRCCOPY | CAPTUREBLT,
        );
        SelectObject(dc, old);
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(px.as_mut_ptr() as *mut _),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        copied.map_err(|e| e.to_string())?;
        if lines == 0 {
            return Err("no pixels".into());
        }
        let mut out = b"BM".to_vec();
        out.extend((54 + px.len() as u32).to_le_bytes());
        out.extend([0; 4]);
        out.extend(54u32.to_le_bytes());
        out.extend(40u32.to_le_bytes());
        out.extend(w.to_le_bytes());
        out.extend(height.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend([0; 24]);
        out.extend(px);
        Ok(out)
    }
}
