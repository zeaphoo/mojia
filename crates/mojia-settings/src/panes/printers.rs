//! 打印机：CUPS 队列状态 + 任务列表 + 取消 + 设为默认。
//!
//! 数据在 `mojia-printers`（`lpstat` / `lpoptions` / `cancel`，一律 `LC_ALL=C`）。
//!
//! 边界：**只动自己这一侧的**——设默认写的是 `~/.cups/lpoptions`（用户级），
//! 取消任务只能取消自己有权限的；添加/删除打印机、启停队列要 CUPS 的 admin 授权，
//! 所以给一个按钮打开 `localhost:631` 让用户去那儿做（比自己实现一遍 CUPS 管理界面诚实）。

use std::rc::Rc;

use gtk::prelude::*;
use mojia_printers as cups;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "打印机",
        "CUPS 里的队列与任务。设默认只改你自己（~/.cups/lpoptions），不影响别的用户；\
         添加/删除打印机需要管理员授权，用下面的「CUPS 管理界面」。",
    );

    if !cups::available() {
        let card = widget::section(&content, "CUPS", "打印服务没在运行。");
        card.append(&widget::info_row(
            "找不到打印服务",
            "cupsd 没起来：`systemctl start cups`，或者这台机器根本没装 CUPS。",
        ));
        return scrolled;
    }

    let printers_section =
        panes::section("printers", "printers").expect("catalog 与 panes 必须一致");
    let printers_card =
        widget::section(&content, printers_section.title_zh, printers_section.description_zh);

    let jobs_section = panes::section("printers", "jobs").expect("catalog 与 panes 必须一致");
    let jobs_card = widget::section(&content, jobs_section.title_zh, jobs_section.description_zh);

    let view = Rc::new(PrintersView {
        printers: printers_card,
        jobs: jobs_card,
        toast: ctx.toast.clone(),
    });
    view.render();

    // 管理入口：CUPS 自带网页界面，比我们重造一套增删改要靠谱
    let manage = gtk::Button::with_label("打开 CUPS 管理界面（localhost:631）");
    manage.add_css_class("flat");
    manage.set_halign(gtk::Align::Start);
    manage.set_margin_top(8);
    manage.connect_clicked(|_| {
        if let Err(err) = std::process::Command::new("mojia-web")
            .arg("http://localhost:631")
            .spawn()
        {
            tracing::warn!(%err, "打开 CUPS 管理界面失败（mojia-web 不在 PATH？）");
        }
    });
    content.append(&manage);

    scrolled
}

struct PrintersView {
    printers: gtk::Box,
    jobs: gtk::Box,
    toast: Rc<dyn Fn(&str)>,
}

impl PrintersView {
    fn render(self: &Rc<Self>) {
        self.render_printers();
        self.render_jobs();
    }

    fn render_printers(self: &Rc<Self>) {
        clear(&self.printers);

        let printers = cups::printers();
        if printers.is_empty() {
            self.printers.append(&empty("CUPS 里还没有任何队列。"));
            return;
        }

        for printer in printers {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.add_css_class("prefs-row");

            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            text.set_hexpand(true);
            text.set_valign(gtk::Align::Center);
            let title = gtk::Label::builder().label(&printer.name).xalign(0.0).build();
            title.add_css_class("row-title");
            // 描述常常就是名字本身（CUPS-PDF 就是这样），别在同一行里说两遍
            let description = printer
                .description
                .as_deref()
                .filter(|description| *description != printer.name);
            let detail = match (description, printer.location.as_deref()) {
                (Some(description), Some(location)) => format!("{description} · {location}"),
                (Some(description), None) => description.to_string(),
                (None, Some(location)) => location.to_string(),
                (None, None) => String::new(),
            };
            let summary = if detail.is_empty() {
                printer.summary_zh()
            } else {
                format!("{} · {}", printer.summary_zh(), detail)
            };
            let subtitle = gtk::Label::builder().label(summary).xalign(0.0).wrap(true).build();
            subtitle.add_css_class("row-subtitle");
            subtitle.add_css_class("dim-label");
            text.append(&title);
            text.append(&subtitle);
            row.append(&text);

            if !printer.is_default {
                let make_default = gtk::Button::with_label("设为默认");
                make_default.add_css_class("flat");
                let view = self.clone();
                let name = printer.name.clone();
                make_default.connect_clicked(move |_| match cups::set_default(&name) {
                    Ok(()) => {
                        (view.toast)(&format!("「{name}」已设为默认打印机"));
                        view.render();
                    }
                    Err(err) => (view.toast)(&err),
                });
                row.append(&make_default);
            }

            self.printers.append(&row);
        }
    }

    fn render_jobs(self: &Rc<Self>) {
        clear(&self.jobs);

        let jobs = cups::jobs();
        if jobs.is_empty() {
            self.jobs.append(&empty("队列是空的。"));
            return;
        }

        for job in jobs {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.add_css_class("prefs-row");

            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            text.set_hexpand(true);
            text.set_valign(gtk::Align::Center);
            let title = gtk::Label::builder().label(&job.id).xalign(0.0).build();
            title.add_css_class("row-title");
            let size = job.size.map(|size| format!(" · {} KB", size.div_ceil(1024))).unwrap_or_default();
            let subtitle = gtk::Label::builder()
                .label(format!("{} · {}{size} · {}", job.printer, job.user, job.submitted))
                .xalign(0.0)
                .wrap(true)
                .build();
            subtitle.add_css_class("row-subtitle");
            subtitle.add_css_class("dim-label");
            text.append(&title);
            text.append(&subtitle);
            row.append(&text);

            let cancel = gtk::Button::with_label("取消");
            cancel.add_css_class("flat");
            let view = self.clone();
            let id = job.id.clone();
            cancel.connect_clicked(move |_| {
                let view = view.clone();
                let id = id.clone();
                let parent = window_of(&view.jobs);
                widget::confirm(
                    parent.as_ref(),
                    "取消打印任务",
                    &format!("取消「{id}」？已经送到打印机的部分收不回来。"),
                    "取消任务",
                    move || match cups::cancel(&id) {
                        Ok(()) => {
                            (view.toast)("任务已取消");
                            view.render();
                        }
                        Err(err) => (view.toast)(&err),
                    },
                );
            });
            row.append(&cancel);

            self.jobs.append(&row);
        }
    }
}

fn window_of(widget: &gtk::Box) -> Option<gtk::Window> {
    widget.root().and_then(|root| root.downcast::<gtk::Window>().ok())
}

fn clear(card: &gtk::Box) {
    while let Some(child) = card.first_child() {
        card.remove(&child);
    }
}

fn empty(text: &str) -> gtk::Widget {
    let label = gtk::Label::builder().label(text).xalign(0.0).wrap(true).build();
    label.add_css_class("dim-label");
    label.set_margin_top(12);
    label.set_margin_bottom(12);
    label.set_margin_start(14);
    label.set_margin_end(14);
    label.upcast()
}
