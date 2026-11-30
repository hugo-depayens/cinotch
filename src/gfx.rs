//! Рисование: Direct2D + DirectWrite в DIB, на экран — UpdateLayeredWindow с попиксельной прозрачностью.
use crate::util::wide;
use std::collections::HashMap;
use std::sync::Arc;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, p: Option<(f32, f32)>) -> bool {
        matches!(p, Some((px, py)) if px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h)
    }
    pub fn grow(&self, d: f32) -> Rect {
        Rect::new(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Col(pub f32, pub f32, pub f32, pub f32);

pub fn rgb(hex: u32, a: f32) -> Col {
    Col(((hex >> 16) & 0xff) as f32 / 255.0, ((hex >> 8) & 0xff) as f32 / 255.0, (hex & 0xff) as f32 / 255.0, a)
}

impl Col {
    pub fn a(self, a: f32) -> Col {
        Col(self.0, self.1, self.2, a)
    }
}

#[derive(Clone, Copy)]
pub enum Font {
    Title,
    Bold,
    BoldR,
    Body,
    Small,
    SmallR,
    SmallC,
    Tiny,
    Icon,
    /// Крупные цифры телеметрии.
    Big,
    /// Мелкие жирные цифры по центру (в кольце ушка).
    Micro,
    /// Кнопки плеера.
    IconL,
    IconXL,
    BoldC,
    /// Обычный текст с переносом строк (ответы Claude).
    Wrap,
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

pub struct Gfx {
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    wic: IWICImagingFactory,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    fonts: Vec<IDWriteTextFormat>,
    memdc: HDC,
    dib: HBITMAP,
    bits: *mut core::ffi::c_void,
    old: HGDIOBJ,
    dib_w: i32,
    dib_h: i32,
    pub dpi: f32,
    /// Общая прозрачность для плавного появления содержимого.
    pub fade: f32,
    bitmaps: HashMap<String, Option<(ID2D1Bitmap, ID2D1BitmapBrush)>>,
    /// Обложки: картинка и её средний цвет (для подсветки).
    arts: HashMap<String, Option<(ID2D1Bitmap, ID2D1BitmapBrush, Col)>>,
}

fn has_family(dw: &IDWriteFactory, name: &str) -> bool {
    unsafe {
        let mut coll: Option<IDWriteFontCollection> = None;
        if dw.GetSystemFontCollection(&mut coll, false).is_err() {
            return false;
        }
        let Some(coll) = coll else { return false };
        let (mut idx, mut exists) = (0u32, BOOL(0));
        coll.FindFamilyName(&HSTRING::from(name), &mut idx, &mut exists).is_ok() && exists.as_bool()
    }
}

fn text_format(dw: &IDWriteFactory, fam: &str, size: f32, weight: DWRITE_FONT_WEIGHT, align: DWRITE_TEXT_ALIGNMENT) -> Result<IDWriteTextFormat> {
    unsafe {
        let f = dw.CreateTextFormat(&HSTRING::from(fam), None::<&IDWriteFontCollection>, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("ru-ru"))?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        f.SetTextAlignment(align)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        let sign = dw.CreateEllipsisTrimmingSign(&f)?;
        f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 }, &sign)?;
        Ok(f)
    }
}

fn wrap_format(dw: &IDWriteFactory, fam: &str, size: f32) -> Result<IDWriteTextFormat> {
    unsafe {
        let f = dw.CreateTextFormat(&HSTRING::from(fam), None::<&IDWriteFontCollection>, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("ru-ru"))?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
        Ok(f)
    }
}

fn make_rt(d2d: &ID2D1Factory) -> Result<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)> {
    unsafe {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 0.0,
            dpiY: 0.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let rt = d2d.CreateDCRenderTarget(&props)?;
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let brush = rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
        Ok((rt, brush))
    }
}

impl Gfx {
    pub fn new() -> Result<Gfx> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let (rt, brush) = make_rt(&d2d)?;
            let round = d2d.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )?;
            let fam = if has_family(&dw, "Segoe UI Variable Text") { "Segoe UI Variable Text" } else { "Segoe UI" };
            let icons = if has_family(&dw, "Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" };
            let (l, r, c) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_ALIGNMENT_CENTER);
            let fonts = vec![
                text_format(&dw, fam, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, l)?, // Title
                text_format(&dw, fam, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, l)?, // Bold
                text_format(&dw, fam, 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, r)?, // BoldR
                text_format(&dw, fam, 12.5, DWRITE_FONT_WEIGHT_REGULAR, l)?,   // Body
                text_format(&dw, fam, 11.0, DWRITE_FONT_WEIGHT_REGULAR, l)?,   // Small
                text_format(&dw, fam, 11.0, DWRITE_FONT_WEIGHT_REGULAR, r)?,   // SmallR
                text_format(&dw, fam, 11.0, DWRITE_FONT_WEIGHT_REGULAR, c)?,   // SmallC
                text_format(&dw, fam, 9.5, DWRITE_FONT_WEIGHT_REGULAR, l)?,    // Tiny
                text_format(&dw, icons, 13.0, DWRITE_FONT_WEIGHT_REGULAR, c)?, // Icon
                text_format(&dw, fam, 21.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, l)?, // Big
                text_format(&dw, fam, 9.0, DWRITE_FONT_WEIGHT_BOLD, c)?,       // Micro
                text_format(&dw, icons, 15.0, DWRITE_FONT_WEIGHT_REGULAR, c)?, // IconL
                text_format(&dw, icons, 20.0, DWRITE_FONT_WEIGHT_REGULAR, c)?, // IconXL
                text_format(&dw, fam, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, c)?, // BoldC
                wrap_format(&dw, fam, 13.0)?,                                  // Wrap
            ];
            let memdc = CreateCompatibleDC(None);
            Ok(Gfx {
                d2d,
                dw,
                wic,
                rt,
                brush,
                round,
                fonts,
                memdc,
                dib: HBITMAP::default(),
                bits: std::ptr::null_mut(),
                old: HGDIOBJ::default(),
                dib_w: 0,
                dib_h: 0,
                dpi: 96.0,
                fade: 1.0,
                bitmaps: HashMap::new(),
                arts: HashMap::new(),
            })
        }
    }

    fn font(&self, f: Font) -> &IDWriteTextFormat {
        &self.fonts[f as usize]
    }

    /// Холст под самый большой размер чёлки; пересоздаётся при смене DPI.
    pub fn ensure_dib(&mut self, w: i32, h: i32) -> Result<()> {
        if w <= self.dib_w && h <= self.dib_h && !self.dib.is_invalid() {
            return Ok(());
        }
        unsafe {
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let dib = CreateDIBSection(Some(self.memdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let prev = SelectObject(self.memdc, dib.into());
            if self.dib.is_invalid() {
                self.old = prev;
            } else {
                let _ = DeleteObject(self.dib.into());
            }
            self.dib = dib;
            self.bits = bits;
            self.dib_w = w;
            self.dib_h = h;
        }
        Ok(())
    }

    pub fn begin(&mut self, wpx: i32, hpx: i32) -> Result<()> {
        unsafe {
            self.rt.BindDC(self.memdc, &RECT { left: 0, top: 0, right: wpx, bottom: hpx })?;
            self.rt.SetDpi(self.dpi, self.dpi);
            self.rt.BeginDraw();
            self.rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        }
        Ok(())
    }

    pub fn end(&mut self) -> Result<()> {
        let r = unsafe { self.rt.EndDraw(None, None) };
        if let Err(e) = &r {
            if e.code() == D2DERR_RECREATE_TARGET {
                let (rt, brush) = make_rt(&self.d2d)?;
                self.rt = rt;
                self.brush = brush;
                self.bitmaps.clear();
                self.arts.clear();
            }
        }
        r
    }

    pub fn present(&self, hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
        unsafe {
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let screen = GetDC(None);
            let _ = UpdateLayeredWindow(
                hwnd,
                Some(screen),
                Some(&POINT { x, y }),
                Some(&SIZE { cx: w, cy: h }),
                Some(self.memdc),
                Some(&POINT { x: 0, y: 0 }),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen);
        }
    }

    fn color(&self, c: Col) {
        unsafe { self.brush.SetColor(&D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 * self.fade }) }
    }

    /// Чёлка: вогнутые «ушки» у верхнего края, скруглённый низ.
    pub fn notch(&self, x: f32, ear: f32, w: f32, h: f32, rb: f32) -> Result<ID2D1PathGeometry> {
        unsafe {
            let geo = self.d2d.CreatePathGeometry()?;
            let sink = geo.Open()?;
            let (x0, x1) = (x + ear, x + ear + w);
            let rb = rb.min(h / 2.0).min(w / 2.0).max(0.0);
            let e = ear.min(h - rb).max(0.0);
            let arc = |x: f32, y: f32, r: f32, dir| D2D1_ARC_SEGMENT { point: v2(x, y), size: D2D_SIZE_F { width: r, height: r }, rotationAngle: 0.0, sweepDirection: dir, arcSize: D2D1_ARC_SIZE_SMALL };
            sink.BeginFigure(v2(x0 - e, 0.0), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddArc(&arc(x0, e, e, D2D1_SWEEP_DIRECTION_CLOCKWISE));
            sink.AddLine(v2(x0, h - rb));
            sink.AddArc(&arc(x0 + rb, h, rb, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE));
            sink.AddLine(v2(x1 - rb, h));
            sink.AddArc(&arc(x1, h - rb, rb, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE));
            sink.AddLine(v2(x1, e));
            sink.AddArc(&arc(x1 + e, 0.0, e, D2D1_SWEEP_DIRECTION_CLOCKWISE));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            Ok(geo)
        }
    }

    pub fn fill_geo(&self, geo: &ID2D1PathGeometry, c: Col) {
        self.color(c);
        unsafe { self.rt.FillGeometry(geo, &self.brush, None::<&ID2D1Brush>) }
    }

    pub fn stroke_geo(&self, geo: &ID2D1PathGeometry, c: Col, w: f32) {
        self.color(c);
        unsafe { self.rt.DrawGeometry(geo, &self.brush, w, &self.round) }
    }

    /// Подсветка снизу: прозрачно у y0 → цвет у y1.
    pub fn glow(&self, geo: &ID2D1PathGeometry, c: Col, y0: f32, y1: f32) {
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: 0.0 } },
                D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 } },
            ];
            let Ok(coll) = self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v2(0.0, y0), endPoint: v2(0.0, y1) };
            if let Ok(b) = self.rt.CreateLinearGradientBrush(&props, None, &coll) {
                b.SetOpacity(self.fade);
                self.rt.FillGeometry(geo, &b, None::<&ID2D1Brush>);
            }
        }
    }

    pub fn clip(&self, r: Rect) {
        unsafe { self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) }
    }

    pub fn unclip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() }
    }

    pub fn rrect(&self, r: Rect, rad: f32, c: Col) {
        self.color(c);
        unsafe { self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad }, &self.brush) }
    }

    pub fn circle(&self, cx: f32, cy: f32, r: f32, c: Col) {
        self.color(c);
        unsafe { self.rt.FillEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: r, radiusY: r }, &self.brush) }
    }

    pub fn ring(&self, cx: f32, cy: f32, r: f32, c: Col, w: f32) {
        self.color(c);
        unsafe { self.rt.DrawEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: r, radiusY: r }, &self.brush, w, &self.round) }
    }

    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Col, w: f32) {
        self.color(c);
        unsafe { self.rt.DrawLine(v2(x0, y0), v2(x1, y1), &self.brush, w, &self.round) }
    }

    pub fn polyline(&self, pts: &[(f32, f32)], c: Col, w: f32) {
        if pts.len() < 2 {
            return;
        }
        unsafe {
            let Ok(geo) = self.d2d.CreatePathGeometry() else { return };
            let Ok(sink) = geo.Open() else { return };
            sink.BeginFigure(v2(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_HOLLOW);
            for p in &pts[1..] {
                sink.AddLine(v2(p.0, p.1));
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.color(c);
                self.rt.DrawGeometry(&geo, &self.brush, w, &self.round);
            }
        }
    }

    /// Дуга от угла a0 до a1 (радианы, по часовой от «трёх часов»).
    pub fn arc(&self, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, c: Col, w: f32) {
        unsafe {
            let Ok(geo) = self.d2d.CreatePathGeometry() else { return };
            let Ok(sink) = geo.Open() else { return };
            sink.BeginFigure(v2(cx + r * a0.cos(), cy + r * a0.sin()), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: v2(cx + r * a1.cos(), cy + r * a1.sin()),
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if a1 - a0 > std::f32::consts::PI { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.color(c);
                self.rt.DrawGeometry(&geo, &self.brush, w, &self.round);
            }
        }
    }

    pub fn text(&self, s: &str, f: Font, r: Rect, c: Col) {
        if s.is_empty() || r.w <= 0.0 {
            return;
        }
        self.color(c);
        unsafe { self.rt.DrawText(&wide(s), self.font(f), &r.d2d(), &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL) }
    }

    /// Текст с переносом в прямоугольнике, сдвинутый на `scroll`; возвращает полную высоту текста.
    pub fn text_wrap(&self, s: &str, r: Rect, scroll: f32, c: Col) -> f32 {
        unsafe {
            let Ok(layout) = self.dw.CreateTextLayout(&wide(s), self.font(Font::Wrap), r.w, 100_000.0) else { return 0.0 };
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            self.color(c);
            self.clip(r);
            self.rt.DrawTextLayout(v2(r.x, r.y - scroll), &layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            self.unclip();
            m.height
        }
    }

    pub fn measure(&self, s: &str, f: Font) -> f32 {
        unsafe {
            let Ok(layout) = self.dw.CreateTextLayout(&wide(s), self.font(f), 4096.0, 64.0) else { return 0.0 };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() {
                m.widthIncludingTrailingWhitespace
            } else {
                0.0
            }
        }
    }

    /// Круглый аватар; пока картинки нет — буква на сером кружке.
    pub fn avatar(&mut self, url: &str, bytes: Option<&Arc<Vec<u8>>>, cx: f32, cy: f32, r: f32, name: &str) {
        if !self.bitmaps.contains_key(url) {
            if let Some(b) = bytes {
                let bm = self.decode(b).ok();
                self.bitmaps.insert(url.to_string(), bm);
            }
        }
        if let Some(Some((bmp, brush))) = self.bitmaps.get(url) {
            unsafe {
                let sz = bmp.GetSize();
                let k = 2.0 * r / sz.width.max(1.0);
                let m = Matrix3x2::scale(k, k) * Matrix3x2::translation(cx - r, cy - r);
                brush.SetTransform(&m);
                brush.SetOpacity(self.fade);
                self.rt.FillEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: r, radiusY: r }, brush);
            }
            return;
        }
        self.circle(cx, cy, r, rgb(0x30363d, 1.0));
        let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
        self.text(&letter, Font::SmallC, Rect::new(cx - r, cy - r, 2.0 * r, 2.0 * r), rgb(0xc9d1d9, 1.0));
    }

    /// Сохранить нарисованное (левый верхний угол w×h) в PNG с прозрачностью — для картинок README.
    pub fn save_png(&self, path: &std::path::Path, w: i32, h: i32) -> Result<()> {
        unsafe {
            let _ = GdiFlush();
            let (w, h) = (w.min(self.dib_w) as usize, h.min(self.dib_h) as usize);
            let stride = self.dib_w as usize * 4;
            let src = std::slice::from_raw_parts(self.bits as *const u8, stride * self.dib_h as usize);
            let mut buf = vec![0u8; w * 4 * h];
            for y in 0..h {
                buf[y * w * 4..(y + 1) * w * 4].copy_from_slice(&src[y * stride..y * stride + w * 4]);
            }
            let bmp = self.wic.CreateBitmapFromMemory(w as u32, h as u32, &GUID_WICPixelFormat32bppPBGRA, (w * 4) as u32, &buf)?;
            let stream = self.wic.CreateStream()?;
            stream.InitializeFromFilename(&HSTRING::from(path.as_os_str()), GENERIC_WRITE.0)?;
            let enc = self.wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let (mut frame, mut props) = (None, None);
            enc.CreateNewFrame(&mut frame, &mut props)?;
            let frame = frame.ok_or_else(|| Error::from(E_FAIL))?;
            frame.Initialize(props.as_ref())?;
            frame.SetSize(w as u32, h as u32)?;
            let mut fmt = GUID_WICPixelFormat32bppBGRA;
            frame.SetPixelFormat(&mut fmt)?;
            frame.WriteSource(&bmp, std::ptr::null())?;
            frame.Commit()?;
            enc.Commit()
        }
    }

    /// Средний цвет обложки (картинка разбирается и кэшируется при первом обращении).
    pub fn art_avg(&mut self, key: &str, bytes: Option<&Arc<Vec<u8>>>) -> Option<Col> {
        if !self.arts.contains_key(key) {
            let b = bytes?;
            if self.arts.len() > 6 {
                self.arts.clear();
            }
            let v = self.decode(b).ok().map(|(bmp, brush)| {
                let avg = self.average(b).unwrap_or(rgb(0x3fb950, 1.0));
                (bmp, brush, avg)
            });
            self.arts.insert(key.to_string(), v);
        }
        self.arts.get(key)?.as_ref().map(|a| a.2)
    }

    /// Обложка «по заполнению» в скруглённом прямоугольнике; возвращает её средний цвет.
    pub fn art(&mut self, key: &str, bytes: Option<&Arc<Vec<u8>>>, r: Rect, rad: f32) -> Option<Col> {
        if !self.arts.contains_key(key) {
            let b = bytes?;
            if self.arts.len() > 6 {
                self.arts.clear();
            }
            let v = self.decode(b).ok().map(|(bmp, brush)| {
                let avg = self.average(b).unwrap_or(rgb(0x3fb950, 1.0));
                (bmp, brush, avg)
            });
            self.arts.insert(key.to_string(), v);
        }
        let (bmp, brush, avg) = self.arts.get(key)?.as_ref()?;
        unsafe {
            let sz = bmp.GetSize();
            let k = (r.w / sz.width.max(1.0)).max(r.h / sz.height.max(1.0));
            let (dw, dh) = (sz.width * k, sz.height * k);
            let m = Matrix3x2::scale(k, k) * Matrix3x2::translation(r.x + (r.w - dw) / 2.0, r.y + (r.h - dh) / 2.0);
            brush.SetTransform(&m);
            brush.SetOpacity(self.fade);
            self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad }, brush);
        }
        Some(*avg)
    }

    /// Средний цвет картинки: уменьшаем до 1×1 и чуть осветляем, чтобы подсветка не была грязной.
    fn average(&self, bytes: &[u8]) -> Result<Col> {
        unsafe {
            let stream = self.wic.CreateStream()?;
            stream.InitializeFromMemory(bytes)?;
            let dec = self.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            let frame = dec.GetFrame(0)?;
            let conv = self.wic.CreateFormatConverter()?;
            conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None::<&IWICPalette>, 0.0, WICBitmapPaletteTypeMedianCut)?;
            let sc = self.wic.CreateBitmapScaler()?;
            sc.Initialize(&conv, 1, 1, WICBitmapInterpolationModeFant)?;
            let mut px = [0u8; 4];
            sc.CopyPixels(std::ptr::null(), 4, &mut px)?;
            let (b, g, r) = (px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0);
            let m = r.max(g).max(b).max(0.05);
            let k = (0.85 / m).min(3.0);
            Ok(Col((r * k).min(1.0), (g * k).min(1.0), (b * k).min(1.0), 1.0))
        }
    }

    fn decode(&self, bytes: &[u8]) -> Result<(ID2D1Bitmap, ID2D1BitmapBrush)> {
        unsafe {
            let stream = self.wic.CreateStream()?;
            stream.InitializeFromMemory(bytes)?;
            let dec = self.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            let frame = dec.GetFrame(0)?;
            let conv = self.wic.CreateFormatConverter()?;
            conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None::<&IWICPalette>, 0.0, WICBitmapPaletteTypeMedianCut)?;
            let bmp = self.rt.CreateBitmapFromWicBitmap(&conv, None)?;
            let props = D2D1_BITMAP_BRUSH_PROPERTIES { extendModeX: D2D1_EXTEND_MODE_CLAMP, extendModeY: D2D1_EXTEND_MODE_CLAMP, interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR };
            let brush = self.rt.CreateBitmapBrush(&bmp, Some(&props), None)?;
            Ok((bmp, brush))
        }
    }
}

impl Drop for Gfx {
    fn drop(&mut self) {
        unsafe {
            if !self.dib.is_invalid() {
                SelectObject(self.memdc, self.old);
                let _ = DeleteObject(self.dib.into());
            }
            let _ = DeleteDC(self.memdc);
        }
    }
}
