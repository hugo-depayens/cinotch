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
    /// Название трека.
    Head,
    /// Вывод терминала (не переводится).
    Mono,
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

struct MdItem {
    kind: crate::md::Kind,
    layout: Option<IDWriteTextLayout>,
    text: String,
    x: f32,
    y: f32,
    h: f32,
    /// Подложки под кодом внутри строки (относительно блока).
    bgs: Vec<Rect>,
}

struct MdCache {
    key: u64,
    w: f32,
    items: Vec<MdItem>,
    h: f32,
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
    dash: ID2D1StrokeStyle,
    /// Разметка ответов Claude: шрифты (текст, h1, h2, моноширинный), кисти для кода и ссылок, кэш раскладки.
    md_fmt: Vec<IDWriteTextFormat>,
    mono: String,
    md_brush: Option<(ID2D1SolidColorBrush, ID2D1SolidColorBrush)>,
    md: Option<MdCache>,
    /// Размытая обложка: та же картинка, сжатая до 5×5 и растянутая обратно.
    blurs: HashMap<String, Option<ID2D1BitmapBrush>>,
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
    wrap_weight(dw, fam, size, DWRITE_FONT_WEIGHT_REGULAR)
}

fn wrap_weight(dw: &IDWriteFactory, fam: &str, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
    unsafe {
        let f = dw.CreateTextFormat(&HSTRING::from(fam), None::<&IDWriteFontCollection>, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("ru-ru"))?;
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
            let mono = if has_family(&dw, "Cascadia Mono") { "Cascadia Mono" } else { "Consolas" }.to_string();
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
                text_format(&dw, fam, 17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, l)?, // Head
                text_format(&dw, &mono, 11.5, DWRITE_FONT_WEIGHT_REGULAR, l)?, // Mono
            ];
            let md_fmt = vec![
                wrap_format(&dw, fam, 13.0)?,
                wrap_weight(&dw, fam, 16.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                wrap_weight(&dw, fam, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                wrap_format(&dw, &mono, 12.0)?,
            ];
            let dash = d2d.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_CUSTOM,
                    dashOffset: 0.0,
                },
                Some(&[3.0, 3.0]),
            )?;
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
                dash,
                md_fmt,
                mono,
                md_brush: None,
                md: None,
                blurs: HashMap::new(),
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
                self.blurs.clear();
                self.md_brush = None;
                self.md = None;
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

    /// Цвет кисти без общей прозрачности (она уже учтена в `c`).
    fn brush_alpha(&self, c: Col) {
        unsafe { self.brush.SetColor(&D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 }) }
    }

    fn color(&self, c: Col) {
        unsafe { self.brush.SetColor(&D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 * self.fade }) }
    }

    /// Чёлка: вогнутые «ушки» у верхнего края, скруглённый низ.
    /// Сложить или вычесть фигуры: одна общая фигура — один градиент без швов.
    pub fn combine(&self, a: &ID2D1Geometry, b: &ID2D1Geometry, mode: D2D1_COMBINE_MODE) -> Option<ID2D1Geometry> {
        unsafe {
            let out = self.d2d.CreatePathGeometry().ok()?;
            let sink = out.Open().ok()?;
            a.CombineWithGeometry(b, mode, None, 0.05, &sink).ok()?;
            sink.Close().ok()?;
            out.cast().ok()
        }
    }

    /// Прорезь между ушком и чёлкой: ровный полукруг сверху (вершина на apex) и прямые стенки вниз.
    pub fn slot(&self, xa: f32, xb: f32, apex: f32) -> Option<ID2D1Geometry> {
        unsafe {
            let r = (xb - xa) / 2.0;
            let c = apex + r;
            let circle: ID2D1Geometry = self.d2d.CreateEllipseGeometry(&D2D1_ELLIPSE { point: v2(xa + r, c), radiusX: r, radiusY: r }).ok()?.cast().ok()?;
            let rect: ID2D1Geometry = self.d2d.CreateRectangleGeometry(&Rect::new(xa, c, xb - xa, 400.0).d2d()).ok()?.cast().ok()?;
            self.combine(&circle, &rect, D2D1_COMBINE_MODE_UNION)
        }
    }

    pub fn d2d_rect(&self, r: Rect) -> Result<ID2D1Geometry> {
        unsafe { self.d2d.CreateRectangleGeometry(&r.d2d())?.cast() }
    }

    pub fn fill_any(&self, geo: &ID2D1Geometry, c: Col) {
        self.color(c);
        unsafe { self.rt.FillGeometry(geo, &self.brush, None::<&ID2D1Brush>) }
    }

    pub fn stroke_any(&self, geo: &ID2D1Geometry, c: Col, w: f32) {
        self.color(c);
        unsafe { self.rt.DrawGeometry(geo, &self.brush, w, &self.round) }
    }

    /// Вертикальная подсветка по любой фигуре (как `glow`).
    pub fn glow_any(&self, geo: &ID2D1Geometry, c: Col, y0: f32, y1: f32) {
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

    /// Скруглённый прямоугольник как фигура (для заливки, подсветки, обводки).
    pub fn rrect_geo(&self, r: Rect, rad: f32) -> Result<ID2D1Geometry> {
        unsafe { self.d2d.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad })?.cast() }
    }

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

    /// Сдвиг всего, что рисуется дальше (выезд содержимого при раскрытии, «кармашек» под курсором).
    pub fn translate(&self, dx: f32, dy: f32) {
        unsafe { self.rt.SetTransform(&Matrix3x2::translation(dx, dy)) }
    }

    pub fn untranslate(&self) {
        unsafe { self.rt.SetTransform(&Matrix3x2::identity()) }
    }

    fn vgrad(&self, y0: f32, c0: Col, y1: f32, c1: Col) -> Option<ID2D1LinearGradientBrush> {
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: D2D1_COLOR_F { r: c0.0, g: c0.1, b: c0.2, a: c0.3 } },
                D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { r: c1.0, g: c1.1, b: c1.2, a: c1.3 } },
            ];
            let coll = self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok()?;
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v2(0.0, y0), endPoint: v2(0.0, y1) };
            let b = self.rt.CreateLinearGradientBrush(&props, None, &coll).ok()?;
            b.SetOpacity(self.fade);
            Some(b)
        }
    }

    /// Мягкое пятно света (радиальный градиент) — подсветка под курсором.
    pub fn spot(&self, cx: f32, cy: f32, r: f32, c: Col) {
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 } },
                D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: 0.0 } },
            ];
            let Ok(coll) = self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center: v2(cx, cy), gradientOriginOffset: v2(0.0, 0.0), radiusX: r, radiusY: r };
            if let Ok(b) = self.rt.CreateRadialGradientBrush(&props, None, &coll) {
                b.SetOpacity(self.fade);
                self.rt.FillEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: r, radiusY: r }, &b);
            }
        }
    }

    /// Вертикальный градиент по фигуре.
    pub fn grad_geo(&self, geo: &ID2D1PathGeometry, y0: f32, c0: Col, y1: f32, c1: Col) {
        if let Some(b) = self.vgrad(y0, c0, y1, c1) {
            unsafe { self.rt.FillGeometry(geo, &b, None::<&ID2D1Brush>) }
        }
    }

    /// Вертикальный градиент в скруглённом прямоугольнике.
    pub fn grad_rrect(&self, r: Rect, rad: f32, c0: Col, c1: Col) {
        if let Some(b) = self.vgrad(r.y, c0, r.y + r.h, c1) {
            unsafe { self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad }, &b) }
        }
    }

    pub fn rrect_stroke(&self, r: Rect, rad: f32, c: Col, w: f32, dashed: bool) {
        self.color(c);
        let style = if dashed { &self.dash } else { &self.round };
        unsafe { self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad }, &self.brush, w, style) }
    }

    /// Внутренняя тень: тёмные кольца от края внутрь — углубление, «кармашек» в экране.
    pub fn inset_shadow(&self, r: Rect, rad: f32, depth: f32, a: f32) {
        let n = (depth / 1.5).ceil().max(1.0) as i32;
        for i in 0..n {
            let k = i as f32 / n as f32;
            let d = 0.75 + i as f32 * 1.5;
            let rr = Rect::new(r.x + d, r.y + d, r.w - 2.0 * d, r.h - 2.0 * d);
            if rr.w <= 0.0 || rr.h <= 0.0 {
                break;
            }
            self.rrect_stroke(rr, (rad - d).max(1.0), rgb(0x000000, a * (1.0 - k) * (1.0 - k)), 1.6, false);
        }
    }

    /// Размытая обложка по фигуре: картинка 5×5, растянутая с плавной интерполяцией.
    pub fn art_blur(&mut self, key: &str, bytes: Option<&Arc<Vec<u8>>>, geo: &ID2D1PathGeometry, r: Rect, a: f32) -> bool {
        if !self.blurs.contains_key(key) {
            let Some(b) = bytes else { return false };
            if self.blurs.len() > 6 {
                self.blurs.clear();
            }
            let v = self.tiny(b, 5).ok();
            self.blurs.insert(key.to_string(), v);
        }
        let Some(Some(brush)) = self.blurs.get(key) else { return false };
        unsafe {
            let m = Matrix3x2::scale(r.w / 5.0, r.h / 5.0) * Matrix3x2::translation(r.x, r.y);
            brush.SetTransform(&m);
            brush.SetOpacity(a * self.fade);
            self.rt.FillGeometry(geo, brush, None::<&ID2D1Brush>);
        }
        true
    }

    fn tiny(&self, bytes: &[u8], n: u32) -> Result<ID2D1BitmapBrush> {
        unsafe {
            let stream = self.wic.CreateStream()?;
            stream.InitializeFromMemory(bytes)?;
            let dec = self.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            let frame = dec.GetFrame(0)?;
            let conv = self.wic.CreateFormatConverter()?;
            conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None::<&IWICPalette>, 0.0, WICBitmapPaletteTypeMedianCut)?;
            let sc = self.wic.CreateBitmapScaler()?;
            sc.Initialize(&conv, n, n, WICBitmapInterpolationModeFant)?;
            let bmp = self.rt.CreateBitmapFromWicBitmap(&sc, None)?;
            let props = D2D1_BITMAP_BRUSH_PROPERTIES { extendModeX: D2D1_EXTEND_MODE_CLAMP, extendModeY: D2D1_EXTEND_MODE_CLAMP, interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR };
            self.rt.CreateBitmapBrush(&bmp, Some(&props), None)
        }
    }

    /// Раскладка ответа Claude под ширину `w`; возвращает полную высоту. Кэшируется: пересчёт только при новом тексте.
    pub fn md_layout(&mut self, text: &str, w: f32) -> f32 {
        use std::hash::{Hash, Hasher};
        let mut hs = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hs);
        let key = hs.finish();
        if let Some(c) = &self.md {
            if c.key == key && (c.w - w).abs() < 0.5 {
                return c.h;
            }
        }
        if self.md_brush.is_none() {
            unsafe {
                let mk = |c: Col| self.rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: 1.0 }, None).ok();
                if let (Some(a), Some(b)) = (mk(rgb(0xffa657, 1.0)), mk(rgb(0x79c0ff, 1.0))) {
                    self.md_brush = Some((a, b));
                }
            }
        }
        let blocks = crate::md::parse(text);
        let mut items: Vec<MdItem> = Vec::new();
        let mut y = 0.0f32;
        let mut prev: Option<crate::md::Kind> = None;
        for b in blocks {
            use crate::md::Kind as K;
            let gap = match (&prev, &b.kind) {
                (None, _) => 0.0,
                (_, K::Head(_)) => 14.0,
                (Some(K::Bullet(..)), K::Bullet(..)) => 4.0,
                (Some(K::Tool(_)), K::Tool(_)) => 5.0,
                _ => 9.0,
            };
            y += gap;
            let (fmt, x, pad) = match &b.kind {
                K::Head(1) | K::Head(2) => (1, 0.0, 0.0),
                K::Head(_) => (2, 0.0, 0.0),
                K::Bullet(lvl, _) => (0, 16.0 + *lvl as f32 * 14.0, 0.0),
                K::Quote => (0, 12.0, 0.0),
                K::Code | K::Table => (3, 10.0, 8.0),
                _ => (0, 0.0, 0.0),
            };
            let mut it = MdItem { kind: b.kind.clone(), layout: None, text: b.text.clone(), x, y, h: 0.0, bgs: Vec::new() };
            match &b.kind {
                K::Tool(_) => it.h = 24.0,
                K::Rule => it.h = 1.0,
                K::Question => {
                    // Пузырь справа: ширина по тексту, не шире трёх четвертей.
                    let maxw = (w * 0.75 - 24.0).max(40.0);
                    let Ok(layout) = (unsafe { self.dw.CreateTextLayout(&wide(&b.text), &self.md_fmt[0], maxw, 100_000.0) }) else { continue };
                    let mut m = DWRITE_TEXT_METRICS::default();
                    unsafe {
                        let _ = layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, 13.0 * 1.42, 13.0 * 1.1);
                        let _ = layout.GetMetrics(&mut m);
                    }
                    it.x = w - m.widthIncludingTrailingWhitespace.min(maxw) - 14.0;
                    it.h = m.height + 14.0;
                    it.layout = Some(layout);
                }
                _ => {
                    let lw = (w - x - if pad > 0.0 { 10.0 } else { 0.0 }).max(20.0);
                    let Ok(layout) = (unsafe { self.dw.CreateTextLayout(&wide(&b.text), &self.md_fmt[fmt], lw, 100_000.0) }) else { continue };
                    unsafe {
                        let size = [13.0, 16.0, 14.0, 12.0][fmt];
                        let _ = layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, size * 1.42, size * 1.1);
                        let mono = HSTRING::from(self.mono.as_str());
                        for sp in &b.spans {
                            let r = DWRITE_TEXT_RANGE { startPosition: sp.start, length: sp.len };
                            match sp.style {
                                crate::md::Style::Bold => {
                                    let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, r);
                                }
                                crate::md::Style::Italic => {
                                    let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, r);
                                }
                                crate::md::Style::Code => {
                                    let _ = layout.SetFontFamilyName(&mono, r);
                                    let _ = layout.SetFontSize(12.0, r);
                                    if let Some((code, _)) = &self.md_brush {
                                        let _ = layout.SetDrawingEffect(code, r);
                                    }
                                }
                                crate::md::Style::Link => {
                                    let _ = layout.SetUnderline(true, r);
                                    if let Some((_, link)) = &self.md_brush {
                                        let _ = layout.SetDrawingEffect(link, r);
                                    }
                                }
                            }
                        }
                        let mut m = DWRITE_TEXT_METRICS::default();
                        let _ = layout.GetMetrics(&mut m);
                        it.h = m.height + 2.0 * pad;
                        // Подложки под `кодом` внутри текста.
                        for sp in b.spans.iter().filter(|s| s.style == crate::md::Style::Code) {
                            let mut buf = [DWRITE_HIT_TEST_METRICS::default(); 8];
                            let mut n = 0u32;
                            if layout.HitTestTextRange(sp.start, sp.len, 0.0, 0.0, Some(&mut buf), &mut n).is_ok() {
                                for h in &buf[..(n as usize).min(8)] {
                                    it.bgs.push(Rect::new(h.left - 3.0, h.top + 1.0, h.width + 6.0, h.height - 1.0));
                                }
                            }
                        }
                    }
                    it.layout = Some(layout);
                }
            }
            y += it.h;
            prev = Some(b.kind);
            items.push(it);
        }
        self.md = Some(MdCache { key, w, items, h: y });
        y
    }

    /// Нарисовать разложенный ответ в `r`, прокрученный на `scroll`. `fresh` 0..1 — последний вопрос
    /// ещё выезжает справа (анимация отправки).
    pub fn md_draw(&self, r: Rect, scroll: f32, fresh: f32) {
        use crate::md::Kind as K;
        let Some(c) = &self.md else { return };
        if let Some((a, b)) = &self.md_brush {
            unsafe {
                a.SetOpacity(self.fade);
                b.SetOpacity(self.fade);
            }
        }
        self.clip(r);
        let last_q = c.items.iter().rposition(|i| i.kind == K::Question);
        for (idx, it) in c.items.iter().enumerate() {
            let y = r.y + it.y - scroll;
            if y + it.h < r.y - 2.0 || y > r.y + r.h + 2.0 {
                continue;
            }
            let x = r.x + it.x;
            match &it.kind {
                K::Question => {
                    let k = if Some(idx) == last_q { fresh.clamp(0.0, 1.0) } else { 1.0 };
                    let ease = 1.0 - (1.0 - k) * (1.0 - k);
                    let dx = (1.0 - ease) * 28.0;
                    let fade = self.fade;
                    let bubble = Rect::new(x - 12.0 + dx, y, r.x + r.w - x + 12.0, it.h);
                    self.color(rgb(0xd97757, 0.26 * ease));
                    unsafe { self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: bubble.d2d(), radiusX: 13.0, radiusY: 13.0 }, &self.brush) }
                    if let Some(layout) = &it.layout {
                        self.brush_alpha(rgb(0xf0f3f6, 0.95 * ease * fade));
                        unsafe { self.rt.DrawTextLayout(v2(x + dx, y + 7.0), layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE) }
                    }
                }
                K::Rule => self.line(r.x, y, r.x + r.w, y, rgb(0xffffff, 0.12), 1.0),
                K::Tool(ok) => {
                    let col = if *ok { 0x3fb950 } else { 0xff7b72 };
                    let tw = (self.measure(&it.text, Font::Small) + 34.0).min(r.w);
                    let chip = Rect::new(r.x, y, tw, 22.0);
                    self.rrect(chip, 11.0, rgb(col, 0.13));
                    self.text(if *ok { "\u{E73E}" } else { "\u{E711}" }, Font::Icon, Rect::new(chip.x + 4.0, y, 20.0, 22.0), rgb(col, 1.0));
                    self.text(&it.text, Font::Small, Rect::new(chip.x + 24.0, y + 1.0, tw - 30.0, 20.0), rgb(0xe6edf3, 0.95));
                }
                _ => {
                    let Some(layout) = &it.layout else { continue };
                    let (pad, col) = match &it.kind {
                        K::Code | K::Table => {
                            self.rrect(Rect::new(r.x, y, r.w, it.h), 8.0, rgb(0xffffff, if it.kind == K::Code { 0.06 } else { 0.035 }));
                            (8.0, rgb(0xe6edf3, 0.95))
                        }
                        K::Head(_) => (0.0, rgb(0xffffff, 1.0)),
                        K::Quote => {
                            self.rrect(Rect::new(r.x + 2.0, y + 2.0, 3.0, it.h - 4.0), 1.5, rgb(0xd97757, 0.7));
                            (0.0, rgb(0xc9d1d9, 0.85))
                        }
                        K::Bullet(_, marker) => {
                            let mw = if marker == "•" { 10.0 } else { 18.0 };
                            self.text(marker, Font::Body, Rect::new(x - mw - 4.0, y - 1.0, mw + 2.0, 20.0), rgb(0xd97757, 0.95));
                            (0.0, rgb(0xf0f3f6, 0.92))
                        }
                        _ => (0.0, rgb(0xf0f3f6, 0.92)),
                    };
                    for bg in &it.bgs {
                        self.rrect(Rect::new(x + pad + bg.x, y + pad + bg.y, bg.w, bg.h), 4.0, rgb(0xffffff, 0.08));
                    }
                    self.color(col);
                    unsafe { self.rt.DrawTextLayout(v2(x + if pad > 0.0 { pad + 2.0 } else { 0.0 }, y + pad), layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE) }
                }
            }
        }
        self.unclip();
    }

    fn field_layout(&self, text: &str, w: f32) -> Option<IDWriteTextLayout> {
        unsafe {
            let l = self.dw.CreateTextLayout(&wide(text), &self.md_fmt[0], w.max(10.0), 10_000.0).ok()?;
            let _ = l.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, 19.0, 14.5);
            Some(l)
        }
    }

    /// Высота текста поля ввода при ширине `w` (пустое — одна строка).
    pub fn field_height(&self, text: &str, w: f32) -> f32 {
        let Some(l) = self.field_layout(if text.is_empty() { " " } else { text }, w) else { return 19.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = l.GetMetrics(&mut m);
        }
        m.height.max(19.0)
    }

    /// Поле ввода: текст с переносом, выделение, курсор. `caret`/`sel` — в буквах. `dy` — прокрутка поля.
    pub fn field(&self, text: &str, r: Rect, dy: f32, caret: usize, sel: Option<(usize, usize)>, show_caret: bool, c: Col) {
        let Some(l) = self.field_layout(text, r.w) else { return };
        let u16_at = |i: usize| -> u32 { text.chars().take(i).map(|ch| ch.len_utf16() as u32).sum() };
        self.clip(r.grow(1.0));
        unsafe {
            if let Some((a, b)) = sel {
                let mut buf = [DWRITE_HIT_TEST_METRICS::default(); 16];
                let mut n = 0u32;
                let (s0, s1) = (u16_at(a), u16_at(b));
                if l.HitTestTextRange(s0, s1 - s0, r.x, r.y - dy, Some(&mut buf), &mut n).is_ok() {
                    for h in &buf[..(n as usize).min(16)] {
                        self.rrect(Rect::new(h.left, h.top, h.width.max(3.0), h.height), 3.0, rgb(0xd97757, 0.45));
                    }
                }
            }
            self.color(c);
            self.rt.DrawTextLayout(v2(r.x, r.y - dy), &l, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            if show_caret {
                let (mut x, mut y) = (0.0f32, 0.0f32);
                let mut m = DWRITE_HIT_TEST_METRICS::default();
                if l.HitTestTextPosition(u16_at(caret), false, &mut x, &mut y, &mut m).is_ok() {
                    self.line(r.x + x, r.y - dy + y + 2.0, r.x + x, r.y - dy + y + m.height.max(17.0) - 2.0, rgb(0xffffff, 0.95), 1.4);
                }
            }
        }
        self.unclip();
    }

    /// Положение курсора (DIP от начала поля), чтобы прокрутить поле к нему.
    pub fn field_caret_y(&self, text: &str, w: f32, caret: usize) -> f32 {
        let Some(l) = self.field_layout(text, w) else { return 0.0 };
        let pos: u32 = text.chars().take(caret).map(|ch| ch.len_utf16() as u32).sum();
        let (mut x, mut y) = (0.0f32, 0.0f32);
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            let _ = l.HitTestTextPosition(pos, false, &mut x, &mut y, &mut m);
        }
        y
    }

    /// Щелчок в поле: какая буква под точкой (px, py от начала текста).
    pub fn field_hit(&self, text: &str, w: f32, px: f32, py: f32) -> usize {
        let Some(l) = self.field_layout(text, w) else { return 0 };
        let (mut trailing, mut inside) = (BOOL(0), BOOL(0));
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            if l.HitTestPoint(px, py, &mut trailing, &mut inside, &mut m).is_err() {
                return text.chars().count();
            }
        }
        let pos16 = m.textPosition + if trailing.as_bool() { m.length } else { 0 };
        let mut acc = 0u32;
        for (i, ch) in text.chars().enumerate() {
            if acc >= pos16 {
                return i;
            }
            acc += ch.len_utf16() as u32;
        }
        text.chars().count()
    }

    pub fn text(&self, s: &str, f: Font, r: Rect, c: Col) {
        if s.is_empty() || r.w <= 0.0 {
            return;
        }
        self.color(c);
        let s = if matches!(f, Font::Mono) { std::borrow::Cow::Borrowed(s) } else { crate::i18n::tr(s) };
        unsafe { self.rt.DrawText(&wide(&s), self.font(f), &r.d2d(), &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL) }
    }

    /// Текст с переносом по словам, сверху вниз; выравнивание — как у шрифта.
    pub fn text_wrap(&self, s: &str, f: Font, r: Rect, c: Col) {
        if s.is_empty() || r.w <= 0.0 {
            return;
        }
        self.color(c);
        let s = crate::i18n::tr(s);
        unsafe {
            let Ok(layout) = self.dw.CreateTextLayout(&wide(&s), self.font(f), r.w, r.h) else { return };
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            self.rt.DrawTextLayout(v2(r.x, r.y), &layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            self.rt.PopAxisAlignedClip();
        }
    }

    /// Ширина текста поля ввода в одну строку (куда дописать серую подсказку).
    pub fn field_width(&self, text: &str) -> f32 {
        let Some(l) = self.field_layout(text, 10_000.0) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            if l.GetMetrics(&mut m).is_ok() {
                m.widthIncludingTrailingWhitespace
            } else {
                0.0
            }
        }
    }

    pub fn measure(&self, s: &str, f: Font) -> f32 {
        let s = crate::i18n::tr(s);
        unsafe {
            let Ok(layout) = self.dw.CreateTextLayout(&wide(&s), self.font(f), 4096.0, 64.0) else { return 0.0 };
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

    /// Картинка (иконка программы, файла) по ключу, вписанная в прямоугольник; false — картинки ещё нет.
    pub fn image(&mut self, key: &str, bytes: Option<&Arc<Vec<u8>>>, r: Rect, a: f32) -> bool {
        if !self.bitmaps.contains_key(key) {
            let Some(b) = bytes else { return false };
            let bm = self.decode(b).ok();
            self.bitmaps.insert(key.to_string(), bm);
        }
        let Some(Some((bmp, brush))) = self.bitmaps.get(key) else { return false };
        unsafe {
            let sz = bmp.GetSize();
            let k = (r.w / sz.width.max(1.0)).min(r.h / sz.height.max(1.0));
            let m = Matrix3x2::scale(k, k) * Matrix3x2::translation(r.x + (r.w - sz.width * k) / 2.0, r.y + (r.h - sz.height * k) / 2.0);
            brush.SetTransform(&m);
            brush.SetOpacity(a * self.fade);
            self.rt.FillRectangle(&r.d2d(), brush);
        }
        true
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
