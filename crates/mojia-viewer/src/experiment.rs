//! `docs/24` §13 的四个"验证型实验"。
//!
//! 为什么放在二进制里而不是 `examples/`：`examples/` 是独立 crate，进不来
//! `canvas`/`surface` 这些私有模块；而这几项检查必须用**真的** GTK 渲染器与
//! 真的 cairo surface，所以挂在同一个二进制上、用环境变量开关（和
//! `MOJIA_VIRTUAL_OUTPUT` 一样的"一变量实验"套路）。
//!
//! ```text
//! cargo run -p mojia-viewer -- --experiment bounds
//! cargo run -p mojia-viewer -- --experiment pan
//! cargo run -p mojia-viewer -- --experiment premul
//! cargo run -p mojia-viewer -- --experiment decode-diff:/path/to.jpg
//! cargo run -p mojia-viewer -- --experiment selfcheck        # 端到端自检（§18.3）
//! sh scripts/viewer-check.sh all                            # 上面四条一次跑完
//! ```
//!
//! ① `bounds`：`Snapshot::append_cairo(bounds)` 的 bounds 是不是栅格化区域
//! （决定"100MP 图放大 400% 会不会 OOM"）；
//! ② `pan`：平移时每帧的 CPU 成本（决定 V1 要不要上"整帧 texture + GskTransform"）；
//! ④ `premul`：RGBA8 ↔ cairo ARgb32 ↔ `GdkMemoryTexture` 的往返是否保真；
//! ③ `decode-diff`：`image` 与 `gdk-pixbuf` 两条解码路径差多少（V5 接兜底前的基线）。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gtk::gio;
use gtk::prelude::*;
use mojia_image_core::{decode, save, Raster};

use mojia_image_core::view::Zoom;

use crate::artwork::{self, premultiplied_bgra};
use crate::canvas::ZOOM_STEP;
use crate::surface;

static REQUESTED: OnceLock<String> = OnceLock::new();

pub fn set_requested(name: &str) {
    let _ = REQUESTED.set(name.to_string());
}

pub fn requested() -> Option<&'static str> {
    REQUESTED.get().map(String::as_str)
}

/// 跑实验，跑完退出。没有请求就返回 `false`（走正常界面）。
pub fn run(app: &gtk::Application) -> bool {
    let Some(name) = requested() else {
        return false;
    };
    let name = name.to_string();
    let app = app.clone();
    // 没有任何窗口时 GtkApplication 会立刻退出，先把应用 hold 住，
    // 等实验跑完再 release（否则连 350ms 的定时器都等不到）。
    let hold = gio::prelude::ApplicationExtManual::hold(&app);

    // 窗口类实验要等控件真的分配了尺寸、拿到 renderer
    glib::timeout_add_local_once(Duration::from_millis(350), move || {
        let report = match name.split_once(':') {
            Some((kind, arg)) => match kind {
                "decode-diff" => decode_diff(arg),
                other => Err(format!("未知实验：{other}")),
            },
            None => match name.as_str() {
                "premul" => premul(),
                "bounds" => bounds(&app),
                "pan" => pan(),
                "selfcheck" => selfcheck(&app),
                "canvas-perf" => canvas_perf(&app),
                "cairo-filter" => cairo_filter(&app),
                "frame-render" => frame_render(&app),
                "marks-render" => marks_render(&app),
                "redact-export" => redact_export(&app),
                other => Err(format!(
                    "未知实验：{other}（selfcheck/canvas-perf/cairo-filter/frame-render/bounds/pan/premul/decode-diff:<file>）"
                )),
            },
        };
        match report {
            Ok(text) => println!("{text}"),
            Err(err) => {
                eprintln!("{err}");
                eprintln!("（bounds/pan 需要真实显示：DISPLAY 或 WAYLAND_DISPLAY）");
            }
        }
        drop(hold);
        app.quit();
    });
    true
}

/// ① bounds 是不是栅格化区域：同一份绘制，只改 `append_cairo` 的 bounds。
fn bounds(app: &gtk::Application) -> Result<String, String> {
    let area = gtk::DrawingArea::new();
    area.set_content_width(800);
    area.set_content_height(600);
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("mojia-viewer experiment: bounds")
        .default_width(800)
        .default_height(600)
        .child(&area)
        .build();
    window.present();
    // 让窗口真的上屏（拿 renderer 需要 native）
    while gtk::glib::MainContext::default().iteration(false) {}

    let renderer = area
        .native()
        .and_then(|native| native.renderer())
        .ok_or("拿不到 GskRenderer（窗口没上屏？）")?;

    let mut out = String::from(
        "① append_cairo 的 bounds 与栅格化区域\n\
         \x20 同一份绘制（40000×30000 的矩形 + 2000 段折线），只改 bounds：\n\
         \x20 bounds(px)      首帧(ms)   纹理尺寸       RSS 增量(MB)\n",
    );
    for (label, bounds) in [
        ("视口 800×600", (800.0, 600.0)),
        ("2000×1500", (2000.0, 1500.0)),
        ("4000×3000", (4000.0, 3000.0)),
    ] {
        let viewport = gtk::graphene::Rect::new(0.0, 0.0, bounds.0, bounds.1);
        let rss_before = rss_kb();
        let started = Instant::now();
        let snapshot = gtk::Snapshot::new();
        {
            let cr = snapshot.append_cairo(&viewport);
            cr.set_source_rgb(0.2, 0.3, 0.4);
            let _ = cr.paint();
            // 一个"很大"的绘制范围：如果 bounds 不做限制，这里会被完整栅格化
            cr.scale(0.05, 0.05);
            cr.set_source_rgb(0.8, 0.4, 0.1);
            cr.rectangle(0.0, 0.0, 40_000.0, 30_000.0);
            let _ = cr.fill();
            for i in 0..2000 {
                let x = f64::from(i) * 20.0;
                cr.move_to(x, 0.0);
                cr.line_to(x, 30_000.0);
            }
            cr.set_line_width(4.0);
            let _ = cr.stroke();
        }
        let node = snapshot.to_node().ok_or("快照为空")?;
        let texture = renderer.render_texture(&node, Some(&viewport));
        let elapsed = started.elapsed();
        let rss_after = rss_kb();
        out.push_str(&format!(
            "  {label:<14} {:>8.1}   {}×{}   {:>7.1}\n",
            elapsed.as_secs_f64() * 1000.0,
            texture.width(),
            texture.height(),
            (rss_after.saturating_sub(rss_before)) as f64 / 1024.0
        ));
    }
    out.push_str(
        "  判读：耗时与 RSS 应该随 bounds 线性增长 —— bounds 就是栅格化面积。\n\
         \x20 所以画大图时 bounds 必须传可见矩形（docs/24 §7.2）。",
    );
    Ok(out)
}

/// ② 平移成本：一帧里把大图画进 800×600 的视口。
///
/// 关键是**源图尺寸**：cairo 每帧做 5× 缩小采样非常贵，按 LOD 换成"接近 1:1"的源
/// 就便宜一个量级 —— 这就是 V1 必须有 LOD 金字塔的实测理由（docs/24 §7.3）。
fn pan() -> Result<String, String> {
    const VIEW_W: i32 = 800;
    const VIEW_H: i32 = 600;
    let mut out = String::from(
        "② 平移一帧的 CPU 成本（800×600 视口，cairo 缩小采样，60 帧）\n\
         \x20 源尺寸        滤镜     平均(ms)   p99(ms)\n",
    );
    for (label, (sw, sh), filter) in [
        ("4096×3072", (4096u32, 3072u32), gtk::cairo::Filter::Good),
        ("4096×3072", (4096, 3072), gtk::cairo::Filter::Nearest),
        ("1024×768（LOD 1/4）", (1024, 768), gtk::cairo::Filter::Good),
        ("800×600（LOD 1/5）", (800, 600), gtk::cairo::Filter::Good),
    ] {
        let raster = gradient_raster(sw, sh);
        let image = level_surface(&raster)?;
        let target = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, VIEW_W, VIEW_H)
            .map_err(|e| e.to_string())?;
        let mut times = Vec::with_capacity(60);
        for frame in 0..60 {
            let started = Instant::now();
            {
                let cr = gtk::cairo::Context::new(&target).map_err(|e| e.to_string())?;
                cr.set_source_rgb(0.08, 0.08, 0.09);
                let _ = cr.paint();
                let dx = -f64::from(frame * 7 % 400);
                cr.translate(dx, 0.0);
                cr.scale(
                    f64::from(VIEW_W) / f64::from(sw),
                    f64::from(VIEW_W) / f64::from(sw),
                );
                let pattern = gtk::cairo::SurfacePattern::create(&image);
                pattern.set_filter(filter);
                let _ = cr.set_source(&pattern);
                cr.rectangle(0.0, 0.0, f64::from(sw), f64::from(sh));
                let _ = cr.fill();
            }
            times.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let avg = times.iter().sum::<f64>() / times.len() as f64;
        let p99 = times[(times.len() as f64 * 0.99) as usize - 1];
        let filter_name = if filter == gtk::cairo::Filter::Nearest {
            "Nearest"
        } else {
            "Good"
        };
        out.push_str(&format!(
            "  {label:<20} {filter_name:<8} {avg:>8.2} {p99:>9.2}\n"
        ));
    }
    out.push_str(
        "  判读：5× 缩小的每帧成本远超 8 ms 预算，而换成接近 1:1 的 LOD 就掉到 1–2 ms。\n",
    );
    out.push_str(
        "  结论：V1 的 LOD 不是优化项而是**必需项**；平移时再叠\"缓存整帧 texture + GskTransform\"\n"
    );
    out.push_str("  就能把平移做到接近零成本（docs/24 §7.2 优化项）。");
    Ok(out)
}

/// ④ 预乘/字节序往返保真。
///
/// 实测结论（见运行输出）：`Texture::download()` 给出的是 **GDK_MEMORY_DEFAULT
/// （ARGB32 预乘）**，与 cairo 的 `ARgb32` 完全同构；`TextureDownloader::download_bytes()`
/// 给的才是纹理自己的格式（这里 `R8g8b8a8` = 非预乘 RGBA）。前者可以零转换搬运。
fn premul() -> Result<String, String> {
    let pixels = vec![
        0x11, 0x22, 0x33, 0xff, // 不透明
        0xff, 0x80, 0x00, 0x80, // 半透明
        0x10, 0x20, 0x30, 0x08, // 几乎透明
        0xaa, 0xbb, 0xcc, 0x00, // 全透明
    ];
    let raster = Raster::new(4, 1, pixels.clone()).map_err(|e| e.to_string())?;
    let want = premultiplied_bgra(&raster);

    // cairo：读回来的是预乘 BGRA
    let cairo_bytes = {
        let level = artwork::Level::from_raster(&raster);
        level.bgra[0..16].to_vec()
    };
    // Texture::download → ARGB32 预乘（GDK_MEMORY_DEFAULT）
    let download_bytes = {
        let texture = surface::to_texture(&raster).ok_or("建 texture 失败")?;
        let mut buf = vec![0u8; 16];
        texture.download(&mut buf, 16);
        buf
    };
    // TextureDownloader 默认也是 GDK_MEMORY_DEFAULT（ARGB32 预乘）
    let default_bytes = {
        let texture = surface::to_texture(&raster).ok_or("建 texture 失败")?;
        let (bytes, _stride) = gtk::gdk::TextureDownloader::new(&texture).download_bytes();
        bytes.as_ref()[0..16.min(bytes.len())].to_vec()
    };
    // 显式要 R8g8b8a8 才拿回非预乘 RGBA（再编码 PNG 时需要这个）
    let raw_bytes = {
        let texture = surface::to_texture(&raster).ok_or("建 texture 失败")?;
        let mut downloader = gtk::gdk::TextureDownloader::new(&texture);
        downloader.set_format(gtk::gdk::MemoryFormat::R8g8b8a8);
        let (bytes, _stride) = downloader.download_bytes();
        bytes.as_ref()[0..16.min(bytes.len())].to_vec()
    };

    let cairo_ok = cairo_bytes == want;
    let download_ok = download_bytes == want;
    let default_ok = default_bytes == want;
    let raw_ok = raw_bytes == pixels;
    let mut out = String::from("④ 预乘 / 字节序往返（4 个典型像素）\n");
    out.push_str(&format!(
        "  cairo ARgb32            : {} 期望 {:?}\n",
        mark(cairo_ok),
        want
    ));
    out.push_str(&format!(
        "                          实际 {:?}\n",
        cairo_bytes
    ));
    out.push_str(&format!(
        "  Texture::download       : {} 期望与 cairo 相同（ARGB32 预乘）\n                          实际 {:?}\n",
        mark(download_ok),
        download_bytes
    ));
    out.push_str(&format!(
        "  download_bytes（默认）   : {} 同样是 ARGB32 预乘\n                          实际 {:?}\n",
        mark(default_ok),
        default_bytes
    ));
    out.push_str(&format!(
        "  download_bytes(R8g8b8a8) : {} 显式要格式才给非预乘 RGBA\n                          实际 {:?}\n",
        mark(raw_ok),
        raw_bytes
    ));
    out.push_str("  判读：cairo 与 GdkTexture 的默认下载格式完全一致，可以零转换搬运；\n");
    out.push_str("  只有在需要非预乘 RGBA（再编码 PNG 之类）时才要反向预除。");
    Ok(out)
}

fn mark(ok: bool) -> &'static str {
    if ok {
        "✓"
    } else {
        "✗"
    }
}

/// ③ 两条解码路径的像素差（V5 接 gdk-pixbuf 兜底前的基线）。
fn decode_diff(path: &str) -> Result<String, String> {
    let path = std::path::Path::new(path);
    let started = Instant::now();
    let ours = decode::load(path).map_err(|e| e.to_string())?;
    let mine_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let theirs = gtk::gdk_pixbuf::Pixbuf::from_file(path).map_err(|e| e.to_string())?;
    let theirs_ms = started.elapsed().as_secs_f64() * 1000.0;

    let (ow, oh) = (ours.raster.width as i32, ours.raster.height as i32);
    let (tw, th) = (theirs.width(), theirs.height());
    let mut out = format!(
        "③ image vs gdk-pixbuf（{}）\n\
         \x20 尺寸：image {}×{} / gdk-pixbuf {}×{}（gdk-pixbuf 不读 EXIF 朝向）\n",
        path.display(),
        ow,
        oh,
        tw,
        th
    );
    out.push_str(&format!(
        "  解码耗时：image {mine_ms:.1} ms / gdk-pixbuf {theirs_ms:.1} ms\n"
    ));
    if (ow, oh) != (tw, th) {
        out.push_str("  尺寸不同（多半是 EXIF 朝向或解码器裁剪差异）——不比较像素。\n");
        return Ok(out);
    }
    let theirs_rgba = theirs.read_pixel_bytes();
    let theirs_rgba = theirs_rgba.as_ref();
    let theirs_channels = theirs.n_channels() as usize;
    let (mut max_diff, mut sum, mut count) = (0i32, 0i64, 0i64);
    // 抽样：每 7 个像素取一个，够看出量级，又不会让实验跑几分钟
    let total = (ow * oh) as usize;
    for index in (0..total).step_by(7) {
        let a = &ours.raster.pixels[index * 4..index * 4 + 4];
        let base = index * theirs_channels;
        let b = &theirs_rgba[base..(base + theirs_channels).min(theirs_rgba.len())];
        for channel in 0..3 {
            // gdk-pixbuf 可能是 RGB 或 RGBA
            let diff = (i32::from(a[channel]) - i32::from(b[channel])).abs();
            max_diff = max_diff.max(diff);
            sum += i64::from(diff);
            count += 1;
        }
    }
    let avg = if count > 0 {
        sum as f64 / count as f64
    } else {
        0.0
    };
    out.push_str(&format!(
        "  抽样 {} 个通道：最大差 {max_diff}，平均差 {avg:.3}（0..255）\n\
         \x20 判读：≤ 2 属于不同重采样/色度上采样的正常差异；\n\
         \x20 明显偏大就要在归一化出口里统一（docs/24 §14 R3）。",
        count
    ));
    Ok(out)
}

/// 端到端自检：建窗口 → 打开一张 → 翻页 → 检查标题/页码/按钮 → dump 画布。
///
/// 为什么需要它：按键注入要跟窗口管理器打架（本项目在 mutter 下试过 XTest，
/// 焦点抢不过浏览器），而"翻页 → 解码 → 绘制"这条链上的 bug **不会**在单元测试里
/// 暴露 —— V0 就真踩过一个：`Rc<Window>` 在 `connect_open` 返回时被释放，
/// 于是解码结果回到主循环时 `weak.upgrade()` 全是 `None`，窗口在、图永远不出现。
/// 这个自检把"画布上到底有没有像素"也一并断言，正是为了逮住那类问题。
fn selfcheck(app: &gtk::Application) -> Result<String, String> {
    let dir = std::env::temp_dir().join(format!("mojia-viewer-selfcheck-{}", std::process::id()));
    let result = selfcheck_inner(app, &dir);
    std::fs::remove_dir_all(&dir).ok();
    result
}

fn selfcheck_inner(app: &gtk::Application, dir: &std::path::Path) -> Result<String, String> {
    use crate::window::Window;

    // 三张自动生成的样品：尺寸不同、自然序要能排对、最后一张顺便走 JPEG 编码
    let names = ["a-1.png", "a-2.png", "a-10.png"];
    std::fs::create_dir_all(dir).map_err(|err| format!("建临时目录失败：{err}"))?;
    let mut samples = Vec::new();
    for (index, name) in names.iter().enumerate() {
        // 第一张故意比视口大：这样才会生成 LOD 多级（小图不该有降采样级）
        let (width, height) = [(3000, 2000), (800, 600), (640, 480)][index];
        let format = if index == 2 {
            save::ExportFormat::Jpeg
        } else {
            save::ExportFormat::Png
        };
        let plan = save::Plan {
            target: dir.join(name),
            format,
            quality: 92,
        };
        save::save(&gradient_raster(width, height), &plan)
            .map_err(|err| format!("造样品 {name} 失败：{err}"))?;
        samples.push(plan.target);
    }

    let window = Window::new(app);
    window.present();
    window.open(&samples[0]);

    let out = Rc::new(RefCell::new(String::from(
        "端到端自检（翻页 / 解码 / 绘制）\n",
    )));
    let fails = Rc::new(Cell::new(0usize));
    let step = Rc::new(Cell::new(0u32));
    // 定时器源一旦返回 Break 就被 GLib 摘掉了，之后再 remove() 会 panic —— 用标志区分
    let finished = Rc::new(Cell::new(false));
    let timed_out = Rc::new(Cell::new(false));
    let main_loop = glib::MainLoop::new(None, false);

    {
        let window = Rc::clone(&window);
        let out = Rc::clone(&out);
        let fails = Rc::clone(&fails);
        let tick_step = Rc::clone(&step);
        let samples = samples.clone();
        let tick_finished = Rc::clone(&finished);
        let tick_timed_out = Rc::clone(&timed_out);
        let ml = main_loop.clone();
        let next_nav = glib::timeout_add_local(Duration::from_millis(400), move || {
            let index = tick_step.get() + 1;
            // 这些步骤要断言"图已经上屏了"：没就绪就等下一拍（不推进 step）
            // 这些步骤要断言"图已经上屏了"：没就绪就等下一拍（不推进 step）。
            // 注意别把错误路径那一步（10）也门掉 —— 它本来就没有图。
            const NEEDS_IMAGE: [u32; 7] = [1, 3, 4, 6, 7, 8, 9];
            if NEEDS_IMAGE.contains(&index) && window.canvas().image_size().is_none() {
                return glib::ControlFlow::Continue;
            }
            tick_step.set(index);
            match index {
                1 => {
                    let want = &samples[0];
                    record(
                        &out,
                        &fails,
                        "第一张：标题",
                        &name_of(want),
                        &window.title_text(),
                    );
                    record(&out, &fails, "第一张：页码", "1 / 3", &window.nav_text());
                    record(
                        &out,
                        &fails,
                        "第一张：状态栏（尺寸 · 格式）",
                        "3000×2000 · PNG",
                        &first_two_fields(&window.status_text()),
                    );
                    record(
                        &out,
                        &fails,
                        "第一张：「上一张」应禁用",
                        "false",
                        &window.nav_buttons().0.to_string(),
                    );
                    dump_canvas(&out, &fails, &window, "1");
                }
                2 => window.step(1),
                3 => {
                    record(
                        &out,
                        &fails,
                        "第二张：标题",
                        &name_of(&samples[1]),
                        &window.title_text(),
                    );
                    record(&out, &fails, "第二张：页码", "2 / 3", &window.nav_text());
                    dump_canvas(&out, &fails, &window, "2");
                    // 自然序的关键断言：a-10 必须排在 a-2 **之后**
                    window.step(1);
                }
                4 => {
                    record(
                        &out,
                        &fails,
                        "第三张：自然序（a-10）",
                        &name_of(&samples[2]),
                        &window.title_text(),
                    );
                    record(&out, &fails, "第三张：页码", "3 / 3", &window.nav_text());
                    record(
                        &out,
                        &fails,
                        "第三张：「下一张」应禁用",
                        "false",
                        &window.nav_buttons().1.to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "第三张：状态栏报出 JPEG",
                        "JPEG",
                        &second_field(&window.status_text()),
                    );
                    dump_canvas(&out, &fails, &window, "3");
                    window.step(1); // 到头了，应该停住
                }
                5 => {
                    record(
                        &out,
                        &fails,
                        "最后一张之后翻页要停住",
                        "3 / 3",
                        &window.nav_text(),
                    );
                    window.step(-2);
                }
                6 => {
                    record(&out, &fails, "往回翻两张", "1 / 3", &window.nav_text());
                    // ---- V1：缩放档位与状态栏文案 ----
                    window.canvas().set_zoom(Zoom::Actual);
                    record(
                        &out,
                        &fails,
                        "1 = 100%",
                        "true",
                        &window.status_text().ends_with("100%").to_string(),
                    );
                    window.canvas().set_zoom(Zoom::Fit);
                    record(
                        &out,
                        &fails,
                        "2 = 适应窗口",
                        "true",
                        &window.status_text().ends_with("适应窗口").to_string(),
                    );
                    window.canvas().zoom_step(ZOOM_STEP);
                    record(
                        &out,
                        &fails,
                        "嵌进一档后状态栏报百分比",
                        "true",
                        &window.status_text().contains('%').to_string(),
                    );
                }
                7 => {
                    // ---- V1：LOD 选级（100% 必须用原分辨率，适应窗口必须用降采样级）----
                    let canvas = window.canvas();
                    let target =
                        gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 1100, 700)
                            .expect("建测量 surface");
                    canvas.set_zoom(Zoom::Actual);
                    let (_, full_index, levels) = canvas.bench_frame(&target, 1.0);
                    record(
                        &out,
                        &fails,
                        "100% 时选原分辨率（LOD 0）",
                        "0",
                        &full_index.to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "LOD 级数 > 1（有降采样级可用）",
                        "true",
                        &(levels > 1).to_string(),
                    );
                    canvas.set_zoom(Zoom::Fit);
                    // 头一帧含"首次触碰这块像素"的页错误，量稳态要看第二帧
                    let (_, fit_index, _) = canvas.bench_frame(&target, 1.0);
                    canvas.bench_frame(&target, 1.0);
                    let (frame_ms, _) = canvas.last_frame();
                    record(
                        &out,
                        &fails,
                        &format!("一帧的绘制耗时在预算内（实测 {frame_ms:.2} ms < 8）"),
                        "true",
                        &(frame_ms < 8.0).to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "适应窗口时选降采样级（> 0）",
                        "true",
                        &(fit_index > 0).to_string(),
                    );
                    // ---- V1：胶片条 ----
                    record(
                        &out,
                        &fails,
                        "胶片条可见",
                        "true",
                        &window.filmstrip_visible().to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "胶片条项数",
                        "3",
                        &window.filmstrip_len().to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "胶片条高亮当前项",
                        "0",
                        &window.filmstrip_current().to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "胶片条缩略图已经画上去",
                        "true",
                        &window.filmstrip_has_thumb(0).to_string(),
                    );
                    // ---- V1：相邻预载已经备好 ----
                    record(
                        &out,
                        &fails,
                        "相邻图预载已就绪",
                        "true",
                        &window.has_peek().to_string(),
                    );
                    window.step(1);
                }
                8 => {
                    record(
                        &out,
                        &fails,
                        "预载命中后仍然换了图",
                        &name_of(&samples[1]),
                        &window.title_text(),
                    );
                    record(
                        &out,
                        &fails,
                        "胶片条高亮跟着换",
                        "1",
                        &window.filmstrip_current().to_string(),
                    );
                    // ---- V2：几何（旋转 / 翻转 / 裁切 / 撤销 / 重做）----
                    // a-2 是 800×600，转 90° 之后应该是 600×800
                    use mojia_image_core::{Edit, RectI};
                    window.apply_edit(Edit::RotateCw);
                    record(
                        &out,
                        &fails,
                        "顺时针旋转后成片尺寸",
                        "(600, 800)",
                        &size_text(window.document_size()),
                    );
                    record(
                        &out,
                        &fails,
                        "画布按成片尺寸做视图数学",
                        "(600, 800)",
                        &size_text(window.canvas().image_size()),
                    );
                    record(
                        &out,
                        &fails,
                        "base 像素尺寸不受几何影响",
                        "(800, 600)",
                        &size_text(window.canvas().base_size()),
                    );
                    record(
                        &out,
                        &fails,
                        "状态栏跟着报新尺寸",
                        "true",
                        &window.status_text().contains("600×800").to_string(),
                    );
                    dump_canvas(&out, &fails, &window, "3-旋转后");
                    window.apply_edit(Edit::FlipH);
                    record(
                        &out,
                        &fails,
                        "水平翻转不改变尺寸",
                        "(600, 800)",
                        &size_text(window.document_size()),
                    );
                    window.toggle_crop();
                    window
                        .canvas()
                        .set_crop_selection(RectI::new(50, 60, 300, 400));
                    record(
                        &out,
                        &fails,
                        "裁切模式里状态栏变成操作提示",
                        "true",
                        &window.status_text().contains("Enter").to_string(),
                    );
                    window.commit_crop();
                    dump_canvas(&out, &fails, &window, "4-裁切后");
                }
                9 => {
                    record(
                        &out,
                        &fails,
                        "裁切后成片尺寸",
                        "(300, 400)",
                        &size_text(window.document_size()),
                    );
                    record(
                        &out,
                        &fails,
                        "状态栏标出已裁切",
                        "true",
                        &window.status_text().contains("已裁切").to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "三步编辑都进了撤销栈",
                        "(3, 0)",
                        &format!("{:?}", window.undo_depth()),
                    );
                    window.undo();
                    window.undo();
                    window.undo();
                    record(
                        &out,
                        &fails,
                        "撤销三次回到原尺寸",
                        "(800, 600)",
                        &size_text(window.document_size()),
                    );
                    record(
                        &out,
                        &fails,
                        "撤销到底之后没有改动",
                        "false",
                        &window.is_modified().to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "撤销栈翻转成可重做",
                        "(0, 3)",
                        &format!("{:?}", window.undo_depth()),
                    );
                    window.redo();
                    record(
                        &out,
                        &fails,
                        "重做一步",
                        "(600, 800)",
                        &size_text(window.document_size()),
                    );
                    // ---- V3：标注（新增 / 改样式 / 删除 / 随几何重映射）----
                    use mojia_image_core::{Color, MarkBody, Point};
                    window.toggle_annotate();
                    record(
                        &out,
                        &fails,
                        "进入标注模式（工具条出现）",
                        "true,true",
                        &format!("{},{}", window.is_annotating(), window.markbar_visible()),
                    );
                    window.canvas().set_tool(crate::canvas::Tool::Badge);
                    window.canvas().set_style(crate::canvas::MarkStyle {
                        color: Color::rgb(0xe5, 0x39, 0x35),
                        width: 4.0,
                    });
                    window
                        .canvas()
                        .add_text_at(Point::new(40.0, 40.0), "1".into());
                    window.canvas().add_mark(MarkBody::Line {
                        from: Point::new(20.0, 120.0),
                        to: Point::new(200.0, 200.0),
                        width: 4.0,
                        color: Color::rgb(0x3b, 0x8e, 0xf5),
                        arrow: true,
                    });
                    let box_id = window
                        .canvas()
                        .add_mark(MarkBody::Box {
                            rect: mojia_image_core::RectF::new(60.0, 60.0, 120.0, 90.0),
                            width: 4.0,
                            color: Color::rgb(0x30, 0xc0, 0x5a),
                            ellipse: false,
                            fill: None,
                        })
                        .expect("加矩形标注");
                    record(
                        &out,
                        &fails,
                        "三个标注都加上了",
                        "3",
                        &window.mark_count().to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "新加的标注自动选中",
                        "true",
                        &(window.selected_mark().map(|mark| mark.id) == Some(box_id)).to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "状态栏报出标注数量",
                        "true",
                        &window.status_text().contains("标注 3").to_string(),
                    );
                    window
                        .canvas()
                        .restyle_selected(Some(Color::rgb(0x9b, 0x51, 0xe0)), Some(8.0));
                    record(
                        &out,
                        &fails,
                        "改色/改粗细作用在选中项上",
                        "true",
                        &window
                            .selected_mark()
                            .map(|mark| {
                                mark.color() == Color::rgb(0x9b, 0x51, 0xe0)
                                    && (mark.width() - 8.0).abs() < 0.01
                            })
                            .unwrap_or(false)
                            .to_string(),
                    );
                    window.canvas().delete_selected();
                    record(
                        &out,
                        &fails,
                        "删除选中标注",
                        "2",
                        &window.mark_count().to_string(),
                    );
                    window.undo();
                    record(
                        &out,
                        &fails,
                        "撤销把标注加回来",
                        "3",
                        &window.mark_count().to_string(),
                    );
                    // 删除会清掉选中；撤销把标注加回来但不恢复选中，这里手动选回它
                    window.canvas().select(Some(box_id));
                    let before = window.selected_mark().map(|mark| mark.bbox().x);
                    window.apply_edit(mojia_image_core::Edit::RotateCw);
                    let after = window.selected_mark().map(|mark| mark.bbox().x);
                    record(
                        &out,
                        &fails,
                        "旋转后标注还在且位置变了",
                        "true",
                        &(window.mark_count() == 3
                            && before.is_some()
                            && after.is_some()
                            && before != after)
                            .to_string(),
                    );
                    dump_canvas(&out, &fails, &window, "5-标注后");
                    window.toggle_crop();
                    window
                        .canvas()
                        .set_crop_selection(mojia_image_core::RectI::new(0, 0, 120, 120));
                    window.commit_crop();
                    record(
                        &out,
                        &fails,
                        "裁切后框外的标注被丢掉",
                        "true",
                        &(window.mark_count() < 3).to_string(),
                    );
                    window.toggle_annotate();
                    record(
                        &out,
                        &fails,
                        "退出标注模式（工具条收起）",
                        "false,false",
                        &format!("{},{}", window.is_annotating(), window.markbar_visible()),
                    );

                    // ---- V4：荧光笔 / 遮挡 / 另存副本 / 剪贴板 ----
                    window.canvas().add_mark(MarkBody::Highlight {
                        points: vec![Point::new(10.0, 10.0), Point::new(80.0, 40.0)],
                        width: 6.0,
                        color: Color::rgb(0xf7, 0xd0, 0x3d),
                    });
                    window.canvas().add_mark(MarkBody::Redact {
                        rect: mojia_image_core::RectF::new(20.0, 20.0, 60.0, 40.0),
                        style: mojia_image_core::RedactStyle::Mosaic { block: 8 },
                    });
                    record(
                        &out,
                        &fails,
                        "荧光笔与遮挡都加上了",
                        "true",
                        &(window.mark_count() >= 2).to_string(),
                    );
                    dump_canvas(&out, &fails, &window, "6-遮挡后");

                    // 另存副本：不覆盖原图，冲突自动加序号
                    let first = window.save_copy_path();
                    let second = window.save_copy_path();
                    let first_name = first.as_deref().map(name_of).unwrap_or_default();
                    let second_name = second.as_deref().map(name_of).unwrap_or_default();
                    record(
                        &out,
                        &fails,
                        "另存副本文件名带「-标注」",
                        "true",
                        &first_name.contains("-标注").to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "第一次另存的文件真的落盘",
                        "true",
                        &first
                            .as_ref()
                            .map(|p| p.exists())
                            .unwrap_or(false)
                            .to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "再存一次自动加序号（不覆盖）",
                        "true",
                        &(second_name.contains("-标注-2")
                            && second.as_ref().map(|p| p.exists()).unwrap_or(false))
                        .to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "原图没有被改名/覆盖",
                        "true",
                        &samples[1].exists().to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "复制到剪贴板",
                        "true",
                        &window.copy_for_test().to_string(),
                    );

                    // 屏幕与导出对账（1:1，逐像素）：WYSIWYG 的最后一道闸
                    window.canvas().select(None);
                    let Some(exported) = window.export_raster() else {
                        record(&out, &fails, "导出可渲染", "true", "false");
                        window.open(std::path::Path::new("/nonexistent/mojia-viewer.png"));
                        return glib::ControlFlow::Continue;
                    };
                    window.canvas().set_zoom(Zoom::Actual);
                    let mut target = gtk::cairo::ImageSurface::create(
                        gtk::cairo::Format::ARgb32,
                        exported.width as i32,
                        exported.height as i32,
                    )
                    .expect("建对账 surface");
                    window.canvas().bench_frame(&target, 1.0);
                    let stride = target.stride() as usize;
                    let mut diffs = 0usize;
                    {
                        let data = target.data().expect("读 surface");
                        // 去掉 1px 边框（画布会画描边），比内部
                        for y in 1..exported.height.saturating_sub(1) as usize {
                            for x in 1..exported.width.saturating_sub(1) as usize {
                                let i = y * stride + x * 4;
                                let got = [data[i + 2], data[i + 1], data[i], data[i + 3]];
                                let want = exported.pixel(x as u32, y as u32).unwrap_or([0; 4]);
                                if got != want {
                                    diffs += 1;
                                }
                            }
                        }
                    }
                    record(
                        &out,
                        &fails,
                        &format!(
                            "屏幕 == 导出（1:1 逐像素，{}×{}，差异 {diffs}）",
                            exported.width, exported.height
                        ),
                        "0",
                        &diffs.to_string(),
                    );
                    window.open(std::path::Path::new("/nonexistent/mojia-viewer.png"));
                }
                10 => {
                    record(
                        &out,
                        &fails,
                        "打不开的路径要给可读错误",
                        "true",
                        &window.status_text().contains("打不开").to_string(),
                    );
                    record(
                        &out,
                        &fails,
                        "打不开时没有可翻的邻居（两个按钮都禁用）",
                        "false,false",
                        &format!("{},{}", window.nav_buttons().0, window.nav_buttons().1),
                    );
                    let failures = fails.get();
                    out.borrow_mut().push_str(if failures == 0 {
                        "结果：全部通过\n"
                    } else {
                        "结果：有失败\n"
                    });
                    tick_finished.set(true);
                    ml.quit();
                    return glib::ControlFlow::Break;
                }
                _ => return glib::ControlFlow::Break,
            }
            glib::ControlFlow::Continue
        });
        // 兜底：万一某一步永远等不到解码结果，别把会话卡死
        let step_for_bail = Rc::clone(&step);
        let bail_loop = main_loop.clone();
        let bail_timed_out = tick_timed_out;
        let bail = glib::timeout_add_seconds_local(15, move || {
            eprintln!("自检超时（第 {} 步）", step_for_bail.get());
            bail_timed_out.set(true);
            bail_loop.quit();
            glib::ControlFlow::Break
        });
        main_loop.run();
        if !timed_out.get() {
            bail.remove();
        }
        if !finished.get() {
            next_nav.remove();
        }
    }

    let failures = fails.get();
    let text = out.borrow().clone();
    if failures == 0 {
        Ok(text)
    } else {
        Err(text)
    }
}

fn record(out: &RefCell<String>, fails: &Cell<usize>, name: &str, want: &str, got: &str) {
    let pass = want == got;
    if !pass {
        fails.set(fails.get() + 1);
    }
    out.borrow_mut().push_str(&format!(
        "  [{}] {name}：期望 {want:?}，实际 {got:?}\n",
        if pass { "✓" } else { "✗" }
    ));
}

/// dump 画布，并断言"画布上真的有像素"（纯背景 = 图没画出来）。
fn dump_canvas(
    out: &RefCell<String>,
    fails: &Cell<usize>,
    window: &crate::window::Window,
    tag: &str,
) {
    let path = std::env::temp_dir().join(format!("mojia-viewer-selfcheck-{tag}.ppm"));
    match window.dump_canvas(&path) {
        Ok(()) => {
            // PPM 头是 "P6\n<w> <h>\n255\n"，之后每像素 3 字节
            let data = std::fs::read(&path).unwrap_or_default();
            let header_end = data
                .iter()
                .enumerate()
                .filter(|(_, b)| **b == b'\n')
                .nth(2)
                .map(|(i, _)| i + 1)
                .unwrap_or(data.len());
            let body = &data[header_end..];
            let total = body.len() / 3;
            let painted = body
                .chunks_exact(3)
                .filter(|px| u32::from(px[0]) + u32::from(px[1]) + u32::from(px[2]) > 150)
                .count();
            let ratio = if total > 0 {
                painted as f64 / total as f64
            } else {
                0.0
            };
            record(
                out,
                fails,
                &format!("画布 {tag} 上真的有图"),
                "true",
                &(ratio > 0.02).to_string(),
            );
            out.borrow_mut().push_str(&format!(
                "  · dump → {}（非背景像素 {:.1}%）\n",
                path.display(),
                ratio * 100.0
            ));
        }
        Err(err) => {
            fails.set(fails.get() + 1);
            out.borrow_mut()
                .push_str(&format!("  [✗] 画布 dump 失败：{err}\n"));
        }
    }
}

/// 尺寸的显示形式（`None` 就是"没有图"）。
fn size_text(size: Option<(u32, u32)>) -> String {
    match size {
        Some((w, h)) => format!("({w}, {h})"),
        None => "None".to_string(),
    }
}

fn name_of(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn first_two_fields(text: &str) -> String {
    text.split(" · ").take(2).collect::<Vec<_>>().join(" · ")
}

fn second_field(text: &str) -> String {
    text.split(" · ").nth(1).unwrap_or("").to_string()
}

/// 实验用：把一张 `Raster` 变成一级 cairo surface（走生产代码的同一条转换）。
fn level_surface(raster: &Raster) -> Result<gtk::cairo::ImageSurface, String> {
    artwork::Level::from_raster(raster)
        .into_surface()
        .ok_or_else(|| "建 surface 失败".to_string())
}

/// V2 的验收实验：**画布画出来的像素**必须与 `Frame::materialize` 逐像素一致。
///
/// 为什么这条最重要：旋转/裁切走两条完全不同的路 ——
/// 屏幕上是"把 D4 + 裁切当仿射变换交给 cairo"（零像素搬运），
/// 导出时是"真的把像素搬一遍"（`materialize`，V4 要用）。
/// 两条路必须等价，否则"屏幕上裁的框"和"导出的图"会对不上（这正是 §14 R4 的风险）。
fn frame_render(app: &gtk::Application) -> Result<String, String> {
    use crate::window::Window;
    use mojia_image_core::frame::{Frame, RectI};
    use mojia_image_core::view::Zoom;
    use mojia_image_core::{Document, Raster};

    let window = Window::new(app);
    window.present();

    // 样品：R = x、G = y、B = 棋盘 —— 朝向/裁切错了会立刻在像素上暴露
    let (w, h) = (64u32, 48u32);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            pixels.push((x * 4) as u8);
            pixels.push((y * 5) as u8);
            pixels.push(if (x / 8 + y / 8) % 2 == 0 { 0x30 } else { 0xd0 });
            pixels.push(0xff);
        }
    }
    let base = Raster::new(w, h, pixels).map_err(|e| e.to_string())?;
    let media = mojia_image_core::decode::Media {
        path: std::path::PathBuf::from("/tmp/mojia-frame-render.png"),
        file_size: 0,
        format: mojia_image_core::Format::Png,
        stored: Some((w, h)),
        orientation: mojia_image_core::D4::IDENTITY,
    };
    let artwork = artwork::prepare(media.clone(), base.clone(), 512);
    let painted = artwork::Painted::new(artwork).ok_or("包装 surface 失败")?;
    let canvas = window.canvas();
    canvas.open_painted(std::rc::Rc::new(painted));

    let mut out = String::from("画布像素 vs Frame::materialize（逐像素，去掉 2px 边框）\n");
    let cases: Vec<(&str, Frame)> = {
        let mut doc = Document::new(media.path.clone(), media.clone());
        let mut cases: Vec<(&str, Frame)> = vec![("原样", doc.frame())];
        doc.apply(mojia_image_core::Edit::RotateCw)
            .map_err(|e| e.to_string())?;
        cases.push(("顺时针 90°", doc.frame()));
        doc = Document::new(media.path.clone(), media.clone());
        doc.apply(mojia_image_core::Edit::RotateCcw)
            .map_err(|e| e.to_string())?;
        cases.push(("逆时针 90°", doc.frame()));
        doc = Document::new(media.path.clone(), media.clone());
        doc.apply(mojia_image_core::Edit::FlipH)
            .map_err(|e| e.to_string())?;
        cases.push(("水平翻转", doc.frame()));
        doc = Document::new(media.path.clone(), media.clone());
        doc.apply(mojia_image_core::Edit::FlipV)
            .map_err(|e| e.to_string())?;
        cases.push(("垂直翻转", doc.frame()));
        doc = Document::new(media.path.clone(), media.clone());
        doc.apply(mojia_image_core::Edit::Crop(RectI::new(9, 7, 20, 14)))
            .map_err(|e| e.to_string())?;
        cases.push(("裁切", doc.frame()));
        doc.apply(mojia_image_core::Edit::RotateCw)
            .map_err(|e| e.to_string())?;
        cases.push(("裁切后旋转", doc.frame()));
        cases
    };

    let mut failures = 0;
    for (label, frame) in &cases {
        canvas.set_frame(*frame);
        canvas.set_zoom(Zoom::Actual);
        let expect = frame.materialize(&base).map_err(|e| e.to_string())?;
        let mut target = gtk::cairo::ImageSurface::create(
            gtk::cairo::Format::ARgb32,
            expect.width as i32,
            expect.height as i32,
        )
        .map_err(|e| e.to_string())?;
        canvas.bench_frame(&target, 1.0);
        let stride = target.stride() as usize;
        let data = target.data().map_err(|e| e.to_string())?;
        let mut mismatched = 0usize;
        let mut first: Option<(u32, u32, [u8; 4], [u8; 4])> = None;
        for y in 2..expect.height.saturating_sub(2) {
            for x in 2..expect.width.saturating_sub(2) {
                let i = y as usize * stride + x as usize * 4;
                // cairo 存的是预乘 BGRA；样品不透明，所以直接按 BGRA 比
                let got = [data[i + 2], data[i + 1], data[i], data[i + 3]];
                let want = expect.pixel(x, y).unwrap_or([0; 4]);
                if got != want {
                    mismatched += 1;
                    first.get_or_insert((x, y, got, want));
                }
            }
        }
        if mismatched == 0 {
            out.push_str(&format!(
                "  [✓] {label:<10} {}×{}\n",
                expect.width, expect.height
            ));
        } else {
            failures += 1;
            out.push_str(&format!(
                "  [✗] {label:<10} {}×{}：{mismatched} 个像素不一致，首个 {:?}\n",
                expect.width, expect.height, first
            ));
        }
    }
    if failures == 0 {
        Ok(out)
    } else {
        Err(out)
    }
}

/// V3 的验收实验：**画出来的像素必须落在标注自己的 bbox 里**。
///
/// 为什么这条重要：命中测试、选中框、裁切时的"框外丢弃"全靠 `bbox()`。
/// 只要绘制与 bbox 有一处不一致（箭头画得比 bbox 大、文字度量估小了），
/// 就会出现"点不中""选中框偏"这类很难查的问题。这里用黑底图 + 亮色标注，
/// 逐像素检查"非黑像素 ⊆ 某个标注的 bbox（放宽 2px）"。
fn marks_render(_app: &gtk::Application) -> Result<String, String> {
    use mojia_image_core::mark::{Color, MarkBody, Point, RectF};
    use mojia_image_core::{Document, Raster};
    use std::cell::RefCell;
    use std::rc::Rc;

    const W: u32 = 400;
    const H: u32 = 300;
    // 纯黑底图：任何非黑像素都来自标注
    let base = Raster::new(W, H, [0, 0, 0, 255].repeat(W as usize * H as usize))
        .map_err(|e| e.to_string())?;
    let media = mojia_image_core::decode::Media {
        path: std::path::PathBuf::from("/tmp/mojia-marks-render.png"),
        file_size: 0,
        format: mojia_image_core::Format::Png,
        stored: Some((W, H)),
        orientation: mojia_image_core::D4::IDENTITY,
    };
    let artwork = artwork::prepare(media.clone(), base, 512);
    let painted = artwork::Painted::new(artwork).ok_or("包装 surface 失败")?;
    let canvas = crate::canvas::Canvas::new();
    let handle: Rc<RefCell<Option<Document>>> =
        Rc::new(RefCell::new(Some(Document::new(media.path.clone(), media))));
    canvas.set_document(Rc::clone(&handle));
    canvas.open_painted(std::rc::Rc::new(painted));
    canvas.set_tool(crate::canvas::Tool::Select);
    canvas.set_style(crate::canvas::MarkStyle {
        color: Color::rgb(0xff, 0xff, 0xff),
        width: 6.0,
    });
    if canvas.style().color != Color::rgb(0xff, 0xff, 0xff) {
        return Err("样式没设进去".into());
    }

    let marks: Vec<(&str, MarkBody)> = vec![
        (
            "直线",
            MarkBody::Line {
                from: Point::new(30.0, 40.0),
                to: Point::new(180.0, 90.0),
                width: 6.0,
                color: Color::rgb(0xff, 0x40, 0x40),
                arrow: false,
            },
        ),
        (
            "箭头",
            MarkBody::Line {
                from: Point::new(200.0, 40.0),
                to: Point::new(340.0, 120.0),
                width: 6.0,
                color: Color::rgb(0x40, 0xff, 0x40),
                arrow: true,
            },
        ),
        (
            "矩形",
            MarkBody::Box {
                rect: RectF::new(40.0, 140.0, 120.0, 80.0),
                width: 6.0,
                color: Color::rgb(0x40, 0x80, 0xff),
                ellipse: false,
                fill: None,
            },
        ),
        (
            "椭圆",
            MarkBody::Box {
                rect: RectF::new(190.0, 140.0, 120.0, 80.0),
                width: 6.0,
                color: Color::rgb(0xff, 0xff, 0x40),
                ellipse: true,
                fill: None,
            },
        ),
        (
            "序号",
            MarkBody::Badge {
                at: Point::new(60.0, 250.0),
                radius: 18.0,
                text: "7".into(),
                bg: Color::rgb(0xff, 0x40, 0xff),
            },
        ),
        (
            "文字",
            MarkBody::Text {
                at: Point::new(150.0, 260.0),
                text: "标注".into(),
                size: 24.0,
                color: Color::rgb(0x40, 0xff, 0xff),
            },
        ),
        (
            "画笔",
            MarkBody::Pen {
                points: vec![
                    Point::new(300.0, 240.0),
                    Point::new(340.0, 260.0),
                    Point::new(320.0, 285.0),
                ],
                width: 6.0,
                color: Color::rgb(0xff, 0xa0, 0x40),
            },
        ),
    ];
    let mut bboxes = Vec::new();
    for (label, body) in &marks {
        canvas.add_mark(body.clone());
        bboxes.push((*label, body.clone()));
        let _ = label;
    }

    // 选中框是 UI 叠加层（故意画在 bbox 外一点），比对前先取消选中
    canvas.select(None);
    let mut target =
        gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, W as i32, H as i32)
            .map_err(|e| e.to_string())?;
    canvas.bench_frame(&target, 1.0);
    let stride = target.stride() as usize;
    let data = target.data().map_err(|e| e.to_string())?;

    // bbox 放宽 2px：抗锯齿会在边界外蹭到一两个像素
    let boxes: Vec<(&str, mojia_image_core::RectF)> = handle
        .borrow()
        .as_ref()
        .expect("文档还在")
        .marks()
        .iter()
        .map(|mark| (mark.kind().label(), mark.bbox().expand(2.0)))
        .collect();

    let mut outside = 0usize;
    let mut first: Option<(u32, u32, &str)> = None;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (W, H, 0u32, 0u32);
    let mut painted = 0usize;
    for y in 0..H {
        for x in 0..W {
            let i = y as usize * stride + x as usize * 4;
            let (b, g, r) = (data[i], data[i + 1], data[i + 2]);
            if u32::from(r) + u32::from(g) + u32::from(b) < 40 {
                continue; // 黑底
            }
            painted += 1;
            let p = mojia_image_core::Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
            if !boxes.iter().any(|(_, bbox)| bbox.contains(p)) {
                outside += 1;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
                if first.is_none() {
                    first = Some((x, y, ""));
                }
            }
        }
    }

    let mut out = String::from("标注画出来的像素 vs 它自己的 bbox（400×300 黑底，1:1）\n");
    out.push_str(&format!(
        "  画的像素 {painted} 个；落在所有 bbox 之外 {outside} 个\n"
    ));
    if outside > 0 {
        out.push_str(&format!(
            "  框外像素的范围：x {min_x}..{max_x}　y {min_y}..{max_y}\n"
        ));
    }
    // 顺手存一张 PPM，人眼可直接看
    {
        let mut ppm = format!("P6\n{W} {H}\n255\n").into_bytes();
        for y in 0..H as usize {
            for x in 0..W as usize {
                let i = y * stride + x * 4;
                ppm.extend_from_slice(&[data[i + 2], data[i + 1], data[i]]);
            }
        }
        std::fs::write("/tmp/mojia-marks-render.ppm", ppm).ok();
    }
    out.push_str("  每个标注的 bbox：\n");
    for (label, bbox) in &boxes {
        out.push_str(&format!(
            "    {label:<6} x {:>6.1} y {:>6.1} w {:>6.1} h {:>6.1}\n",
            bbox.x, bbox.y, bbox.w, bbox.h
        ));
    }
    if outside == 0 {
        out.push_str("  [✓] 所有像素都在 bbox 内（点选/选中框/裁切丢弃都是准的）");
        Ok(out)
    } else {
        Err(format!(
            "{out}  [✗] 有 {outside} 个像素在 bbox 外，首个 {first:?}"
        ))
    }
}

/// V4 的验收实验：**遮挡在导出里真的把信息毁掉了**。
///
/// 判据（`docs/24` §13 V4）：
/// 1. 区域里每个 8×8 块取值完全一致；
/// 2. 块值既不是原来的 0 也不是 255（原来的黑白条纹没有任何一个像素活下来）；
/// 3. 存成 PNG 再读回来，结论不变（编码/解码不会"找回"信息）；
/// 4. 对照组（不加遮挡）必须仍是黑白条纹 —— 否则说明测的根本不是遮挡。
fn redact_export(_app: &gtk::Application) -> Result<String, String> {
    use mojia_image_core::mark::{Point, RectF, RedactStyle};
    use mojia_image_core::{Document, MarkBody, Raster};

    const W: u32 = 240;
    const H: u32 = 160;
    // 左边一块"文字"（1px 黑白竖条），右边是灰底
    let mut pixels = Vec::new();
    for y in 0..H {
        for x in 0..W {
            // "秘密"区域：1px 级别的细节 + 大尺度变化（这样马赛克既毁细节又看得出来）
            let value = if (40..140).contains(&x) && (40..120).contains(&y) {
                match ((x / 4) + (y / 4)) % 3 {
                    0 => 0xff,
                    1 => 0x00,
                    _ => 0x90,
                }
            } else {
                0x50
            };
            pixels.extend_from_slice(&[value, value, value, 0xff]);
        }
    }
    let base = Raster::new(W, H, pixels).map_err(|e| e.to_string())?;
    let media = mojia_image_core::decode::Media {
        path: std::path::PathBuf::from("/tmp/mojia-redact-export.png"),
        file_size: 0,
        format: mojia_image_core::Format::Png,
        stored: Some((W, H)),
        orientation: mojia_image_core::D4::IDENTITY,
    };
    let artwork = artwork::prepare(media.clone(), base.clone(), 512);
    let painted = artwork::Painted::new(artwork).ok_or("包装 surface 失败")?;

    let secret = RectF::new(40.0, 40.0, 100.0, 80.0);
    let mut doc = Document::new(media.path.clone(), media);
    doc.add_mark(MarkBody::Redact {
        rect: secret,
        style: RedactStyle::Mosaic { block: 8 },
    });
    // 顺带盖一个序号，证明"遮挡 + 其它标注"能同时导出
    doc.add_mark(MarkBody::Badge {
        at: Point::new(200.0, 30.0),
        radius: 14.0,
        text: "1".into(),
        bg: mojia_image_core::Color::rgb(0xe5, 0x39, 0x35),
    });

    let exported = crate::export::render(&painted, &doc)?;

    // 1) 块内一致 + 块值介于黑白之间
    let mut blocks = 0;
    let mut bad_blocks = 0;
    let mut leaked = 0;
    let mut out_debug: Vec<String> = Vec::new();
    for by in (40..120).step_by(8) {
        for bx in (40..140).step_by(8) {
            blocks += 1;
            let first = exported.pixel(bx, by).ok_or("越界")?;
            let mut uniform = true;
            // 块要夹在遮挡区里（100 宽不是 8 的整数倍，最后一列只有 4px）
            let right = (bx + 8).min(140);
            let bottom = (by + 8).min(120);
            for y in by..bottom {
                for x in bx..right {
                    match exported.pixel(x, y) {
                        Some(pixel) => {
                            if pixel != first {
                                uniform = false;
                            }
                            if pixel[0] == 0 || pixel[0] == 0xff {
                                leaked += 1;
                            }
                        }
                        None => return Err("读越界".into()),
                    }
                }
            }
            if !uniform {
                bad_blocks += 1;
                if bad_blocks <= 3 {
                    out_debug.push(format!("块 ({bx},{by})..({right},{bottom}) 首个 {first:?}"));
                }
            }
        }
    }
    // 1b) 与"直接在源图上做马赛克"逐像素比（导出必须等于这一份）
    let mut expected = base.clone();
    mojia_image_core::redact::apply(
        &mut expected,
        mojia_image_core::RectI::new(40, 40, 100, 80),
        RedactStyle::Mosaic { block: 8 },
    );
    let mut diff = 0usize;
    let mut first_diff: Option<(u32, u32, [u8; 4], [u8; 4])> = None;
    for y in 40..120u32 {
        for x in 40..140u32 {
            let got = exported.pixel(x, y).ok_or("越界")?;
            let want = expected.pixel(x, y).ok_or("越界")?;
            if got != want {
                diff += 1;
                first_diff.get_or_insert((x, y, got, want));
            }
        }
    }

    // 2) 对照组：不加遮挡时必须还是条纹
    let control = crate::export::render(
        &painted,
        &Document::new(
            std::path::PathBuf::from("/tmp/mojia-redact-control.png"),
            mojia_image_core::decode::Media {
                path: std::path::PathBuf::from("/tmp/mojia-redact-control.png"),
                file_size: 0,
                format: mojia_image_core::Format::Png,
                stored: Some((W, H)),
                orientation: mojia_image_core::D4::IDENTITY,
            },
        ),
    )?;
    let control_stripes = (40..140)
        .filter(|x| control.pixel(*x, 60).map(|p| p[0] == 0xff).unwrap_or(false))
        .count();

    // 3) 存成 PNG 再读回来，结论不变
    let bytes =
        mojia_image_core::save::encode(&exported, mojia_image_core::save::ExportFormat::Png, 92)
            .map_err(|e| e.to_string())?;
    std::fs::write("/tmp/mojia-redact-export.png", &bytes).ok();
    let round_trip =
        mojia_image_core::decode::load_from_bytes(&bytes).map_err(|e| e.to_string())?;
    let mut leaked_after_write = 0;
    for y in 40..120u32 {
        for x in 40..140u32 {
            let pixel = round_trip.pixel(x, y).ok_or("越界")?;
            if pixel[0] == 0 || pixel[0] == 0xff {
                leaked_after_write += 1;
            }
        }
    }

    let mut out = String::from("遮挡导出验收（240×160，遮挡区 = 100×80 的黑白条纹）\n");
    out.push_str(&format!(
        "  遮挡区 {blocks} 个块：块内不一致 {bad_blocks} 个；残留原始黑白像素 {leaked} 个\n"
    ));
    for line in &out_debug {
        out.push_str(&format!("    {line}\n"));
    }
    out.push_str(&format!(
        "  存成 PNG 再读回：残留原始黑白像素 {leaked_after_write} 个\n"
    ));
    out.push_str(&format!(
        "  与「直接对源像素做马赛克」逐像素比：不同 {diff} 个，首个 {first_diff:?}\n"
    ));
    out.push_str(&format!(
        "  对照组（不遮挡）：第 60 行里仍能数出 {control_stripes} 个白像素\n"
    ));
    out.push_str("  导出图：/tmp/mojia-redact-export.png\n");

    let ok = bad_blocks == 0
        && leaked == 0
        && leaked_after_write == 0
        && control_stripes > 10
        && diff == 0;
    if ok {
        out.push_str("  [✓] 遮挡不可逆（块内一致、没有原始像素、存盘后也没变），对照组仍有细节");
        Ok(out)
    } else {
        Err(format!("{out}  [✗] 遮挡没盖住"))
    }
}

/// cairo 采样滤镜的实测：为什么画布用 `Bilinear` 而不是 `Good`。
///
/// 起因：V1 第一次跑 `canvas-perf` 时，"适应窗口"那一档 p50 = 17.7 ms，而 50%/100%
/// 都只要 1.2 ms。隔离后发现是 `Filter::Good` 在**多数缩小倍率**上有病理点
/// （不是"缩小越多越慢"，而是跟具体倍率的相位有关）。所以画布改用 `Bilinear`
/// —— 更高质量由 LOD 金字塔保证（选级后残留倍率 ≤ 2）。
fn cairo_filter(_app: &gtk::Application) -> Result<String, String> {
    const W: i32 = 1100;
    const H: i32 = 700;
    let raster = gradient_raster(1500, 1000);
    let level = artwork::Level::from_raster(&raster);
    let surface = level.into_surface().ok_or("建 surface 失败")?;
    let target = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, W, H)
        .map_err(|e| e.to_string())?;

    let mut out = String::from(
        "cairo 采样滤镜对比（1500×1000 源 → 1100×700 视口，同一帧重复 10 次取 p50）\n  \
         倍率     Bilinear      Good\n",
    );
    for scale in [0.3f64, 0.5, 0.6, 0.7, 0.8, 0.9] {
        let mut row = format!("  {scale:<8}");
        for filter in [gtk::cairo::Filter::Bilinear, gtk::cairo::Filter::Good] {
            let pattern = gtk::cairo::SurfacePattern::create(&surface);
            pattern.set_filter(filter);
            let mut times = Vec::new();
            for _ in 0..10 {
                let started = Instant::now();
                {
                    let cr = gtk::cairo::Context::new(&target).map_err(|e| e.to_string())?;
                    cr.set_source_rgb(0.075, 0.075, 0.085);
                    let _ = cr.paint();
                    cr.scale(scale, scale);
                    let _ = cr.set_source(&pattern);
                    cr.rectangle(0.0, 0.0, 1500.0, 1000.0);
                    let _ = cr.fill();
                }
                times.push(started.elapsed().as_secs_f64() * 1000.0);
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            row.push_str(&format!("{:>9.2} ms", times[times.len() / 2]));
        }
        out.push_str(&row);
        out.push('\n');
    }
    out.push_str(
        "  判读：Good 在 0.3/0.6/0.7 这些倍率上是 10–21 ms（病理点），Bilinear 稳定 1–2 ms。\n",
    );
    out.push_str("  结论：画布用 Bilinear；更高质量靠 LOD 选级保证（docs/24 §19）。");
    Ok(out)
}

/// V1 的验收实验：**在真画布上**按各档缩放各画 20 帧，报 p50/p99 与选中的 LOD。
///
/// 与实验② 的区别：② 直接画一个大 surface（隔离 cairo 采样成本），
/// 这里走的是窗口里那个 `Canvas` 的 `draw()`（含棋盘格、描边、LOD 选级），
/// 也就是用户真正看到的每一帧。
fn canvas_perf(app: &gtk::Application) -> Result<String, String> {
    use crate::artwork;
    use crate::window::Window;

    let window = Window::new(app);
    window.present();

    // 24MP 合成图（与手机/微单的典型量级一致）
    let (width, height) = (6000u32, 4000u32);
    let media = mojia_image_core::decode::Media {
        path: std::path::PathBuf::from("/tmp/mojia-canvas-perf.png"),
        file_size: 0,
        format: mojia_image_core::Format::Png,
        stored: Some((width, height)),
        orientation: mojia_image_core::D4::IDENTITY,
    };
    let canvas = window.canvas();
    let min_long_edge = (canvas.viewport().long_edge_device().ceil() as u32).max(1024);
    let artwork = artwork::prepare(media, gradient_raster(width, height), min_long_edge);
    let bytes = artwork.bytes();
    let longs = artwork.long_edges();
    let painted = artwork::Painted::new(artwork).ok_or("包装 surface 失败")?;
    canvas.open_painted(std::rc::Rc::new(painted));

    const VIEW_W: i32 = 1100;
    const VIEW_H: i32 = 700;
    let target = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, VIEW_W, VIEW_H)
        .map_err(|e| e.to_string())?;

    let mut out =
        String::from("画布一帧的成本（6000×4000 源，1100×700 视口，每档 20 帧且每帧平移）\n");
    out.push_str(&format!(
        "  源 {}×{}，LOD 长边 {:?}，像素合计 {:.1} MB\n",
        width,
        height,
        longs,
        bytes as f64 / (1024.0 * 1024.0)
    ));
    out.push_str("  档位         选级  该级长边    p50(ms)   p99(ms)\n");
    let mut worst = 0.0f64;
    for (label, zoom) in [
        ("适应窗口", Zoom::Fit),
        ("50%", Zoom::Custom(0.5)),
        ("100%", Zoom::Actual),
        ("200%", Zoom::Custom(2.0)),
        ("400%", Zoom::Custom(4.0)),
    ] {
        canvas.set_zoom(zoom);
        let mut times = Vec::with_capacity(20);
        let mut level = 0;
        for frame in 0..20 {
            // 每帧换一点平移：让 cairo 没法走"同一块记忆化"的捷径
            let mut view = canvas.view();
            view.pan = (
                f64::from(frame * 7 % 200) - 100.0,
                f64::from(frame * 5 % 200) - 100.0,
            );
            canvas.set_view(view);
            let (ms, index, _) = canvas.bench_frame(&target, 1.0);
            level = index;
            times.push(ms);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p50 = times[times.len() / 2];
        let p99 = times[(times.len() as f64 * 0.99) as usize - 1];
        worst = worst.max(p99);
        out.push_str(&format!(
            "  {label:<12} {level:>4} {:>9}  {p50:>8.2} {p99:>9.2}\n",
            longs.get(level).copied().unwrap_or(0)
        ));
    }
    out.push_str(&format!(
        "  判读：最差 p99 {worst:.2} ms（预算 8 ms）→ {}",
        if worst < 8.0 {
            "60 Hz 有余量"
        } else {
            "需要上\"缓存整帧 texture + GskTransform\"（docs/24 §7.2）"
        }
    ));
    Ok(out)
}

fn gradient_raster(width: u32, height: u32) -> Raster {
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            pixels.push((x % 256) as u8);
            pixels.push((y % 256) as u8);
            pixels.push(((x ^ y) % 256) as u8);
            pixels.push(0xff);
        }
    }
    Raster::new(width, height, pixels).expect("构造渐变图")
}

/// 当前进程的 RSS（KB）。
fn rss_kb() -> u64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|kb| kb.parse().ok())
        .unwrap_or(0)
}
