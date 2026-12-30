//! 插件的配图：卡片、列表上的封面，介绍里的几张，点开的大图。
//!
//! 画到了才取：看得见的那几张同时要，主机凑成一批去取。取来的一直留着，各台主机、各个窗口共用：编号一样就是
//! 同一张图。没有图、取不到的画大图标，不提示；换页、刷新、重新连上以后再试。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::Context as _;
use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::library::ShotAsk;
use fr_front::store::StoreShot;
use fr_ui::enlarge::Enlarge;
use fr_ui::images::KeptImage;
use fr_ui::ui;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use image::imageops::FilterType;

use super::PluginsPage;
use crate::plugin_view::parts::glyph;

/// 卡片、列表上的封面：宽比高
pub(super) const COVER: f32 = 1.6;
/// 介绍里一行放两张，窄过它放一张
const PAIR: f32 = 520.;
/// 图和图之间
pub(super) const GAP: f32 = 14.;
/// 图的圆角
const ROUND: f32 = 9.;

/// 用在哪。图比画出来的大几倍，直接缩着画字会断断续续，先缩到差不多大。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Cut {
    /// 列表里的小图
    Row,
    Card,
    /// 介绍里的，不裁
    Page,
}

impl Cut {
    /// 缩到多宽（像素）：屏幕缩放 200% 时也够
    fn wide(self) -> u32 {
        match self {
            Cut::Row => 256,
            Cut::Card => 640,
            Cut::Page => 1000,
        }
    }
}

/// 裁成封面那样宽、高的一块，留上面、中间的：左、上、宽、高。
fn cover(width: u32, height: u32) -> (u32, u32, u32, u32) {
    match width * 10 > height * 16 {
        true => {
            let part = (height * 16 / 10).max(1);
            ((width - part) / 2, 0, part, height)
        }
        false => (0, 0, width, (width * 10 / 16).max(1)),
    }
}

/// 解开、裁好、缩好；不是图的是 None。
fn drawn(bytes: &[u8], cut: Cut) -> Option<RenderImage> {
    let image = image::load_from_memory(bytes).ok()?;
    let (left, top, width, height) = match cut {
        Cut::Page => (0, 0, image.width(), image.height()),
        _ => cover(image.width(), image.height()),
    };
    let wide = cut.wide().min(width);
    let tall = (f64::from(height) * f64::from(wide) / f64::from(width)).round() as u32;
    let image = image.crop_imm(left, top, width, height).resize_exact(
        wide,
        tall.max(1),
        FilterType::CatmullRom,
    );
    let mut image = image.into_rgba8();
    // GPUI 要的是 BGRA
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(RenderImage::new([image::Frame::new(image)]))
}

struct Held {
    /// 原样的，看大图用
    whole: Arc<Image>,
    cuts: HashMap<Cut, Arc<RenderImage>>,
}

/// 取来的图，按编号。
#[derive(Default)]
pub(super) struct Shots {
    held: HashMap<String, Held>,
    /// 正在取、正在缩的
    asking: HashSet<String>,
    /// 没取成的：哪台主机、哪张
    failed: HashSet<(String, String)>,
}

struct All(Entity<Shots>);

impl Global for All {}

impl Shots {
    pub(super) fn all(cx: &mut App) -> Entity<Shots> {
        if let Some(all) = cx.try_global::<All>() {
            return all.0.clone();
        }
        let all = cx.new(|_| Shots::default());
        cx.set_global(All(all.clone()));
        all
    }

    fn get(&self, id: &str, cut: Cut) -> Option<Arc<RenderImage>> {
        self.held.get(id)?.cuts.get(&cut).cloned()
    }

    fn whole(&self, id: &str) -> Option<Arc<Image>> {
        self.held.get(id).map(|held| held.whole.clone())
    }

    fn failed(&self, host: &str, id: &str) -> bool {
        (self.failed.iter()).any(|(at, one)| at == host && one == id)
    }

    /// `host` 上没取成的可以再试。
    pub(super) fn retry(&mut self, host: &str) {
        self.failed.retain(|(at, _)| at != host);
    }

    /// 取 `shot`，缩成 `cut`；有了的、正在取的、没取成的不动。
    fn want(
        &mut self,
        host: &str,
        conn: Option<Arc<Connection>>,
        shot: &StoreShot,
        cut: Cut,
        cx: &mut Context<Self>,
    ) {
        let id = shot.id.clone();
        if self.asking.contains(&id) || self.failed(host, &id) || self.get(&id, cut).is_some() {
            return;
        }
        let had = self.whole(&id);
        let ask = match (&had, conn) {
            (Some(_), _) => None,
            (None, Some(conn)) => Some(conn.plugin_shot(&ShotAsk {
                source: shot.source.clone(),
                id: id.clone(),
            })),
            (None, None) => return,
        };
        self.asking.insert(id.clone());
        let host = host.to_string();
        cx.spawn(async move |this, cx| {
            let read = async {
                let whole = match (had, ask) {
                    (Some(whole), _) => whole,
                    (None, ask) => {
                        let (info, bytes) = ask.context("no connection")?.await?;
                        let format = fr_ui::images::image_format(&info.mime, &bytes);
                        let format = format.context("unknown picture format")?;
                        Arc::new(Image::from_bytes(format, bytes))
                    }
                };
                let from = whole.clone();
                let part = cx.background_executor();
                let part = part.spawn(async move { drawn(&from.bytes, cut) }).await;
                anyhow::Ok((whole, Arc::new(part.context("could not decode it")?)))
            };
            let got = read.await;
            this.update(cx, |this, cx| {
                this.asking.remove(&id);
                match got {
                    Ok((whole, part)) => {
                        let held = this.held.entry(id).or_insert_with(|| Held {
                            whole,
                            cuts: HashMap::new(),
                        });
                        held.cuts.insert(cut, part);
                    }
                    Err(err) => {
                        log::info!("Could not load plugin picture {id}: {err:#}");
                        this.failed.insert((host, id));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// 一格图画成什么样。
pub(super) struct Frame<'a> {
    /// 画着图时、画着图标时那一层的编号，和第几个
    pub ids: (&'static str, &'static str, usize),
    pub shot: Option<&'a StoreShot>,
    pub cut: Cut,
    /// 没有图、取不到时画它
    pub icon: &'a str,
    pub icon_size: f32,
    /// 宽比高
    pub ratio: f32,
}

impl PluginsPage {
    /// 一格图：占满给它的宽，高照 `ratio`。
    pub(super) fn frame(&self, frame: Frame, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (ground, line) = (theme.background, theme.border);
        let mark = ui::tones(cx).icon;
        let live = self.live(cx).is_some();
        let shots = self.shots.read(cx);
        let (picture, icon, at) = frame.ids;
        let ready = (frame.shot).and_then(|shot| shots.get(&shot.id, frame.cut));
        let coming = (frame.shot)
            .filter(|shot| live && ready.is_none() && !shots.failed(&self.key, &shot.id));
        let inside = match (ready, coming) {
            (Some(image), _) => div()
                .id((picture, at))
                .test_support()
                .absolute()
                .inset_0()
                .child(
                    img(image)
                        .size_full()
                        .rounded(px(ROUND))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
            // 正在取的空着：先画图标再换成图会闪一下
            (None, Some(shot)) => self.when_seen(shot.clone(), frame.cut, cx),
            (None, None) => div()
                .id((icon, at))
                .test_support()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text_color(mark)
                .child(glyph(frame.icon).size(px(frame.icon_size)))
                .into_any_element(),
        };
        div()
            .relative()
            .w_full()
            .flex_none()
            .aspect_ratio(frame.ratio)
            .rounded(px(ROUND))
            .overflow_hidden()
            .bg(ground)
            .child(inside)
            .child(
                (div().absolute().inset_0())
                    .rounded(px(ROUND))
                    .shadow(ui::inner_line(1., line)),
            )
    }

    /// 排在这里，滚到看得见的地方时去取。
    fn when_seen(&self, shot: StoreShot, cut: Cut, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.entity().downgrade();
        canvas(
            move |bounds, window, cx| {
                if !bounds.intersects(&window.content_mask().bounds) {
                    return;
                }
                cx.defer(move |cx| {
                    page.update(cx, |page, cx| page.want(&shot, cut, cx)).ok();
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    fn want(&self, shot: &StoreShot, cut: Cut, cx: &mut Context<Self>) {
        let (conn, key) = (self.live(cx), self.key.clone());
        (self.shots).update(cx, |shots, cx| shots.want(&key, conn, shot, cut, cx));
    }

    /// 介绍里的几张：图和一句说明，点开看大图。
    pub(super) fn render_shots(
        &mut self,
        shots: &[StoreShot],
        icon: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if shots.is_empty() {
            return None;
        }
        let (muted, ring) = (cx.theme().muted_foreground, cx.theme().ring);
        let figures: Vec<Div> = (shots.iter().enumerate())
            .map(|(at, shot)| {
                let stop = self.stop(format!("shot {at}"), window, cx);
                let frame = self.frame(
                    Frame {
                        ids: ("intro-pic", "intro-mark", at),
                        shot: Some(shot),
                        cut: Cut::Page,
                        icon,
                        icon_size: 40.,
                        // 竖着的图不能占一屏
                        ratio: match (shot.width, shot.height) {
                            (0, _) | (_, 0) => COVER,
                            (width, height) => (width as f32 / height as f32).max(1.),
                        },
                    },
                    cx,
                );
                let frame = frame
                    .id(("intro-shot", at))
                    .test_support()
                    .aria_label(shot.text.clone())
                    // 图盖住了自己的底和边：键盘停在上面的那一圈画在图上面
                    .when(stop.lit, |frame| {
                        frame.child(
                            (div().absolute().inset_0())
                                .rounded(px(ROUND))
                                .shadow(ui::inner_line(2., ring)),
                        )
                    });
                // 取不到的点了没有东西看
                let frame = match self.shots.read(cx).failed(&self.key, &shot.id) {
                    true => frame,
                    false => {
                        let open =
                            move |this: &mut Self, _, _: &mut Window, cx: &mut Context<Self>| {
                                this.zoom = Some((at, None));
                                cx.notify();
                            };
                        self.reach(frame, &stop, open, cx)
                            .cursor_pointer()
                            // 大图盖上来以后别再冒出来
                            .when(self.zoom.is_none(), |frame| {
                                frame.tooltip(|window, cx| ui::tip(tr("查看大图"), window, cx))
                            })
                    }
                };
                v_flex()
                    .min_w_0()
                    .child(frame)
                    .when(!shot.text.is_empty(), |el| {
                        el.child(
                            div()
                                .mt(px(7.))
                                .text_size(ui::text_px(12.5))
                                .text_color(muted)
                                .whitespace_normal()
                                .child(shot.text.clone()),
                        )
                    })
            })
            .collect();
        let columns = if self.room(window) < PAIR { 1 } else { 2 };
        Some(
            div()
                .grid()
                .grid_cols(columns)
                .gap(px(GAP))
                .w_full()
                .pt(px(20.))
                .children(figures),
        )
    }

    /// 点开的那张大图，左右换。
    pub(super) fn render_zoom(
        &mut self,
        shots: &[StoreShot],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let at = self.zoom.as_ref()?.0.min(shots.len().checked_sub(1)?);
        // 前后两张先取着
        for near in [Some(at), at.checked_sub(1), Some(at + 1)] {
            if let Some(shot) = near.and_then(|near| shots.get(near)) {
                self.want(shot, Cut::Page, cx);
            }
        }
        let page = cx.entity().downgrade();
        let close = {
            let page = page.clone();
            move |_: &mut Window, cx: &mut App| {
                page.update(cx, |page, cx| {
                    page.zoom = None;
                    cx.notify();
                })
                .ok();
            }
        };
        let id = &shots[at].id;
        let whole = self.shots.read(cx).whole(id);
        let image = whole.map(|image| KeptImage::new(image, cx));
        let big = match &image {
            Some(image) => Enlarge::new("plugin-shot", image, close),
            None => {
                let body = match self.shots.read(cx).failed(&self.key, id) {
                    true => div()
                        .text_size(ui::text_px(14.))
                        .text_color(white())
                        .child(tr("图片无法显示"))
                        .into_any_element(),
                    false => fr_ui::marks::sticks(28.).into_any_element(),
                };
                Enlarge::empty("plugin-shot", body, close)
            }
        };
        self.zoom = Some((at, image));
        let last = shots.len() - 1;
        let turn = move |forward: bool, _: &mut Window, cx: &mut App| {
            page.update(cx, |page, cx| {
                let to = match forward {
                    true => (at + 1).min(last),
                    false => at.saturating_sub(1),
                };
                page.zoom = Some((to, None));
                cx.notify();
            })
            .ok();
        };
        Some(big.pages(at, shots.len(), turn).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{Cut, cover, drawn};

    #[test]
    fn 封面裁成一样宽高_留上面中间的() {
        assert_eq!(cover(1280, 800), (0, 0, 1280, 800));
        assert_eq!(cover(2000, 800), (360, 0, 1280, 800));
        assert_eq!(cover(400, 1000), (0, 0, 400, 250));
        assert_eq!(cover(1, 1), (0, 0, 1, 1));
        assert_eq!(cover(4096, 1), (2047, 0, 1, 1));
    }

    #[test]
    fn 缩到画的大小_小图不放大_介绍里的不裁() {
        let png = |width: u32, height: u32| {
            let red = image::RgbImage::from_pixel(width, height, image::Rgb([200, 10, 20]));
            let mut out = std::io::Cursor::new(Vec::new());
            red.write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let size = |bytes: &[u8], cut| {
            let size = drawn(bytes, cut).unwrap().size(0);
            (i32::from(size.width), i32::from(size.height))
        };
        let tall = png(1200, 1500);
        assert_eq!(size(&tall, Cut::Row), (256, 160));
        assert_eq!(size(&tall, Cut::Card), (640, 400));
        assert_eq!(size(&tall, Cut::Page), (1000, 1250));
        assert_eq!(size(&png(20, 10), Cut::Card), (16, 10));
        // 颜色换成 GPUI 要的次序
        let part = drawn(&png(20, 10), Cut::Page).unwrap();
        assert_eq!(part.as_bytes(0).unwrap()[..4], [20, 10, 200, 255]);
        assert!(drawn(b"\x89PNG\r\n\x1a\nxx", Cut::Card).is_none());
    }
}
