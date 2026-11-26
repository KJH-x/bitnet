use crate::core::alignment;
use crate::core::text::{Alignment, Ellipsis, Shaping, Wrapping};
use crate::core::{Color, Font, Pixels, Point, Rectangle, Transformation};
use crate::graphics::text::cache::{self, Cache};
use crate::graphics::text::cosmic_text;
use crate::graphics::text::font_system;

use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::hash_map;
use std::sync::Arc;

#[derive(Debug)]
pub struct Pipeline {
    glyph_cache: GlyphCache,
    cache: RefCell<Cache>,
}

impl Pipeline {
    pub fn new() -> Self {
        Pipeline {
            glyph_cache: GlyphCache::new(),
            cache: RefCell::new(Cache::new()),
        }
    }

    // TODO: Shared engine
    #[allow(dead_code)]
    pub fn load_font(&mut self, bytes: Cow<'static, [u8]>) {
        font_system()
            .write()
            .expect("Write font system")
            .load_font(bytes);

        self.cache = RefCell::new(Cache::new());
    }

    /// Draws a recorded text layout. Paragraphs, editors and raw text all keep
    /// the layout they were recorded with, so drawing never depends on the
    /// widget that produced it still being alive.
    pub fn draw_snapshot(
        &mut self,
        snapshot: &TextSnapshot,
        position: Point,
        color: Color,
        renderer: &mut vello_cpu::RenderContext,
        transformation: Transformation,
    ) {
        let mut font_system = font_system().write().expect("Write font system");

        let position = position * transformation;
        let scale = transformation.scale_factor();
        let scroll = snapshot.scroll.horizontal;

        draw_glyphs(
            font_system.raw(),
            &mut self.glyph_cache,
            snapshot.runs.iter().flat_map(|run| {
                let line_y = run.line_y;

                run.glyphs.iter().map(move |glyph| {
                    (
                        glyph.physical((position.x - scroll, position.y), scale),
                        glyph.color_opt,
                        line_y,
                    )
                })
            }),
            color,
            renderer,
            scale,
        );
    }

    pub fn draw_cached(
        &mut self,
        content: &str,
        bounds: Rectangle,
        color: Color,
        size: Pixels,
        line_height: Pixels,
        font: Font,
        align_x: Alignment,
        align_y: alignment::Vertical,
        shaping: Shaping,
        wrapping: Wrapping,
        ellipsis: Ellipsis,
        renderer: &mut vello_cpu::RenderContext,
        transformation: Transformation,
    ) {
        let line_height = f32::from(line_height);

        let mut font_system = font_system().write().expect("Write font system");
        let font_system = font_system.raw();

        let key = cache::Key {
            bounds: bounds.size(),
            content,
            font,
            size: size.into(),
            line_height,
            shaping,
            wrapping,
            ellipsis,
            align_x,
        };

        let (_, entry) = self.cache.get_mut().allocate(font_system, key);

        let width = entry.min_bounds.width;
        let height = entry.min_bounds.height;

        let x = match align_x {
            Alignment::Default | Alignment::Left | Alignment::Justified => bounds.x,
            Alignment::Center => bounds.x - width / 2.0,
            Alignment::Right => bounds.x - width,
        };

        let y = match align_y {
            alignment::Vertical::Top => bounds.y,
            alignment::Vertical::Center => bounds.y - height / 2.0,
            alignment::Vertical::Bottom => bounds.y - height,
        };

        draw(
            font_system,
            &mut self.glyph_cache,
            &entry.buffer,
            Point::new(x, y),
            color,
            renderer,
            transformation,
        );
    }

    pub fn trim_cache(&mut self) {
        self.cache.get_mut().trim();
        self.glyph_cache.trim();
    }
}

/// The laid out glyphs of a text primitive, captured when the primitive is
/// recorded.
///
/// Neither an `editor::Weak` nor a `paragraph::Weak` can be relied on until the
/// frame is presented: the compositor re-renders retained layers to answer
/// screenshot requests, and an `Editor` replaces its internal `Arc` whenever it
/// is updated. Recording the layout keeps the primitive renderable without
/// keeping the widget alive.
#[derive(Debug, Clone)]
pub struct TextSnapshot {
    runs: Vec<TextRun>,
    scroll: cosmic_text::Scroll,
}

#[derive(Debug, Clone)]
struct TextRun {
    line_y: f32,
    glyphs: Vec<cosmic_text::LayoutGlyph>,
}

impl TextSnapshot {
    pub fn new(buffer: &cosmic_text::Buffer) -> Self {
        TextSnapshot {
            runs: buffer
                .layout_runs()
                .map(|run| TextRun {
                    line_y: run.line_y,
                    glyphs: run.glyphs.to_vec(),
                })
                .collect(),
            scroll: buffer.scroll(),
        }
    }
}

impl PartialEq for TextSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.scroll == other.scroll
            && self.runs.len() == other.runs.len()
            && self
                .runs
                .iter()
                .zip(&other.runs)
                .all(|(a, b)| a.line_y == b.line_y && glyphs_eq(&a.glyphs, &b.glyphs))
    }
}

fn glyphs_eq(a: &[cosmic_text::LayoutGlyph], b: &[cosmic_text::LayoutGlyph]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.font_id == b.font_id
                && a.glyph_id == b.glyph_id
                && a.font_size == b.font_size
                && a.x == b.x
                && a.y == b.y
                && a.color_opt == b.color_opt
        })
}

fn draw(
    font_system: &mut cosmic_text::FontSystem,
    glyph_cache: &mut GlyphCache,
    buffer: &cosmic_text::Buffer,
    position: Point,
    color: Color,
    renderer: &mut vello_cpu::RenderContext,
    transformation: Transformation,
) {
    let position = position * transformation;
    let scale = transformation.scale_factor();
    let scroll = buffer.scroll();

    draw_glyphs(
        font_system,
        glyph_cache,
        buffer.layout_runs().flat_map(|run| {
            let line_y = run.line_y;

            run.glyphs.iter().map(move |glyph| {
                (
                    glyph.physical((position.x - scroll.horizontal, position.y), scale),
                    glyph.color_opt,
                    line_y,
                )
            })
        }),
        color,
        renderer,
        scale,
    );
}

fn draw_glyphs(
    font_system: &mut cosmic_text::FontSystem,
    glyph_cache: &mut GlyphCache,
    glyphs: impl Iterator<Item = (cosmic_text::PhysicalGlyph, Option<cosmic_text::Color>, f32)>,
    color: Color,
    renderer: &mut vello_cpu::RenderContext,
    scale: f32,
) {
    let mut swash = cosmic_text::SwashCache::new();

    for (physical_glyph, color_opt, line_y) in glyphs {
        if let Some((pixmap, placement)) = glyph_cache.allocate(
            physical_glyph.cache_key,
            color_opt.map(from_color).unwrap_or(color),
            font_system,
            &mut swash,
        ) {
            // The glyph pixmap is already tinted and premultiplied, so the paint
            // keeps the full opacity it was rasterized with.
            renderer.set_paint(vello_cpu::peniko::Brush::Image(
                vello_cpu::peniko::ImageBrush {
                    image: vello_cpu::ImageSource::Pixmap(pixmap.clone()),
                    sampler: vello_cpu::peniko::ImageSampler::new()
                        .with_alpha(1.0)
                        .with_quality(vello_cpu::peniko::ImageQuality::Low),
                },
            ));

            let position = Point {
                x: physical_glyph.x as f32 + placement.left as f32,
                y: physical_glyph.y as f32 - placement.top as f32 + line_y * scale,
            };

            renderer.set_transform(vello_cpu::kurbo::Affine::translate((
                f64::from(position.x),
                f64::from(position.y),
            )));

            renderer.fill_rect(&super::into_rect(Rectangle {
                x: 0.0,
                y: 0.0,
                width: f32::from(pixmap.width()),
                height: f32::from(pixmap.height()),
            }));

            renderer.reset_transform();
        }
    }
}

fn from_color(color: cosmic_text::Color) -> Color {
    let [r, g, b, a] = color.as_rgba();

    Color::from_rgba8(r, g, b, a as f32 / 255.0)
}

#[derive(Debug, Clone, Default)]
struct GlyphCache {
    entries: FxHashMap<
        (cosmic_text::CacheKey, [u8; 4]),
        (Arc<vello_cpu::Pixmap>, cosmic_text::Placement),
    >,
    recently_used: FxHashSet<(cosmic_text::CacheKey, [u8; 4])>,
    trim_count: usize,
}

impl GlyphCache {
    const TRIM_INTERVAL: usize = 300;
    const CAPACITY_LIMIT: usize = 16 * 1024;

    fn new() -> Self {
        GlyphCache::default()
    }

    fn allocate(
        &mut self,
        cache_key: cosmic_text::CacheKey,
        color: Color,
        font_system: &mut cosmic_text::FontSystem,
        swash: &mut cosmic_text::SwashCache,
    ) -> Option<(&Arc<vello_cpu::Pixmap>, cosmic_text::Placement)> {
        let color = super::into_color(color).premultiply();
        let vello_cpu::color::PremulRgba8 { r, g, b, a } = color.to_rgba8();
        let key = (cache_key, [r, g, b, a]);

        if let hash_map::Entry::Vacant(entry) = self.entries.entry(key) {
            // TODO: Outline support
            let image = swash.get_image_uncached(font_system, cache_key)?;

            let width = image.placement.width as u16;
            let height = image.placement.height as u16;

            if width == 0 || height == 0 {
                return None;
            }

            let mut buffer = vello_cpu::Pixmap::new(width, height);

            match image.content {
                cosmic_text::SwashContent::Mask => {
                    let mut i = 0;

                    for y in 0..height {
                        for x in 0..width {
                            buffer.set_pixel(
                                x,
                                y,
                                color
                                    .multiply_alpha(f32::from(image.data[i]) / 255.0)
                                    .to_rgba8(),
                            );

                            i += 1;
                        }
                    }
                }
                cosmic_text::SwashContent::Color => {
                    let mut i = 0;

                    for y in 0..height {
                        for x in 0..width {
                            buffer.set_pixel(
                                x,
                                y,
                                vello_cpu::color::AlphaColor::from_rgba8(
                                    image.data[i + 2],
                                    image.data[i + 1],
                                    image.data[i],
                                    image.data[i + 3],
                                )
                                .premultiply()
                                .to_rgba8(),
                            );

                            i += 4;
                        }
                    }
                }
                cosmic_text::SwashContent::SubpixelMask => {
                    // Per subpixel coverage is averaged into a single grayscale
                    // coverage; the glyph is drawn, not dropped.
                    let mut i = 0;

                    for y in 0..height {
                        for x in 0..width {
                            let coverage = f32::from(image.data[i])
                                + f32::from(image.data[i + 1])
                                + f32::from(image.data[i + 2]);

                            buffer.set_pixel(
                                x,
                                y,
                                color.multiply_alpha(coverage / (3.0 * 255.0)).to_rgba8(),
                            );

                            i += 4;
                        }
                    }
                }
            }

            let _ = entry.insert((Arc::new(buffer), image.placement));
        }

        let _ = self.recently_used.insert(key);

        self.entries
            .get(&key)
            .map(|(buffer, placement)| (buffer, *placement))
    }

    pub fn trim(&mut self) {
        if self.trim_count > Self::TRIM_INTERVAL || self.recently_used.len() >= Self::CAPACITY_LIMIT
        {
            self.entries
                .retain(|key, _| self.recently_used.contains(key));

            self.recently_used.clear();

            self.entries.shrink_to(Self::CAPACITY_LIMIT);
            self.recently_used.shrink_to(Self::CAPACITY_LIMIT);

            self.trim_count = 0;
        } else {
            self.trim_count += 1;
        }
    }
}
