#![allow(missing_docs)]
#![allow(dead_code)]

use iced_graphics as graphics;
use iced_graphics::core;

mod layer;
mod text;

#[cfg(feature = "image")]
mod raster;

#[cfg(feature = "svg")]
mod vector;

#[cfg(feature = "geometry")]
mod geometry;

#[cfg(test)]
mod render_audit;

use crate::core::backend;
use crate::core::border;
use crate::core::image;
use crate::core::renderer;
use crate::core::{Background, Color, Font, Gradient, Rectangle, Size, Transformation};
use crate::graphics::compositor;
use crate::graphics::mesh;
use crate::graphics::text::{Editor, Paragraph};
use crate::graphics::{Shell, Text, Viewport};

use std::collections::VecDeque;
use std::num::{NonZeroU16, NonZeroU32};

const ACCURACY: f64 = 0.1;
// Vello CPU 0.4 clips the Gaussian to 2.5 standard deviations.
const SHADOW_EXTENT: f32 = 2.5;

pub struct Renderer {
    window_radius: f32,
    projections: std::cell::RefCell<Vec<(Rectangle, f32)>>,
    settings: renderer::Settings,
    layers: layer::Stack,
    text: text::Pipeline,
    #[cfg(feature = "image")]
    raster: raster::Pipeline,
    #[cfg(feature = "svg")]
    vector: vector::Pipeline,
    scale: Option<renderer::Scale>,
}

impl Renderer {
    pub fn new(settings: renderer::Settings) -> Self {
        Self {
            settings,
            window_radius: 0.,
            projections: Default::default(),
            layers: layer::Stack::new(),
            text: text::Pipeline::new(),
            #[cfg(feature = "image")]
            raster: raster::Pipeline::new(),
            #[cfg(feature = "svg")]
            vector: vector::Pipeline::new(),
            scale: None,
        }
    }

    /// Logical radius of the whole window, including overlays and projected cards.
    pub fn set_window_radius(&mut self, radius: f32) {
        self.window_radius = radius.clamp(0., 64.);
    }

    /// Orthographic Y rotation of an isolated, opaque region for this frame.
    pub fn project_region(&self, bounds: Rectangle, factor: f32) {
        self.projections
            .borrow_mut()
            .push((bounds, factor.clamp(0., 1.)));
    }

    fn project(&self, pixels: &mut [u32], viewport: &Viewport, background: Color) {
        let w = viewport.physical_width() as usize;
        let h = viewport.physical_height() as usize;
        let scale = viewport.scale_factor();
        let bg = u32::from_le_bytes([
            (background.b * 255.).round() as u8,
            (background.g * 255.).round() as u8,
            (background.r * 255.).round() as u8,
            255,
        ]);
        let mut scan = Vec::new();
        for &(rect, factor) in self.projections.borrow().iter() {
            let x = ((rect.x * scale).round() as usize).min(w);
            let right = (((rect.x + rect.width) * scale).round() as usize).min(w);
            let y = ((rect.y * scale).round() as usize).min(h);
            let bottom = (((rect.y + rect.height) * scale).round() as usize).min(h);
            if right <= x || bottom <= y {
                continue;
            }
            let width = right - x;
            let visible = ((width as f32 * factor).round() as usize).clamp(1, width);
            let start = (width - visible) / 2;
            let indices: Vec<_> = (0..visible)
                .map(|i| (2 * i + 1) * width / (2 * visible))
                .collect();
            for line in pixels[y * w..bottom * w].chunks_mut(w) {
                let row = &mut line[x..right];
                scan.clear();
                scan.extend(indices.iter().map(|&i| row[i]));
                row.fill(bg);
                row[start..start + visible].copy_from_slice(&scan);
            }
        }
    }

    pub fn layers(&mut self) -> &[layer::Layer] {
        self.layers.flush();
        self.layers.as_slice()
    }

    pub fn draw(
        &mut self,
        renderer: &mut vello_cpu::RenderContext,
        viewport: &Viewport,
        background_color: Color,
    ) {
        use vello_cpu::kurbo::Shape;

        let scale = vello_cpu::kurbo::Affine::scale(f64::from(viewport.scale_factor()));

        renderer.set_transform(scale);
        renderer.set_paint(into_color(background_color));
        renderer.fill_rect(&into_rect(Rectangle::with_size(viewport.logical_size())));

        self.layers.merge();

        for layer in self.layers.iter() {
            renderer.set_transform(scale);

            // An unbounded layer has nothing to clip against; `Rectangle::INFINITE`
            // would turn into a clip path with NaN corners.
            let layer_clip = is_finite(layer.bounds);

            if layer_clip {
                renderer.push_clip_path(&into_rect(layer.bounds).to_path(ACCURACY));
            }

            for (quad, background) in &layer.quads {
                let shadow = quad.shadow;
                if shadow.color.a > 0.0 {
                    let bounds = quad.bounds + shadow.offset;
                    let radius = quad.border.radius;
                    renderer.set_paint(into_color(shadow.color));

                    if shadow.blur_radius > 0.0 {
                        renderer.fill_blurred_rounded_rect(
                            &into_rect(bounds),
                            radius
                                .top_left
                                .max(radius.top_right)
                                .max(radius.bottom_right)
                                .max(radius.bottom_left),
                            shadow.blur_radius,
                        );
                    } else if radius == border::Radius::default() {
                        renderer.fill_rect(&into_rect(bounds));
                    } else {
                        renderer.fill_path(&into_rounded_rect(bounds, radius));
                    }
                }

                renderer.set_paint(into_background(background, quad.bounds));
                if quad.border.radius == border::Radius::default() {
                    renderer.fill_rect(&into_rect(quad.bounds));

                    if quad.border.width > 0.0 && quad.border.color.a > 0.0 {
                        renderer.set_paint(into_color(quad.border.color));
                        renderer.set_stroke(vello_cpu::kurbo::Stroke::new(f64::from(
                            quad.border.width,
                        )));

                        renderer
                            .stroke_rect(&into_rect(quad.bounds.shrink(quad.border.width / 2.0)));
                    }
                } else {
                    renderer.fill_path(&into_rounded_rect(quad.bounds, quad.border.radius));

                    if quad.border.width > 0.0 && quad.border.color.a > 0.0 {
                        renderer.set_paint(into_color(quad.border.color));
                        renderer.set_stroke(vello_cpu::kurbo::Stroke::new(f64::from(
                            quad.border.width,
                        )));

                        // The stroke follows the centreline of the inset rectangle.
                        let half = quad.border.width / 2.0;
                        let outer = quad.border.radius;
                        let border_rect = into_rounded_rect(
                            quad.bounds.shrink(half),
                            border::Radius {
                                top_left: (outer.top_left - half).max(0.0),
                                top_right: (outer.top_right - half).max(0.0),
                                bottom_right: (outer.bottom_right - half).max(0.0),
                                bottom_left: (outer.bottom_left - half).max(0.0),
                            },
                        );

                        renderer.stroke_path(&border_rect);
                    }
                }
            }

            renderer.reset_transform();

            #[cfg(feature = "geometry")]
            for group in &layer.primitives {
                use vello_cpu::kurbo;

                let Some(clip_bounds) = group.clip_bounds().intersection(&layer.bounds) else {
                    continue;
                };

                renderer.push_clip_path(
                    &into_rect(clip_bounds * viewport.scale_factor()).to_path(ACCURACY),
                );
                renderer.set_transform(
                    kurbo::Affine::scale(f64::from(viewport.scale_factor())).pre_translate(
                        kurbo::Vec2 {
                            x: f64::from(clip_bounds.x),
                            y: f64::from(clip_bounds.y),
                        },
                    ),
                );

                for primitive in group.as_slice() {
                    match primitive {
                        geometry::Primitive::Fill { path, paint, rule } => {
                            renderer.set_paint(paint.clone());
                            renderer.set_fill_rule(*rule);
                            renderer.fill_path(path);
                        }
                        geometry::Primitive::Stroke {
                            path,
                            paint,
                            stroke,
                        } => {
                            renderer.set_paint(paint.clone());
                            renderer.set_stroke(stroke.clone());
                            renderer.stroke_path(path);
                        }
                    }
                }

                renderer.reset_transform();
                renderer.pop_clip();
            }

            for image in &layer.images {
                match image {
                    #[cfg(feature = "image")]
                    iced_graphics::Image::Raster {
                        image,
                        bounds,
                        clip_bounds,
                    } => {
                        renderer.push_clip_path(&into_rounded_rect(
                            *clip_bounds * viewport.scale_factor(),
                            image.border_radius * viewport.scale_factor(),
                        ));

                        self.raster
                            .draw(image, *bounds, renderer, viewport.scale_factor());

                        renderer.pop_clip();
                    }
                    #[cfg(feature = "svg")]
                    iced_graphics::Image::Vector {
                        svg,
                        bounds,
                        clip_bounds,
                    } => {
                        renderer.push_clip_path(
                            &into_rect(*clip_bounds * viewport.scale_factor()).to_path(ACCURACY),
                        );

                        self.vector
                            .draw(svg, *bounds, renderer, viewport.scale_factor());

                        renderer.pop_clip();
                    }
                    #[cfg(not(feature = "image"))]
                    iced_graphics::Image::Raster { .. } => {}
                    #[cfg(not(feature = "svg"))]
                    iced_graphics::Image::Vector { .. } => {}
                }
            }

            for item in &layer.text {
                for primitive in item.as_slice() {
                    match &primitive.text {
                        Text::Paragraph {
                            position,
                            color,
                            clip_bounds,
                            transformation,
                            ..
                        } => {
                            let Some(snapshot) = &primitive.glyphs else {
                                continue;
                            };

                            let transformation =
                                Transformation::scale(viewport.scale_factor()) * *transformation;
                            let clip = physical_clip(
                                *clip_bounds,
                                transformation,
                                layer.bounds,
                                viewport.scale_factor(),
                            );

                            with_clip(renderer, clip, |renderer| {
                                self.text.draw_snapshot(
                                    snapshot,
                                    *position,
                                    *color,
                                    renderer,
                                    transformation,
                                );
                            });
                        }
                        Text::Editor {
                            position,
                            color,
                            clip_bounds,
                            transformation,
                            ..
                        } => {
                            let Some(snapshot) = &primitive.glyphs else {
                                continue;
                            };

                            let transformation =
                                Transformation::scale(viewport.scale_factor()) * *transformation;
                            let clip = physical_clip(
                                *clip_bounds,
                                transformation,
                                layer.bounds,
                                viewport.scale_factor(),
                            );

                            with_clip(renderer, clip, |renderer| {
                                self.text.draw_snapshot(
                                    snapshot,
                                    *position,
                                    *color,
                                    renderer,
                                    transformation,
                                );
                            });
                        }
                        Text::Cached {
                            content,
                            bounds,
                            color,
                            size,
                            line_height,
                            font,
                            align_x,
                            align_y,
                            shaping,
                            wrapping,
                            ellipsis,
                            clip_bounds,
                        } => {
                            let transformation = Transformation::scale(viewport.scale_factor())
                                * item.transformation();
                            let clip = physical_clip(
                                *clip_bounds,
                                transformation,
                                layer.bounds,
                                viewport.scale_factor(),
                            );

                            with_clip(renderer, clip, |renderer| {
                                self.text.draw_cached(
                                    content,
                                    *bounds,
                                    *color,
                                    *size,
                                    *line_height,
                                    *font,
                                    *align_x,
                                    *align_y,
                                    *shaping,
                                    *wrapping,
                                    *ellipsis,
                                    renderer,
                                    transformation,
                                );
                            });
                        }
                        Text::Raw {
                            raw,
                            transformation,
                        } => {
                            let Some(snapshot) = &primitive.glyphs else {
                                continue;
                            };

                            let transformation =
                                Transformation::scale(viewport.scale_factor()) * *transformation;

                            let clip = physical_clip(
                                raw.clip_bounds,
                                transformation,
                                layer.bounds,
                                viewport.scale_factor(),
                            );

                            with_clip(renderer, clip, |renderer| {
                                self.text.draw_snapshot(
                                    snapshot,
                                    raw.position,
                                    raw.color,
                                    renderer,
                                    transformation,
                                );
                            });
                        }
                    }
                }
            }

            if layer_clip {
                renderer.pop_clip();
            }
        }

        self.text.trim_cache();
    }
}

/// What is left of a primitive clip after intersecting it with its layer.
#[derive(Debug, Clone, Copy)]
enum Clip {
    /// The primitive lies outside its layer: nothing will be visible.
    Empty,
    /// No clip path is needed; the layer clip (if any) already applies.
    Unbounded,
    /// Clip to this rectangle, in physical pixels.
    Bounded(Rectangle),
}

fn is_finite(rectangle: Rectangle) -> bool {
    rectangle.x.is_finite()
        && rectangle.y.is_finite()
        && rectangle.width.is_finite()
        && rectangle.height.is_finite()
}

/// Converts a primitive clip to physical pixels and clamps it to its layer.
///
/// Every text path goes through here, so a primitive without a clip cannot
/// silently escape the layer clip into a NaN clip path.
fn physical_clip(
    clip_bounds: Rectangle,
    transformation: Transformation,
    layer_bounds: Rectangle,
    scale: f32,
) -> Clip {
    // Layer bounds were transformed by Stack::push_clip. Only the
    // primitive's clip still needs the child transform (e.g. scroll offset).
    let clip = is_finite(clip_bounds)
        .then(|| clip_bounds * transformation)
        .filter(|clip| is_finite(*clip));
    let layer = is_finite(layer_bounds)
        .then(|| layer_bounds * scale)
        .filter(|clip| is_finite(*clip));
    match (clip, layer) {
        (Some(clip), Some(layer)) => clip.intersection(&layer).map_or(Clip::Empty, Clip::Bounded),
        (Some(clip), None) | (None, Some(clip)) => Clip::Bounded(clip),
        (None, None) => Clip::Unbounded,
    }
}

fn with_clip(
    renderer: &mut vello_cpu::RenderContext,
    clip: Clip,
    draw: impl FnOnce(&mut vello_cpu::RenderContext),
) {
    use vello_cpu::kurbo::Shape;

    match clip {
        Clip::Empty => {}
        Clip::Unbounded => draw(renderer),
        Clip::Bounded(clip) => {
            renderer.push_clip_path(&into_rect(clip).to_path(ACCURACY));
            draw(renderer);
            renderer.pop_clip();
        }
    }
}

fn into_color(Color { r, g, b, a }: Color) -> vello_cpu::color::AlphaColor<vello_cpu::color::Srgb> {
    vello_cpu::color::AlphaColor::<vello_cpu::color::Srgb>::new([b, g, r, a])
}

fn into_background(background: &Background, bounds: Rectangle) -> vello_cpu::PaintType {
    match background {
        Background::Color(color) => vello_cpu::PaintType::Solid(into_color(*color)),
        Background::Gradient(gradient) => vello_cpu::PaintType::Gradient(match gradient {
            Gradient::Linear(gradient) => {
                let (start, end) = bounds.chord(gradient.angle);

                vello_cpu::peniko::Gradient {
                    kind: vello_cpu::peniko::GradientKind::Linear(
                        vello_cpu::peniko::LinearGradientPosition::new(
                            (start.x, start.y),
                            (end.x, end.y),
                        ),
                    ),
                    stops: vello_cpu::peniko::ColorStops(
                        gradient
                            .stops
                            .into_iter()
                            .filter_map(|stop| {
                                let stop = stop?;

                                Some(vello_cpu::peniko::ColorStop {
                                    offset: stop.offset,
                                    color: vello_cpu::color::DynamicColor {
                                        cs: vello_cpu::color::ColorSpaceTag::Srgb,
                                        flags: vello_cpu::color::Flags::default(),
                                        components: [
                                            stop.color.b,
                                            stop.color.g,
                                            stop.color.r,
                                            stop.color.a,
                                        ],
                                    },
                                })
                            })
                            .collect(),
                    ),
                    ..vello_cpu::peniko::Gradient::default()
                }
            }
        }),
    }
}

fn into_rect(rectangle: Rectangle) -> vello_cpu::kurbo::Rect {
    vello_cpu::kurbo::Rect {
        x0: f64::from(rectangle.x),
        y0: f64::from(rectangle.y),
        x1: f64::from(rectangle.x + rectangle.width),
        y1: f64::from(rectangle.y + rectangle.height),
    }
}

fn into_rounded_rect(rectangle: Rectangle, radius: border::Radius) -> vello_cpu::kurbo::BezPath {
    use vello_cpu::kurbo::Shape;

    into_rect(rectangle)
        .to_rounded_rect((
            f64::from(radius.top_left),
            f64::from(radius.top_right),
            f64::from(radius.bottom_right),
            f64::from(radius.bottom_left),
        ))
        .to_path(ACCURACY)
}

impl core::Renderer for Renderer {
    fn start_layer(&mut self, bounds: Rectangle) {
        self.layers.push_clip(bounds);
    }

    fn end_layer(&mut self) {
        self.layers.pop_clip();
    }

    fn start_transformation(&mut self, transformation: Transformation) {
        self.layers.push_transformation(transformation);
    }

    fn end_transformation(&mut self) {
        self.layers.pop_transformation();
    }

    fn fill_quad(&mut self, quad: renderer::Quad, background: impl Into<Background>) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_quad(quad, background.into(), transformation);
    }

    fn allocate_image(
        &self,
        _handle: &image::Handle,
        _callback: impl FnOnce(Result<image::Allocation, image::Error>) + Send + 'static,
    ) {
        // TODO: Concurrency
        #[cfg(feature = "image")]
        _callback(self.raster.load(_handle));
    }

    fn hint(&mut self, scale: renderer::Scale) {
        self.scale = Some(scale);
    }

    fn scale(&self) -> Option<renderer::Scale> {
        self.scale
    }

    fn reset(&mut self, new_bounds: Rectangle) {
        self.window_radius = 0.;
        self.projections.get_mut().clear();
        self.layers.reset(new_bounds);
    }

    fn settings(&self) -> renderer::Settings {
        self.settings
    }
}

impl core::text::Renderer for Renderer {
    type Paragraph = Paragraph;
    type Editor = Editor;

    const ICON_FONT: Font = Font::new("Iced-Icons");
    const CHECKMARK_ICON: char = '\u{f00c}';
    const ARROW_DOWN_ICON: char = '\u{e800}';
    const ICED_LOGO: char = '\u{e801}';
    const SCROLL_UP_ICON: char = '\u{e802}';
    const SCROLL_DOWN_ICON: char = '\u{e803}';
    const SCROLL_LEFT_ICON: char = '\u{e804}';
    const SCROLL_RIGHT_ICON: char = '\u{e805}';

    fn fill_paragraph(
        &mut self,
        paragraph: &Self::Paragraph,
        position: core::Point,
        color: core::Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_paragraph(paragraph, position, color, clip_bounds, transformation);
    }

    fn fill_editor(
        &mut self,
        editor: &Self::Editor,
        position: core::Point,
        color: core::Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_editor(editor, position, color, clip_bounds, transformation);
    }

    fn fill_text(
        &mut self,
        text: core::Text<String>,
        position: core::Point,
        color: core::Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text(text, position, color, clip_bounds, transformation);
    }
}

impl graphics::text::Renderer for Renderer {
    fn fill_raw(&mut self, raw: crate::graphics::text::Raw) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text_raw(raw, transformation);
    }
}

#[cfg(feature = "geometry")]
impl graphics::geometry::Renderer for Renderer {
    type Geometry = geometry::Geometry;
    type Frame = geometry::Frame;

    fn new_frame(&self, bounds: Rectangle) -> Self::Frame {
        geometry::Frame::new(bounds)
    }

    fn draw_geometry(&mut self, geometry: Self::Geometry) {
        pub use geometry::Geometry;

        let (layer, transformation) = self.layers.current_mut();

        match geometry {
            Geometry::Live {
                primitives,
                images,
                text,
                clip_bounds,
            } => {
                layer.draw_primitive_group(primitives, clip_bounds, transformation);

                for image in images {
                    layer.draw_image(image, transformation);
                }

                layer.draw_text_group(text, clip_bounds, transformation);
            }
            Geometry::Cache(cache) => {
                layer.draw_primitive_cache(cache.primitives, cache.clip_bounds, transformation);

                for image in cache.images.iter() {
                    layer.draw_image(image.clone(), transformation);
                }

                layer.draw_text_cache(cache.text, cache.clip_bounds, transformation);
            }
        }
    }
}

#[cfg(feature = "image")]
impl image::Renderer for Renderer {
    type Handle = image::Handle;

    fn load_image(&self, handle: &image::Handle) -> Result<image::Allocation, image::Error> {
        self.raster.load(handle)
    }

    fn measure_image(&self, handle: &image::Handle) -> Option<core::Size<u32>> {
        self.raster.dimensions(handle)
    }

    fn draw_image(&mut self, image: core::Image, bounds: Rectangle, clip_bounds: Rectangle) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_raster(image, bounds, clip_bounds, transformation);
    }
}

#[cfg(feature = "svg")]
impl core::svg::Renderer for Renderer {
    fn measure_svg(&self, handle: &core::svg::Handle) -> core::Size<u32> {
        self.vector.viewport_dimensions(handle)
    }

    fn draw_svg(&mut self, svg: core::Svg, bounds: Rectangle, clip_bounds: Rectangle) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_svg(svg, bounds, clip_bounds, transformation);
    }
}

impl mesh::Renderer for Renderer {
    fn draw_mesh(&mut self, _mesh: mesh::Mesh) {
        log::warn!("iced_vello_cpu does not support drawing meshes");
    }

    fn draw_mesh_cache(&mut self, _cache: mesh::Cache) {
        log::warn!("iced_vello_cpu does not support drawing meshes");
    }
}

impl compositor::Default for Renderer {
    type Compositor = Compositor;
}

pub struct Compositor {
    context: softbuffer::Context<Box<dyn compositor::Display>>,
    settings: backend::Settings,
}

#[derive(Debug, Clone)]
struct Frame {
    background: Color,
    layers: Vec<layer::Layer>,
}

impl Frame {
    fn damage(&self, layers: &[layer::Layer]) -> Vec<Rectangle> {
        graphics::damage::diff(
            &self.layers,
            layers,
            // Everything drawn by an added or removed layer is clipped to these bounds.
            |layer| vec![layer.bounds],
            layer::Layer::damage,
        )
    }
}

// A frame may occupy up to 128 MiB of RGBA8 pixels (enough for 7680 × 4320).
// Vello 0.4 rounds its u16 coordinates up to tile boundaries.
const MAX_FRAME_EDGE: u32 = 16_384;
const MAX_FRAME_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameSize {
    width: NonZeroU16,
    height: NonZeroU16,
    bytes: usize,
}

impl FrameSize {
    fn new(size: Size<u32>) -> Option<Self> {
        if size.width > MAX_FRAME_EDGE || size.height > MAX_FRAME_EDGE {
            return None;
        }

        let width = NonZeroU16::new(u16::try_from(size.width).ok()?)?;
        let height = NonZeroU16::new(u16::try_from(size.height).ok()?)?;
        let bytes = usize::from(width.get())
            .checked_mul(usize::from(height.get()))?
            .checked_mul(4)?;

        (bytes <= MAX_FRAME_BYTES).then_some(Self {
            width,
            height,
            bytes,
        })
    }

    fn pixmap(self, buffer: &mut [u8]) -> Option<vello_cpu::PixmapMut<'_>> {
        vello_cpu::PixmapMut::new(self.width.get(), self.height.get(), buffer)
    }
}

pub struct Surface {
    supports_alpha: bool,
    physical_radius: f32,
    window: softbuffer::Surface<Box<dyn compositor::Display>, Box<dyn compositor::Window>>,
    size: Option<FrameSize>,
    renderer: vello_cpu::RenderContext,
    resources: vello_cpu::Resources,
    /// The frames drawn into the back buffers, indexed by buffer age.
    frames: VecDeque<Frame>,
    /// The maximum buffer age seen so far; the history is truncated to this bound.
    max_age: u8,
}

impl graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn new(
        settings: backend::Settings,
        display: impl compositor::Display + Clone,
        _compatible_window: impl compositor::Window + Clone,
        _shell: Shell,
    ) -> Result<Self, backend::Error> {
        if !settings.backend.is_software() && !settings.backend.matches("vello-cpu") {
            return Err(backend::Error::GraphicsAdapterNotFound {
                backend: "vello-cpu",
                reason: backend::Reason::DidNotMatch {
                    preferred_backend: settings.backend,
                },
            });
        }

        #[allow(unsafe_code)]
        let context =
            softbuffer::Context::new(Box::new(display) as _).expect("Create softbuffer context");

        Ok(Self { context, settings })
    }

    fn create_renderer(&self, settings: renderer::Settings) -> Renderer {
        Renderer::new(settings)
    }

    fn create_surface(
        &mut self,
        window: impl compositor::Window + Clone,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        use core::window::raw_window_handle::RawWindowHandle;
        // Softbuffer 0.4 presents XRGB on Wayland and skips the alpha byte
        // in CoreGraphics. Do not multiply RGB on those opaque surfaces.
        let supports_alpha = matches!(
            window.window_handle().map(|handle| handle.as_raw()),
            Ok(RawWindowHandle::Win32(_) | RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_))
        );
        let window = softbuffer::Surface::new(&self.context, Box::new(window.clone()) as _)
            .expect("Create softbuffer surface for window");

        let mut surface = Surface {
            supports_alpha,
            physical_radius: 0.,
            window,
            size: None,
            renderer: vello_cpu::RenderContext::new(1, 1),
            resources: vello_cpu::Resources::new(),
            frames: VecDeque::new(),
            max_age: 0,
        };

        self.configure_surface(&mut surface, width, height);
        surface
    }

    fn configure_surface(&mut self, surface: &mut Self::Surface, width: u32, height: u32) {
        let Some(size) = FrameSize::new(Size::new(width, height)) else {
            return;
        };

        // The back buffers are reallocated, so all frame history is invalid.
        surface.frames.clear();
        surface.max_age = 0;
        surface.size = None;
        if let Err(error) = surface.window.resize(size.width.into(), size.height.into()) {
            log::warn!("Could not resize the Vello surface: {error}");
            return;
        }

        surface.renderer = vello_cpu::RenderContext::new(size.width.get(), size.height.get());
        surface.size = Some(size);
    }

    fn information(&self) -> compositor::Information {
        compositor::Information {
            adapter: String::from("CPU"),
            backend: String::from("vello-cpu"),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &iced_graphics::Viewport,
        background_color: core::Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        let Some(size) = FrameSize::new(viewport.physical_size()) else {
            // Iced waits for the next window event instead of retrying an unusable size.
            return Err(compositor::SurfaceError::Occluded);
        };
        if surface.size != Some(size) {
            return Err(compositor::SurfaceError::Outdated);
        }

        let radius = if surface.supports_alpha {
            renderer.window_radius * viewport.scale_factor()
        } else {
            0.
        };
        if radius != surface.physical_radius {
            surface.physical_radius = radius;
            surface.frames.clear();
        }
        let mut buffer = surface
            .window
            .buffer_mut()
            .map_err(|_| compositor::SurfaceError::Lost)?;
        let age = buffer.age();
        let pixmap = size
            .pixmap(bytemuck::cast_slice_mut(&mut buffer))
            .ok_or(compositor::SurfaceError::Outdated)?;

        if background_color.a < 1.0 || !renderer.projections.borrow().is_empty() {
            // Transparent or projected window: incremental rendering can't preserve
            // history, so render the whole scene and present it in full.
            surface.frames.clear();

            draw_to_buffer(
                renderer,
                &mut surface.renderer,
                &mut surface.resources,
                viewport,
                background_color,
                pixmap,
                &[],
            );

            renderer.project(&mut buffer, viewport, background_color);
            round_window(
                bytemuck::cast_slice_mut(&mut buffer),
                size,
                radius,
                &[],
                Alpha::Premultiplied,
            );
            on_pre_present();
            return buffer.present().map_err(|_| compositor::SurfaceError::Lost);
        }

        let old_frame = {
            surface.max_age = surface.max_age.max(age);
            surface.frames.truncate(surface.max_age as usize);

            if age > 0 {
                surface.frames.get(age as usize - 1)
            } else {
                None
            }
        };

        let damage = old_frame
            .and_then(|last_frame| {
                (last_frame.background == background_color)
                    .then(|| last_frame.damage(renderer.layers()))
            })
            .unwrap_or_else(|| vec![Rectangle::with_size(viewport.logical_size())]);

        let buffer_damage = if damage.is_empty() {
            vec![]
        } else {
            physical_damage(damage, viewport).collect()
        };

        // Softbuffer's Win32 age describes its retained DIB, not the window
        // surface. Showing an occluded or hidden HWND can invalidate the whole
        // client area even when the DIB is unchanged. Blit it in full on every
        // paint request just as the pinned TinySkia compositor does.
        let full_present = cfg!(target_os = "windows");
        let screen_damage = if full_present || age <= 1 {
            None
        } else {
            let damage = surface
                .frames
                .front()
                .and_then(|current_frame| {
                    (current_frame.background == background_color)
                        .then(|| current_frame.damage(renderer.layers()))
                })
                .unwrap_or_else(|| vec![Rectangle::with_size(viewport.logical_size())]);

            Some(physical_damage(damage, viewport).collect())
        };

        if !full_present && screen_damage.as_ref().unwrap_or(&buffer_damage).is_empty() {
            return Ok(());
        }

        surface.frames.push_front(Frame {
            background: background_color,
            layers: renderer.layers().to_vec(),
        });

        if !buffer_damage.is_empty() {
            draw_to_buffer(
                renderer,
                &mut surface.renderer,
                &mut surface.resources,
                viewport,
                background_color,
                pixmap,
                &buffer_damage,
            );
            round_window(
                bytemuck::cast_slice_mut(&mut buffer),
                size,
                radius,
                &buffer_damage,
                Alpha::Premultiplied,
            );
        }

        on_pre_present();
        let result = if full_present {
            buffer.present()
        } else {
            buffer.present_with_damage(&screen_damage.unwrap_or(buffer_damage))
        };
        result.map_err(|_| compositor::SurfaceError::Lost)
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &iced_graphics::Viewport,
        background_color: core::Color,
    ) -> Vec<u8> {
        screenshot(renderer, viewport, background_color)
    }
}

impl renderer::Headless for Renderer {
    async fn new(settings: renderer::Settings, backend: Option<&str>) -> Option<Self>
    where
        Self: Sized,
    {
        if backend.is_some_and(|backend| !["vello-cpu", "vello_cpu", "software"].contains(&backend))
        {
            return None;
        }

        Some(Self::new(settings))
    }

    fn name(&self) -> String {
        "vello_cpu".to_owned()
    }

    fn screenshot(
        &mut self,
        size: core::Size<u32>,
        scale_factor: f32,
        background_color: core::Color,
    ) -> Vec<u8> {
        if size.width == 0 || size.height == 0 {
            return Vec::new();
        }
        screenshot(
            self,
            &Viewport::with_physical_size(
                size,
                renderer::Scale {
                    window: 1.0,
                    application: scale_factor,
                },
            ),
            background_color,
        )
    }
}

#[derive(Clone, Copy)]
enum Alpha {
    Straight,
    Premultiplied,
}

/// Apply one symmetric coverage mask after the last layer. Only repaint pixels
/// touched this frame, so an idle corner never accumulates alpha loss.
fn round_window(
    buffer: &mut [u8],
    size: FrameSize,
    radius: f32,
    damage: &[softbuffer::Rect],
    alpha: Alpha,
) {
    let w = usize::from(size.width.get());
    let h = usize::from(size.height.get());
    let radius = radius.min((w.min(h) / 2) as f32);
    let extent = radius.ceil() as usize;
    if extent == 0 {
        return;
    }
    let dirty = |x: usize, y: usize| {
        damage.is_empty()
            || damage.iter().any(|d| {
                (x as u32).wrapping_sub(d.x) < d.width.get()
                    && (y as u32).wrapping_sub(d.y) < d.height.get()
            })
    };
    for y in 0..extent {
        for x in 0..extent {
            let dx = radius - x as f32;
            let dy = radius - y as f32;
            // Compare the outer and inner pixel corners first. Only the arc
            // itself needs subpixel integration.
            if dx * dx + dy * dy <= radius * radius {
                break;
            }
            let inner = (dx - 1.).max(0.).powi(2) + (dy - 1.).max(0.).powi(2);
            let coverage = if inner >= radius * radius {
                0
            } else {
                let mut sum = 0.;
                for sample in 0..8 {
                    let offset = (dx - (sample as f32 + 0.5) / 8.).max(0.);
                    let height = (radius * radius - offset * offset).max(0.).sqrt();
                    sum += (height - dy + 1.).clamp(0., 1.);
                }
                (sum * (255. / 8.)).round() as u16
            };
            for (px, py) in [
                (x, y),
                (w - 1 - x, y),
                (x, h - 1 - y),
                (w - 1 - x, h - 1 - y),
            ] {
                if !dirty(px, py) {
                    continue;
                }
                let start = (py * w + px) * 4;
                let first = match alpha {
                    Alpha::Straight => 3,
                    Alpha::Premultiplied => 0,
                };
                for channel in &mut buffer[start + first..start + 4] {
                    *channel = ((u16::from(*channel) * coverage + 127) / 255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn window_coverage_is_premultiplied_once_even_with_overlapping_damage() {
    let size = FrameSize::new(Size::new(65, 41)).unwrap();
    let mut pixels = [255, 128, 64, 255].repeat(size.bytes / 4);
    let mut reference = pixels.clone();
    round_window(&mut reference, size, 12.5, &[], Alpha::Premultiplied);
    assert_eq!(&reference[..4], &[0; 4]);
    let mut intermediate = false;
    for pixel in reference.as_chunks::<4>().0 {
        assert_eq!(pixel[0], pixel[3]);
        assert!(pixel[1] <= pixel[3] && pixel[2] <= pixel[3]);
        intermediate |= (1..255).contains(&pixel[3]);
    }
    assert!(intermediate);
    let rect = softbuffer::Rect {
        x: 0,
        y: 0,
        width: 13.try_into().unwrap(),
        height: 13.try_into().unwrap(),
    };
    for y in 0..13 {
        let rest = (65 * y + 13) * 4..(65 * y + 65) * 4;
        pixels[rest.clone()].copy_from_slice(&reference[rest]);
    }
    pixels[13 * 65 * 4..].copy_from_slice(&reference[13 * 65 * 4..]);
    round_window(&mut pixels, size, 12.5, &[rect, rect], Alpha::Premultiplied);
    assert_eq!(pixels, reference);
}

/// Draws the scene into `buffer`. Damage rectangles are in physical pixels.
/// An empty damage slice requests a full redraw.
fn draw_to_buffer(
    renderer: &mut Renderer,
    vello: &mut vello_cpu::RenderContext,
    resources: &mut vello_cpu::Resources,
    viewport: &Viewport,
    background_color: Color,
    pixmap: vello_cpu::PixmapMut<'_>,
    damage: &[softbuffer::Rect],
) {
    use vello_cpu::kurbo::Shape;

    vello.reset();

    if !damage.is_empty() {
        let mut clip = vello_cpu::kurbo::BezPath::new();

        for region in damage {
            clip.extend(
                vello_cpu::kurbo::Rect {
                    x0: f64::from(region.x),
                    y0: f64::from(region.y),
                    x1: f64::from(region.x + u32::from(region.width)),
                    y1: f64::from(region.y + u32::from(region.height)),
                }
                .to_path(ACCURACY),
            );
        }

        vello.push_clip_path(&clip);
    }

    let scale = vello_cpu::kurbo::Affine::scale(f64::from(viewport.scale_factor()));
    vello.set_transform(scale);

    renderer.draw(vello, viewport, background_color);

    if !damage.is_empty() {
        vello.pop_clip();
    }
    vello.flush();

    // Renderer::draw paints the opaque background inside the integer damage
    // clip before painting shadows. SrcOver preserves the pixels outside it.
    if damage.is_empty() {
        vello.render(pixmap, resources);
    } else {
        vello.render_with(
            pixmap,
            resources,
            vello_cpu::RasterizerSettings {
                target_init: vello_cpu::TargetInit::SrcOver,
                ..Default::default()
            },
        );
    }
}

fn physical_damage(
    damage: Vec<Rectangle>,
    viewport: &Viewport,
) -> impl Iterator<Item = softbuffer::Rect> {
    let scale = viewport.scale_factor();
    let physical_bounds = Rectangle::with_size(Size::new(
        viewport.physical_width() as f32,
        viewport.physical_height() as f32,
    ));
    let to_rect = |rectangle: Rectangle<u32>| {
        Some(softbuffer::Rect {
            x: rectangle.x,
            y: rectangle.y,
            width: NonZeroU32::new(rectangle.width)?,
            height: NonZeroU32::new(rectangle.height)?,
        })
    };

    graphics::damage::group(damage, Rectangle::with_size(viewport.logical_size()))
        .into_iter()
        .map(move |region| region * scale)
        .filter_map(move |region| region.expand(2).intersection(&physical_bounds))
        .filter_map(Rectangle::snap)
        .filter_map(to_rect)
}

fn screenshot(renderer: &mut Renderer, viewport: &Viewport, background_color: Color) -> Vec<u8> {
    // Iced returns pixels only, so an empty buffer signals an unavailable capture.
    let Some(size) = FrameSize::new(viewport.physical_size()) else {
        return Vec::new();
    };
    let mut screenshot = Vec::new();
    if screenshot.try_reserve_exact(size.bytes).is_err() {
        return screenshot;
    }
    screenshot.resize(size.bytes, 0);
    let Some(pixmap) = size.pixmap(&mut screenshot) else {
        return Vec::new();
    };

    let mut vello = vello_cpu::RenderContext::new(size.width.get(), size.height.get());
    draw_to_buffer(
        renderer,
        &mut vello,
        &mut vello_cpu::Resources::new(),
        viewport,
        background_color,
        pixmap,
        &[],
    );

    if !renderer.projections.borrow().is_empty() {
        renderer.project(
            bytemuck::cast_slice_mut(&mut screenshot),
            viewport,
            background_color,
        );
    }
    round_window(
        &mut screenshot,
        size,
        renderer.window_radius * viewport.scale_factor(),
        &[],
        Alpha::Straight,
    );
    for pixel in screenshot.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }

    screenshot
}

#[cfg(test)]
mod frame_size {
    use super::*;

    #[test]
    fn limits_allow_8k_and_reject_frames_above_the_byte_budget() {
        assert_eq!(
            FrameSize::new(Size::new(7680, 4320)).unwrap().bytes,
            132_710_400
        );
        assert_eq!(
            FrameSize::new(Size::new(8192, 4096)).unwrap().bytes,
            MAX_FRAME_BYTES
        );
        assert!(FrameSize::new(Size::new(8192, 4097)).is_none());
        assert!(FrameSize::new(Size::new(MAX_FRAME_EDGE, MAX_FRAME_EDGE)).is_none());
    }

    #[test]
    fn headless_screenshot_skips_zero_and_oversized_frames() {
        use renderer::Headless;

        let mut renderer = Renderer::new(renderer::Settings::default());
        for (width, height) in [
            (0, 100),
            (100, 0),
            (MAX_FRAME_EDGE + 1, 1),
            (1, u32::from(u16::MAX)),
            (1 + u32::from(u16::MAX), 1),
            (32_768, 32_768),
            (u32::MAX, u32::MAX),
        ] {
            assert!(
                renderer
                    .screenshot(Size::new(width, height), 1.0, Color::BLACK)
                    .is_empty(),
                "unexpected pixels for {width} × {height}"
            );
        }
        assert_eq!(
            renderer.screenshot(Size::new(2, 2), 1.0, Color::BLACK),
            [0, 0, 0, 255].repeat(4)
        );
    }
}

#[cfg(test)]
mod damage_clip {
    use super::*;
    use iced_graphics::core::Renderer as _;
    use iced_graphics::core::renderer::Quad;

    fn scene() -> Renderer {
        let mut renderer = Renderer::new(renderer::Settings::default());

        renderer.start_layer(Rectangle {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        });

        // Red quad, top-left.
        renderer.fill_quad(
            Quad {
                bounds: Rectangle {
                    x: 10.0,
                    y: 10.0,
                    width: 30.0,
                    height: 30.0,
                },
                ..Default::default()
            },
            Background::Color(Color::from_rgb(1.0, 0.0, 0.0)),
        );

        // Green quad, bottom-right.
        renderer.fill_quad(
            Quad {
                bounds: Rectangle {
                    x: 60.0,
                    y: 60.0,
                    width: 30.0,
                    height: 30.0,
                },
                ..Default::default()
            },
            Background::Color(Color::from_rgb(0.0, 1.0, 0.0)),
        );

        renderer.end_layer();
        renderer
    }

    fn pixel(buffer: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) as usize) * 4;
        [buffer[i], buffer[i + 1], buffer[i + 2], buffer[i + 3]]
    }

    fn assert_incremental(scale: f32) {
        let physical = (100.0 * scale) as u32;
        let viewport = Viewport::with_physical_size(
            Size::new(physical, physical),
            renderer::Scale {
                window: 1.0,
                application: scale,
            },
        );
        let background = Color::from_rgb(0.1, 0.1, 0.1);

        let size = FrameSize::new(viewport.physical_size()).unwrap();
        let mut vello = vello_cpu::RenderContext::new(size.width.get(), size.height.get());

        // Full render (ground truth).
        let mut full = vec![0; size.bytes];
        draw_to_buffer(
            &mut scene(),
            &mut vello,
            &mut vello_cpu::Resources::new(),
            &viewport,
            background,
            size.pixmap(&mut full).unwrap(),
            &[],
        );

        // Back buffer holding a distinct previous frame.
        let mut back = vec![0; size.bytes];
        for chunk in back.as_chunks_mut::<4>().0 {
            *chunk = [0, 0, 255, 255];
        }

        // Incrementally render the region around the red quad. The damage is
        // specified in logical coordinates and converted to the physical rects
        // that `draw_to_buffer` clips to (via the same helper `present()` uses).
        let damage = vec![Rectangle {
            x: 5.0,
            y: 5.0,
            width: 50.0,
            height: 50.0,
        }];
        let regions: Vec<_> = physical_damage(damage, &viewport).collect();

        draw_to_buffer(
            &mut scene(),
            &mut vello,
            &mut vello_cpu::Resources::new(),
            &viewport,
            background,
            size.pixmap(&mut back).unwrap(),
            &regions,
        );

        // Sample points, in physical coordinates.
        let red_center = (30.0 * scale) as u32; // inside the red quad
        let background_point = (8.0 * scale) as u32; // inside the clip, plain background
        let green_center = (75.0 * scale) as u32; // inside the green quad

        // The damaged region matches a full render.
        assert_eq!(
            pixel(&back, physical, red_center, red_center),
            pixel(&full, physical, red_center, red_center)
        );
        assert_eq!(
            pixel(&back, physical, background_point, background_point),
            pixel(&full, physical, background_point, background_point)
        );

        // The undamaged region (green quad) keeps the previous content.
        assert_eq!(
            pixel(&back, physical, green_center, green_center),
            [0, 0, 255, 255]
        );
    }

    #[test]
    fn incremental_render_preserves_undamaged_pixels() {
        assert_incremental(1.0);
        assert_incremental(2.0);
    }

    #[test]
    fn moved_and_removed_shadow_matches_full_frames() {
        let viewport = Viewport::with_physical_size(
            Size::new(300, 240),
            renderer::Scale {
                window: 1.25,
                application: 1.0,
            },
        );
        let width = viewport.physical_width();
        let background = Color::from_rgb(0.7, 0.72, 0.75);
        let size = FrameSize::new(viewport.physical_size()).unwrap();
        let mut vello = vello_cpu::RenderContext::new(size.width.get(), size.height.get());
        let mut resources = vello_cpu::Resources::new();
        let mut renderer = Renderer::new(renderer::Settings::default());
        let mut back = vec![0; size.bytes];
        let mut full = back.clone();
        let mut last_frame: Option<Frame> = None;
        let hover_damage: Vec<_> = physical_damage(
            vec![Rectangle {
                x: 36.0,
                y: 48.0,
                width: 29.0,
                height: 42.0,
            }],
            &viewport,
        )
        .collect();

        for panel in [Some((57.5, 62.0)), Some((122.0, 74.5)), None] {
            renderer.reset(Rectangle::with_size(viewport.logical_size()));
            if let Some((x, y)) = panel {
                renderer.start_layer(Rectangle {
                    x: 30.5,
                    y: 32.5,
                    width: 188.0,
                    height: 132.0,
                });
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle {
                            x,
                            y,
                            width: 52.0,
                            height: 40.0,
                        },
                        border: border::rounded(6).width(1).color(Color::BLACK),
                        shadow: core::Shadow {
                            color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
                            offset: core::Vector::new(4.0, 8.0),
                            blur_radius: 18.0,
                        },
                        ..Quad::default()
                    },
                    Color::WHITE,
                );
                renderer.end_layer();
            }

            let layers = renderer.layers();
            let damage: Vec<_> = last_frame
                .as_ref()
                .map(|frame| physical_damage(frame.damage(layers), &viewport).collect())
                .unwrap_or_default();
            last_frame = Some(Frame {
                background,
                layers: layers.to_vec(),
            });

            draw_to_buffer(
                &mut renderer,
                &mut vello,
                &mut resources,
                &viewport,
                background,
                size.pixmap(&mut back).unwrap(),
                &damage,
            );
            for _ in 0..8 {
                draw_to_buffer(
                    &mut renderer,
                    &mut vello,
                    &mut resources,
                    &viewport,
                    background,
                    size.pixmap(&mut back).unwrap(),
                    &hover_damage,
                );
            }
            draw_to_buffer(
                &mut renderer,
                &mut vello,
                &mut resources,
                &viewport,
                background,
                size.pixmap(&mut full).unwrap(),
                &[],
            );

            if panel == Some((57.5, 62.0)) {
                let outside_clip = pixel(&full, width, 30, 102);
                let inside_shadow = pixel(&full, width, 65, 102);
                assert!(
                    inside_shadow[0] < outside_clip[0],
                    "expected a visible shadow"
                );
            }
            assert_eq!(
                back.chunks_exact(4)
                    .zip(full.chunks_exact(4))
                    .position(|(a, b)| a != b),
                None,
                "incremental frame diverged after drawing panel {panel:?}"
            );
        }
    }

    #[test]
    fn physical_damage_scales_clamps_and_drops() {
        // 100x100 physical at scale 2.0 => 50x50 logical.
        let viewport = Viewport::with_physical_size(
            Size::new(100, 100),
            renderer::Scale {
                window: 1.0,
                application: 2.0,
            },
        );

        fn as_tuple(rects: impl Iterator<Item = softbuffer::Rect>) -> Vec<(u32, u32, u32, u32)> {
            rects
                .map(|r| (r.x, r.y, r.width.get(), r.height.get()))
                .collect()
        }

        // Scaled then expanded by the 2px margin: (10,10,20,20)*2 = (20,20,40,40),
        // expanded to (18,18,44,44).
        let damage = vec![Rectangle {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        }];
        assert_eq!(
            as_tuple(physical_damage(damage, &viewport)),
            vec![(18, 18, 44, 44)]
        );

        // Clamped at the top-left (the expand pushes it negative; the clipped
        // part is dropped, so the width shrinks accordingly).
        let damage = vec![Rectangle {
            x: 0.0,
            y: 0.0,
            width: 5.0,
            height: 5.0,
        }];
        assert_eq!(
            as_tuple(physical_damage(damage, &viewport)),
            vec![(0, 0, 12, 12)]
        );

        // Clamped at the bottom-right (extends past the viewport).
        let damage = vec![Rectangle {
            x: 45.0,
            y: 45.0,
            width: 20.0,
            height: 20.0,
        }];
        assert_eq!(
            as_tuple(physical_damage(damage, &viewport)),
            vec![(88, 88, 12, 12)]
        );

        // Entirely outside the viewport => dropped (zero area after clamping).
        let damage = vec![Rectangle {
            x: 55.0,
            y: 55.0,
            width: 10.0,
            height: 10.0,
        }];
        assert_eq!(physical_damage(damage, &viewport).count(), 0);
    }

    #[test]
    fn physical_damage_uses_the_actual_height_on_portrait_surfaces() {
        let viewport = Viewport::with_physical_size(
            Size::new(100, 160),
            renderer::Scale {
                window: 2.0,
                application: 1.0,
            },
        );
        let mut damage = physical_damage(
            vec![Rectangle {
                x: 5.0,
                y: 75.0,
                width: 10.0,
                height: 10.0,
            }],
            &viewport,
        );
        let rect = damage.next().unwrap();
        assert_eq!(
            (rect.x, rect.y, rect.width.get(), rect.height.get()),
            (8, 148, 24, 12)
        );
        assert!(damage.next().is_none());
    }
}

#[cfg(test)]
mod text_ink {
    use super::*;
    use crate::core::Pixels;
    use crate::core::alignment;
    use crate::core::renderer::Quad;
    use crate::core::renderer::Renderer as _;
    use crate::core::text::Renderer as _;
    use crate::core::text::editor::Editor as _;
    use crate::core::text::parser::PlainText;
    use crate::core::text::{Alignment, Ellipsis, LineHeight, Paragraph as _, Shaping, Wrapping};
    use crate::graphics::text::Editor as TextEditor;

    const WIDTH: u16 = 200;
    const HEIGHT: u16 = 64;
    const EDITOR_BOUNDS: Size = Size {
        width: 138.0,
        height: 492.4,
    };
    const TEXT_BOUNDS: Rectangle = Rectangle {
        x: 8.0,
        y: 8.0,
        width: 138.0,
        height: 20.3,
    };

    fn viewport() -> Viewport {
        Viewport::with_physical_size(
            Size::new(u32::from(WIDTH), u32::from(HEIGHT)),
            renderer::Scale {
                window: 1.0,
                application: 1.0,
            },
        )
    }

    fn editor(value: &str) -> TextEditor {
        let mut editor = TextEditor::with_text(value);

        editor.update(
            EDITOR_BOUNDS,
            Font::default(),
            Pixels(16.0),
            LineHeight::default(),
            Wrapping::WordOrGlyph,
            Alignment::Left,
            None,
            &mut PlainText,
        );

        editor
    }

    fn paragraph(value: &str) -> crate::graphics::text::Paragraph {
        crate::graphics::text::Paragraph::with_text(crate::core::Text {
            content: value,
            bounds: TEXT_BOUNDS.size(),
            size: Pixels(16.0),
            line_height: LineHeight::default(),
            font: Font::default(),
            align_x: Alignment::Left,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::WordOrGlyph,
            ellipsis: Ellipsis::None,
            hint_factor: None,
        })
    }

    fn begin(renderer: &mut Renderer, background: Color) {
        renderer.reset(Rectangle::with_size(Size::new(
            f32::from(WIDTH),
            f32::from(HEIGHT),
        )));
        renderer.start_layer(Rectangle::with_size(Size::new(
            f32::from(WIDTH),
            f32::from(HEIGHT),
        )));
        renderer.fill_quad(
            Quad {
                bounds: Rectangle::with_size(Size::new(f32::from(WIDTH), f32::from(HEIGHT))),
                ..Default::default()
            },
            background,
        );
    }

    fn frame(renderer: &mut Renderer, editor: &TextEditor, color: Color) {
        begin(renderer, Color::WHITE);
        renderer.fill_editor(editor, TEXT_BOUNDS.position(), color, TEXT_BOUNDS);
        renderer.end_layer();
    }

    fn ink(buffer: &[u8], area: Rectangle) -> usize {
        ink_where(buffer, area, |pixel| {
            pixel.iter().all(|channel| *channel < 200)
        })
    }

    fn ink_where(buffer: &[u8], area: Rectangle, predicate: impl Fn(&[u8]) -> bool) -> usize {
        let mut count = 0;

        for y in area.y as u32..(area.y + area.height) as u32 {
            for x in area.x as u32..(area.x + area.width) as u32 {
                let i = ((y * u32::from(WIDTH) + x) as usize) * 4;

                if predicate(&[buffer[i], buffer[i + 1], buffer[i + 2]]) {
                    count += 1;
                }
            }
        }

        count
    }

    fn ink_rows(buffer: &[u8], area: Rectangle) -> (u32, u32) {
        let mut first = u32::MAX;
        let mut last = 0;

        for y in area.y as u32..(area.y + area.height) as u32 {
            for x in area.x as u32..(area.x + area.width) as u32 {
                let i = ((y * u32::from(WIDTH) + x) as usize) * 4;

                if [buffer[i], buffer[i + 1], buffer[i + 2]]
                    .iter()
                    .all(|channel| *channel < 200)
                {
                    first = first.min(y);
                    last = last.max(y);
                }
            }
        }

        (first, last)
    }

    #[test]
    fn paragraph_text_produces_pixels() {
        let mut renderer = Renderer::new(renderer::Settings::default());
        let paragraph = paragraph("300");

        begin(&mut renderer, Color::WHITE);
        renderer.fill_paragraph(
            &paragraph,
            TEXT_BOUNDS.position(),
            Color::BLACK,
            TEXT_BOUNDS,
        );
        renderer.end_layer();

        let buffer = screenshot(&mut renderer, &viewport(), Color::WHITE);

        assert!(
            ink(&buffer, TEXT_BOUNDS) > 0,
            "paragraph text produced no pixels"
        );
    }

    #[test]
    fn editor_text_produces_pixels() {
        let mut renderer = Renderer::new(renderer::Settings::default());
        let editor = editor("300");

        frame(&mut renderer, &editor, Color::BLACK);

        let buffer = screenshot(&mut renderer, &viewport(), Color::WHITE);

        assert!(
            ink(&buffer, TEXT_BOUNDS) > 0,
            "editor text produced no pixels"
        );
    }

    /// The compositor re-renders retained layers to answer screenshot requests.
    /// That render can happen after the widget has replaced the `Arc` behind the
    /// `editor::Weak`, so the recorded primitive must stay renderable on its own.
    #[test]
    fn editor_text_survives_a_dropped_widget() {
        let mut renderer = Renderer::new(renderer::Settings::default());

        {
            let editor = editor("300");
            frame(&mut renderer, &editor, Color::BLACK);
        }

        let buffer = screenshot(&mut renderer, &viewport(), Color::WHITE);

        assert!(
            ink(&buffer, TEXT_BOUNDS) > 0,
            "editor text disappeared once the widget was dropped"
        );
    }

    #[test]
    fn editor_text_stays_inside_its_line_box() {
        let mut renderer = Renderer::new(renderer::Settings::default());
        let editor = editor("300");

        frame(&mut renderer, &editor, Color::BLACK);

        let buffer = screenshot(&mut renderer, &viewport(), Color::WHITE);
        let (first, last) = ink_rows(&buffer, TEXT_BOUNDS);

        assert!(first != u32::MAX, "editor text produced no pixels");
        assert!(
            first >= TEXT_BOUNDS.y as u32 && last < (TEXT_BOUNDS.y + TEXT_BOUNDS.height) as u32,
            "editor glyphs left their line box: rows {first}..={last}"
        );
    }

    #[test]
    fn translucent_text_is_translucent() {
        let mut renderer = Renderer::new(renderer::Settings::default());
        let editor = editor("300");
        let translucent_bounds = Rectangle {
            y: TEXT_BOUNDS.y + 30.0,
            ..TEXT_BOUNDS
        };

        // The same glyphs are painted opaque first, so a glyph cache that keyed
        // without alpha would reuse the opaque bitmap for the translucent copy.
        begin(&mut renderer, Color::WHITE);
        renderer.fill_editor(&editor, TEXT_BOUNDS.position(), Color::BLACK, TEXT_BOUNDS);
        renderer.fill_editor(
            &editor,
            translucent_bounds.position(),
            Color::from_rgba(0.0, 0.0, 0.0, 0.5),
            translucent_bounds,
        );
        renderer.end_layer();

        let buffer = screenshot(&mut renderer, &viewport(), Color::WHITE);

        let opaque = darkest(&buffer, TEXT_BOUNDS);
        let translucent = darkest(&buffer, translucent_bounds);

        assert!(opaque < 40, "opaque text should be opaque, got {opaque}");
        assert!(
            (110..=145).contains(&translucent),
            "half transparent text over white should land near 127, got {translucent}"
        );
    }

    fn darkest(buffer: &[u8], area: Rectangle) -> u8 {
        let mut darkest = 255;

        for y in area.y as u32..(area.y + area.height) as u32 {
            for x in area.x as u32..(area.x + area.width) as u32 {
                let i = ((y * u32::from(WIDTH) + x) as usize) * 4;

                darkest = darkest.min(buffer[i]);
            }
        }

        darkest
    }

    #[test]
    fn editor_damage_tracks_content() {
        let mut renderer = Renderer::new(renderer::Settings::default());
        let background = Color::WHITE;

        let first = editor("60");
        frame(&mut renderer, &first, Color::BLACK);
        let previous = Frame {
            background,
            layers: renderer.layers().to_vec(),
        };

        // A rebuilt widget with the same value is not a visual change.
        let same = editor("60");
        frame(&mut renderer, &same, Color::BLACK);
        let current = renderer.layers().to_vec();

        assert!(
            previous.damage(&current).is_empty(),
            "an unchanged editor should not damage anything"
        );

        // A new value must repaint the editor.
        let changed = editor("600");
        frame(&mut renderer, &changed, Color::BLACK);

        let damage = previous.damage(renderer.layers());

        assert!(
            damage
                .iter()
                .any(|region| region.intersection(&TEXT_BOUNDS).is_some()),
            "a changed editor value did not damage its region: {damage:?}"
        );
    }
}
