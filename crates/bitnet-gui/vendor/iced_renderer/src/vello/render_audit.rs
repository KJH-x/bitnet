//! Pixel-level audit of the Vello CPU adapter.
//!
//! Every test renders a known scene and inspects the produced buffer, so a
//! defect that silently drops, clips or shifts a primitive shows up as missing
//! or misplaced pixels instead of as a compile-time contract.

use super::layer;
use super::{screenshot, Renderer};
use crate::core::renderer::Quad;
use crate::core::renderer::Renderer as _;
use crate::core::text::editor::Editor as _;
use crate::core::text::Renderer as _;
use crate::core::text::{Alignment, Ellipsis, LineHeight, Paragraph as _, Shaping, Wrapping};
use crate::core::widget::operation::Focusable as _;
use crate::core::{
    alignment, border, Background, Color, Font, Pixels, Point, Rectangle, Size, Transformation,
};
use crate::graphics::text::cosmic_text;
use crate::graphics::text::Editor as TextEditor;
use crate::graphics::text::Paragraph as TextParagraph;
use crate::graphics::{self, Viewport};

const WIDTH: u16 = 160;
const HEIGHT: u16 = 100;

const TEXT_BOUNDS: Rectangle = Rectangle {
    x: 8.0,
    y: 8.0,
    width: 138.0,
    height: 20.3,
};

const SECOND_TEXT_BOUNDS: Rectangle = Rectangle {
    x: 8.0,
    y: 40.0,
    width: 138.0,
    height: 20.3,
};

fn screen() -> Rectangle {
    Rectangle::with_size(Size::new(f32::from(WIDTH), f32::from(HEIGHT)))
}

fn viewport() -> Viewport {
    Viewport::with_physical_size(
        Size::new(u32::from(WIDTH), u32::from(HEIGHT)),
        crate::core::renderer::Scale {
            window: 1.0,
            application: 1.0,
        },
    )
}

/// A renderer whose root layer is bounded like a real frame.
fn renderer() -> Renderer {
    let mut renderer = Renderer::new(crate::core::renderer::Settings::default());
    renderer.reset(screen());

    renderer
}

fn begin(renderer: &mut Renderer, background: Color) {
    renderer.fill_quad(
        Quad {
            bounds: screen(),
            ..Default::default()
        },
        background,
    );
}

fn shot(renderer: &mut Renderer) -> Vec<u8> {
    screenshot(renderer, &viewport(), Color::WHITE)
}

fn pixel(buffer: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * u32::from(WIDTH) + x) as usize) * 4;

    [buffer[i], buffer[i + 1], buffer[i + 2], buffer[i + 3]]
}

fn ink_where(buffer: &[u8], area: Rectangle, predicate: impl Fn(&[u8]) -> bool) -> usize {
    let mut count = 0;

    for y in area.y as u32..(area.y + area.height) as u32 {
        for x in area.x as u32..(area.x + area.width) as u32 {
            if predicate(&pixel(buffer, x, y)) {
                count += 1;
            }
        }
    }

    count
}

fn ink(buffer: &[u8], area: Rectangle) -> usize {
    ink_where(buffer, area, |pixel| {
        pixel.iter().take(3).any(|channel| *channel < 200)
    })
}

fn ink_bounds(buffer: &[u8], area: Rectangle) -> Option<Rectangle> {
    let mut bounds: Option<Rectangle> = None;

    for y in area.y as u32..(area.y + area.height) as u32 {
        for x in area.x as u32..(area.x + area.width) as u32 {
            if pixel(buffer, x, y)
                .iter()
                .take(3)
                .any(|channel| *channel < 200)
            {
                let point = Rectangle {
                    x: x as f32,
                    y: y as f32,
                    width: 1.0,
                    height: 1.0,
                };

                bounds = Some(match bounds {
                    Some(bounds) => bounds.union(&point),
                    None => point,
                });
            }
        }
    }

    bounds
}

fn paragraph(value: &str) -> TextParagraph {
    TextParagraph::with_text(crate::core::Text {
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

fn editor(value: &str) -> TextEditor {
    let mut editor = TextEditor::with_text(value);

    editor.update(
        TEXT_BOUNDS.size(),
        Font::default(),
        Pixels(16.0),
        LineHeight::default(),
        Wrapping::WordOrGlyph,
        Alignment::Left,
        None,
        &mut crate::core::text::parser::PlainText,
    );

    editor
}

fn raw_buffer(value: &str) -> std::sync::Arc<cosmic_text::Buffer> {
    let mut font_system = crate::graphics::text::font_system()
        .write()
        .expect("Write font system");

    let mut buffer = cosmic_text::Buffer::new(
        font_system.raw(),
        cosmic_text::Metrics::new(16.0, 16.0 * 1.2),
    );

    buffer.set_size(Some(TEXT_BOUNDS.width), Some(TEXT_BOUNDS.height));
    buffer.set_text(
        value,
        &cosmic_text::Attrs::new(),
        cosmic_text::Shaping::Advanced,
        None,
    );
    buffer.shape_until_scroll(font_system.raw(), false);

    std::sync::Arc::new(buffer)
}

fn raw(buffer: &std::sync::Arc<cosmic_text::Buffer>) -> graphics::text::Raw {
    graphics::text::Raw {
        buffer: std::sync::Arc::downgrade(buffer),
        position: TEXT_BOUNDS.position(),
        color: Color::BLACK,
        clip_bounds: TEXT_BOUNDS,
    }
}

// --- Retained text primitives -------------------------------------------

/// The compositor re-renders retained layers to answer screenshot requests and
/// to present a frame it did not re-record. Both happen after the widget that
/// owns the layout may already have been dropped, so a recorded paragraph must
/// stay renderable on its own.
#[test]
fn paragraph_text_survives_a_dropped_widget() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    {
        let paragraph = paragraph("300");
        renderer.fill_paragraph(
            &paragraph,
            TEXT_BOUNDS.position(),
            Color::BLACK,
            TEXT_BOUNDS,
        );
    }

    let buffer = shot(&mut renderer);

    assert!(
        ink(&buffer, TEXT_BOUNDS) > 0,
        "paragraph text disappeared once the widget was dropped"
    );
}

#[test]
fn raw_text_survives_a_dropped_buffer() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    {
        let buffer = raw_buffer("300");
        graphics::text::Renderer::fill_raw(&mut renderer, raw(&buffer));
    }

    let buffer = shot(&mut renderer);

    assert!(
        ink(&buffer, TEXT_BOUNDS) > 0,
        "raw text disappeared once its buffer was dropped"
    );
}

/// A dead text primitive used to abort the whole layer (`return` instead of
/// `continue`), taking every later primitive with it.
#[test]
fn a_dead_raw_text_does_not_hide_later_text() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    let buffer = raw_buffer("300");
    let dead = raw(&buffer);
    drop(buffer);

    graphics::text::Renderer::fill_raw(&mut renderer, dead);

    let paragraph = paragraph("300");
    renderer.fill_paragraph(
        &paragraph,
        SECOND_TEXT_BOUNDS.position(),
        Color::BLACK,
        SECOND_TEXT_BOUNDS,
    );

    let buffer = shot(&mut renderer);

    assert!(
        ink(&buffer, SECOND_TEXT_BOUNDS) > 0,
        "a dead raw text aborted the rest of the layer"
    );
}

/// Both owners are dropped before the frame is rendered: the layer must still
/// paint both primitives.
#[test]
fn paragraph_and_raw_both_survive_their_owners() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    {
        let paragraph = paragraph("300");
        renderer.fill_paragraph(
            &paragraph,
            TEXT_BOUNDS.position(),
            Color::BLACK,
            TEXT_BOUNDS,
        );
    }

    {
        let buffer = raw_buffer("300");
        let mut raw = raw(&buffer);
        raw.position = SECOND_TEXT_BOUNDS.position();
        raw.clip_bounds = SECOND_TEXT_BOUNDS;

        graphics::text::Renderer::fill_raw(&mut renderer, raw);
    }

    let buffer = shot(&mut renderer);

    assert_eq!(
        (
            ink(&buffer, TEXT_BOUNDS) > 0,
            ink(&buffer, SECOND_TEXT_BOUNDS) > 0
        ),
        (true, true),
        "a retained layer lost one of its text primitives"
    );
}

// --- Geometry coordinate space ------------------------------------------

#[cfg(feature = "geometry")]
fn geometry_frame(size: Size) -> super::geometry::Frame {
    super::geometry::Frame::new(Rectangle::with_size(size))
}

#[cfg(feature = "geometry")]
fn fill_rectangle(frame: &mut super::geometry::Frame, size: Size, color: Color) {
    use crate::graphics::geometry::frame::Backend as _;

    frame.fill_rectangle(Point::ORIGIN, size, color);
}

#[cfg(feature = "geometry")]
fn into_geometry(frame: super::geometry::Frame) -> super::geometry::Geometry {
    use crate::graphics::geometry::frame::Backend as _;

    frame.into_geometry()
}

/// `canvas` records primitives in frame-local coordinates and relies on the
/// current translation to place them. A doubled offset would draw the icon at
/// `origin + 2 * translation`, a missing one at the frame origin.
#[cfg(feature = "geometry")]
#[test]
fn geometry_primitives_are_drawn_at_their_recorded_position() {
    use crate::graphics::geometry::Renderer as _;

    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    let mut frame = geometry_frame(Size::new(40.0, 40.0));
    fill_rectangle(
        &mut frame,
        Size::new(10.0, 10.0),
        Color::from_rgb(1.0, 0.0, 0.0),
    );

    renderer.start_transformation(Transformation::translate(40.0, 20.0));
    renderer.draw_geometry(into_geometry(frame));
    renderer.end_transformation();

    let buffer = shot(&mut renderer);

    // Local (0,0)..(10,10) translated by (40,20) => (40,20)..(50,30).
    assert_eq!(
        ink_bounds(&buffer, screen()),
        Some(Rectangle {
            x: 40.0,
            y: 20.0,
            width: 10.0,
            height: 10.0,
        }),
        "geometry ink is not where the frame recorded it"
    );
}

/// The same frame inside a clip layer: both the layer clip and the frame's own
/// clip bounds must be applied, in the same coordinate space.
#[cfg(feature = "geometry")]
#[test]
fn geometry_primitives_respect_a_nested_clip() {
    use crate::graphics::geometry::Renderer as _;

    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    renderer.start_layer(Rectangle {
        x: 0.0,
        y: 0.0,
        width: 60.0,
        height: 40.0,
    });

    let mut frame = geometry_frame(Size::new(40.0, 40.0));
    fill_rectangle(
        &mut frame,
        Size::new(40.0, 40.0),
        Color::from_rgb(1.0, 0.0, 0.0),
    );

    renderer.start_transformation(Transformation::translate(40.0, 20.0));
    renderer.draw_geometry(into_geometry(frame));
    renderer.end_transformation();
    renderer.end_layer();

    let buffer = shot(&mut renderer);

    // The 40x40 fill starts at (40,20); the layer clip cuts it at x = 60, y = 40.
    assert_eq!(
        ink_bounds(&buffer, screen()),
        Some(Rectangle {
            x: 40.0,
            y: 20.0,
            width: 20.0,
            height: 20.0,
        }),
        "the geometry clip and the layer clip disagree about their coordinate space"
    );
}

/// The same frame at a device scale factor of 2. `Affine::scale(s)` followed by
/// `pre_translate(t)` maps `p` to `(p + t) * s`; `then_translate` would map it to
/// `p * s + t` and shift every canvas icon by `t * (s - 1)` pixels on HiDPI.
#[cfg(feature = "geometry")]
#[test]
fn geometry_respects_the_device_scale_factor() {
    use crate::graphics::geometry::Renderer as _;

    const SCALED_WIDTH: u32 = 320;
    const SCALED_HEIGHT: u32 = 200;

    let mut renderer = Renderer::new(crate::core::renderer::Settings::default());
    renderer.reset(Rectangle::with_size(Size::new(160.0, 100.0)));

    renderer.fill_quad(
        Quad {
            bounds: Rectangle::with_size(Size::new(160.0, 100.0)),
            ..Default::default()
        },
        Color::WHITE,
    );

    let mut frame = geometry_frame(Size::new(20.0, 20.0));
    fill_rectangle(
        &mut frame,
        Size::new(10.0, 10.0),
        Color::from_rgb(1.0, 0.0, 0.0),
    );

    renderer.start_transformation(Transformation::translate(40.0, 20.0));
    renderer.draw_geometry(into_geometry(frame));
    renderer.end_transformation();

    let viewport = Viewport::with_physical_size(
        Size::new(SCALED_WIDTH, SCALED_HEIGHT),
        crate::core::renderer::Scale {
            window: 2.0,
            application: 1.0,
        },
    );
    let buffer = screenshot(&mut renderer, &viewport, Color::WHITE);

    // (0,0)..(10,10) translated by (40,20) and scaled by 2 => (80,40)..(100,60).
    let mut bounds: Option<Rectangle> = None;

    for y in 0..SCALED_HEIGHT {
        for x in 0..SCALED_WIDTH {
            let i = ((y * SCALED_WIDTH + x) as usize) * 4;
            let pixel = &buffer[i..i + 3];

            if pixel[0] > 200 && pixel[1] < 100 {
                let point = Rectangle {
                    x: x as f32,
                    y: y as f32,
                    width: 1.0,
                    height: 1.0,
                };

                bounds = Some(match bounds {
                    Some(bounds) => bounds.union(&point),
                    None => point,
                });
            }
        }
    }

    assert_eq!(
        bounds,
        Some(Rectangle {
            x: 80.0,
            y: 40.0,
            width: 20.0,
            height: 20.0,
        }),
        "the geometry transform does not compose translate-then-scale"
    );
}

/// Canvas gradients used to hit a `todo!()` in the paint conversion. The chord
/// is derived from the path bounds, so the fill must span the shape.
#[cfg(feature = "geometry")]
#[test]
fn geometry_gradient_fills_are_drawn() {
    use crate::graphics::geometry::frame::Backend as _;
    use crate::graphics::geometry::Renderer as _;
    use crate::graphics::geometry::{gradient, Gradient};

    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    let mut frame = super::geometry::Frame::new(Rectangle::with_size(Size::new(40.0, 40.0)));
    frame.fill_rectangle(
        Point::ORIGIN,
        Size::new(40.0, 40.0),
        Gradient::Linear(
            gradient::Linear::new(Point::new(0.0, 0.0), Point::new(40.0, 0.0))
                .add_stop(0.0, Color::WHITE)
                .add_stop(1.0, Color::from_rgb(0.0, 0.0, 1.0)),
        ),
    );

    renderer.start_transformation(Transformation::translate(20.0, 20.0));
    renderer.draw_geometry(into_geometry(frame));
    renderer.end_transformation();

    let buffer = shot(&mut renderer);

    // The frame spans (20,20)..(60,60) and the gradient runs left to right.
    let left = pixel(&buffer, 21, 40);
    let right = pixel(&buffer, 58, 40);

    assert!(
        left[0] > 220 && left[2] > 220,
        "the gradient start should be white, got {left:?}"
    );
    assert!(
        right[0] < 60 && right[2] > 220,
        "the gradient end should be blue, got {right:?}"
    );
}

// --- Layer bounds -------------------------------------------------------

/// `Layer::default()` is unbounded. A NaN or empty clip derived from
/// `Rectangle::INFINITE` must not erase the scene.
#[test]
fn an_unbounded_layer_still_draws() {
    let mut renderer = Renderer::new(crate::core::renderer::Settings::default());

    begin(&mut renderer, Color::WHITE);
    renderer.fill_quad(
        Quad {
            bounds: Rectangle {
                x: 20.0,
                y: 20.0,
                width: 40.0,
                height: 40.0,
            },
            ..Default::default()
        },
        Color::from_rgb(1.0, 0.0, 0.0),
    );

    let buffer = shot(&mut renderer);

    assert!(
        ink_where(
            &buffer,
            Rectangle {
                x: 20.0,
                y: 20.0,
                width: 40.0,
                height: 40.0,
            },
            |pixel| pixel[0] > 200 && pixel[1] < 100
        ) > 0,
        "an unbounded layer produced no pixels"
    );
}

/// Text in an unbounded layer has no `layer.bounds` to intersect with; the
/// clamp must fall back to an unclipped draw instead of an empty one.
#[test]
fn cached_text_in_an_unbounded_layer_still_draws() {
    let mut renderer = Renderer::new(crate::core::renderer::Settings::default());

    begin(&mut renderer, Color::WHITE);
    renderer.fill_text(
        crate::core::Text {
            content: String::from("300"),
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
        },
        TEXT_BOUNDS.position(),
        Color::BLACK,
        TEXT_BOUNDS,
    );

    let buffer = shot(&mut renderer);

    assert!(
        ink(&buffer, TEXT_BOUNDS) > 0,
        "cached text produced no pixels in an unbounded layer"
    );
}

// --- Blending -----------------------------------------------------------

#[test]
fn gradient_stops_blend_their_alpha() {
    use crate::core::gradient::Linear;
    use crate::core::{Gradient, Radians};

    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    let gradient = Gradient::Linear(
        // A quarter turn makes the chord horizontal, from left to right.
        Linear::new(Radians(std::f32::consts::FRAC_PI_2))
            .add_stop(0.0, Color::from_rgba(0.0, 0.0, 0.0, 0.0))
            .add_stop(1.0, Color::BLACK),
    );

    renderer.fill_quad(
        Quad {
            bounds: Rectangle {
                x: 20.0,
                y: 20.0,
                width: 120.0,
                height: 40.0,
            },
            ..Default::default()
        },
        Background::Gradient(gradient),
    );

    let buffer = shot(&mut renderer);

    // A transparent-to-opaque gradient has one light and one dark end; the
    // direction depends on the chord of the quad, so only the spread matters.
    let left = pixel(&buffer, 22, 40)[0];
    let right = pixel(&buffer, 137, 40)[0];
    let (light, dark) = if left > right {
        (left, right)
    } else {
        (right, left)
    };

    assert!(
        light > 240,
        "a transparent gradient stop should leave the background visible, got {light}"
    );
    assert!(
        dark < 15,
        "an opaque gradient stop should paint its colour, got {dark}"
    );
}

#[test]
fn translucent_quads_and_borders_blend() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    renderer.fill_quad(
        Quad {
            bounds: Rectangle {
                x: 20.0,
                y: 20.0,
                width: 40.0,
                height: 40.0,
            },
            border: border::rounded(0)
                .width(2)
                .color(Color::from_rgba(0.0, 0.0, 0.0, 0.5)),
            ..Default::default()
        },
        Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.5)),
    );

    let buffer = shot(&mut renderer);

    let fill = pixel(&buffer, 40, 40);
    let border = pixel(&buffer, 20, 40);

    assert!(
        (110..=145).contains(&fill[0]),
        "a 50% quad over white should land near 127, got {fill:?}"
    );
    // The border is painted on top of the fill, so it is darker than the fill.
    assert!(
        border[0] < fill[0] - 20,
        "a 50% border should darken the fill, got {border:?} over {fill:?}"
    );
}

#[test]
fn invisible_borders_are_skipped() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    // Transparent border: nothing may be painted.
    renderer.fill_quad(
        Quad {
            bounds: Rectangle {
                x: 20.0,
                y: 20.0,
                width: 40.0,
                height: 40.0,
            },
            border: border::rounded(0)
                .width(3)
                .color(Color::from_rgba(1.0, 0.0, 0.0, 0.0)),
            ..Default::default()
        },
        Background::Color(Color::from_rgb(0.0, 0.0, 1.0)),
    );

    // Zero width border with an opaque colour: nothing may be painted.
    renderer.fill_quad(
        Quad {
            bounds: Rectangle {
                x: 80.0,
                y: 20.0,
                width: 40.0,
                height: 40.0,
            },
            border: border::rounded(0)
                .width(0)
                .color(Color::from_rgb(1.0, 0.0, 0.0)),
            ..Default::default()
        },
        Background::Color(Color::from_rgb(0.0, 0.0, 1.0)),
    );

    let buffer = shot(&mut renderer);

    let reds = ink_where(&buffer, screen(), |pixel| {
        pixel[0] > 150 && pixel[1] < 100 && pixel[2] < 100
    });

    assert_eq!(reds, 0, "an invisible border was painted");
}

// --- Corners and strokes ------------------------------------------------

#[test]
fn asymmetric_border_radii_are_honoured() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    renderer.fill_quad(
        Quad {
            bounds: Rectangle {
                x: 20.0,
                y: 20.0,
                width: 40.0,
                height: 40.0,
            },
            border: crate::core::Border {
                radius: border::Radius {
                    top_left: 12.0,
                    ..border::Radius::default()
                },
                ..crate::core::Border::default()
            },
            ..Default::default()
        },
        Background::Color(Color::from_rgb(0.0, 0.0, 1.0)),
    );

    let buffer = shot(&mut renderer);

    let corner = pixel(&buffer, 20, 20);
    let top_right = pixel(&buffer, 59, 21);

    assert_eq!(
        corner,
        [255, 255, 255, 255],
        "the rounded top-left corner should be empty, got {corner:?}"
    );
    assert_eq!(
        top_right,
        [0, 0, 255, 255],
        "the square top-right corner should be filled, got {top_right:?}"
    );
}

#[test]
fn a_one_pixel_border_is_centred_on_the_edge() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::from_rgb(0.5, 0.5, 0.5));

    renderer.fill_quad(
        Quad {
            bounds: Rectangle {
                x: 20.0,
                y: 20.0,
                width: 40.0,
                height: 40.0,
            },
            border: border::rounded(0).width(1).color(Color::BLACK),
            ..Default::default()
        },
        Background::Color(Color::WHITE),
    );

    let buffer = shot(&mut renderer);

    // An inside border of 1px flush with the quad edge covers exactly column 20.
    let outside = pixel(&buffer, 19, 40);
    let border = pixel(&buffer, 20, 40);
    let inside = pixel(&buffer, 21, 40);

    assert!(
        outside[0] > 100,
        "the border leaked outside the edge: {outside:?}"
    );
    assert!(
        border[0] < 40,
        "the 1px border is not flush with the edge: {border:?}"
    );
    assert!(
        inside[0] > 200,
        "the border covered the quad interior: {inside:?}"
    );
}

#[test]
fn shadow_damage_covers_all_shadow_ink() {
    let bounds = screen();
    let quad_bounds = Rectangle {
        x: 40.0,
        y: 30.0,
        width: 30.0,
        height: 20.0,
    };
    let shadow = crate::core::Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.6),
        offset: crate::core::Vector::new(6.0, 6.0),
        blur_radius: 12.0,
    };

    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);
    renderer.fill_quad(
        Quad {
            bounds: quad_bounds,
            shadow,
            ..Default::default()
        },
        Background::Color(Color::from_rgb(1.0, 1.0, 1.0)),
    );

    let buffer = shot(&mut renderer);

    // Every shadow pixel outside the quad must be covered by the damage the
    // recorded layer reports, otherwise incremental frames leave trails.
    let mut outside = 0;
    let mut uncovered = None;

    let previous = layer::Layer {
        bounds,
        ..Default::default()
    };
    let layers = renderer.layers();
    let damage = layer::Layer::damage(&previous, &layers[0]);

    for y in 0..u32::from(HEIGHT) {
        for x in 0..u32::from(WIDTH) {
            let point = Point::new(x as f32, y as f32);

            if pixel(&buffer, x, y).iter().all(|channel| *channel > 250)
                || quad_bounds.contains(point)
            {
                continue;
            }

            outside += 1;

            if uncovered.is_none()
                && !damage
                    .iter()
                    .any(|region| region.expand(2.0).contains(point))
            {
                uncovered = Some(point);
            }
        }
    }

    assert!(
        outside > 0,
        "the shadow produced no pixels outside the quad"
    );
    assert_eq!(
        uncovered, None,
        "shadow ink outside the recorded damage would be left behind on incremental frames"
    );
}

// --- Silent drops -------------------------------------------------------

/// All four text paths clamp their clip to the layer. A paragraph recorded with
/// a wider clip must not paint outside its layer.
#[test]
fn text_is_clipped_at_its_layer_bounds() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    let wide_clip = Rectangle {
        x: 0.0,
        y: 0.0,
        width: f32::from(WIDTH),
        height: f32::from(HEIGHT),
    };

    renderer.start_layer(Rectangle {
        x: 0.0,
        y: 0.0,
        width: 20.0,
        height: f32::from(HEIGHT),
    });

    let paragraph = paragraph("300");
    renderer.fill_paragraph(&paragraph, TEXT_BOUNDS.position(), Color::BLACK, wide_clip);

    renderer.fill_text(
        crate::core::Text {
            content: String::from("300"),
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
        },
        TEXT_BOUNDS.position(),
        Color::BLACK,
        wide_clip,
    );

    renderer.end_layer();

    let buffer = shot(&mut renderer);

    let inside = ink(
        &buffer,
        Rectangle {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: f32::from(HEIGHT),
        },
    );
    let outside = ink(
        &buffer,
        Rectangle {
            x: 20.0,
            y: 0.0,
            width: f32::from(WIDTH) - 20.0,
            height: f32::from(HEIGHT),
        },
    );

    assert!(inside > 0, "the clipped text produced no pixels at all");
    assert_eq!(outside, 0, "text escaped its layer clip");
}

#[test]
fn text_scrolled_into_its_layer_is_visible() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);
    let viewport = Rectangle {
        x: 0.0,
        y: 8.0,
        width: 100.0,
        height: 20.0,
    };
    let content_clip = Rectangle {
        y: viewport.y + 40.0,
        ..viewport
    };
    renderer.start_layer(viewport);
    renderer.start_transformation(Transformation::translate(0.0, -40.0));
    renderer.fill_paragraph(
        &paragraph("Scrolled text"),
        content_clip.position(),
        Color::BLACK,
        content_clip,
    );
    renderer.end_transformation();
    renderer.end_layer();

    let buffer = shot(&mut renderer);
    let all = Rectangle::with_size(Size::new(f32::from(WIDTH), f32::from(HEIGHT)));
    let visible = ink(&buffer, viewport);
    assert!(
        visible > 0,
        "text disappeared after scrolling into its layer"
    );
    assert_eq!(ink(&buffer, all), visible, "text escaped its layer");
}

/// A raw buffer carries its own colours. The snapshot must keep the laid-out
/// glyphs (including per-glyph colours), not a flattened string.
#[test]
fn raw_text_keeps_its_own_colours() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    let buffer = {
        let mut font_system = crate::graphics::text::font_system()
            .write()
            .expect("Write font system");

        let mut buffer = cosmic_text::Buffer::new(
            font_system.raw(),
            cosmic_text::Metrics::new(16.0, 16.0 * 1.2),
        );

        buffer.set_size(Some(TEXT_BOUNDS.width), Some(TEXT_BOUNDS.height));
        buffer.set_text(
            "300",
            &cosmic_text::Attrs::new().color(cosmic_text::Color::rgba(255, 0, 0, 255)),
            cosmic_text::Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(font_system.raw(), false);

        std::sync::Arc::new(buffer)
    };

    {
        let raw = raw(&buffer);
        graphics::text::Renderer::fill_raw(&mut renderer, raw);
    }

    let buffer = shot(&mut renderer);

    let red = ink_where(&buffer, TEXT_BOUNDS, |pixel| {
        pixel[0] > 150 && pixel[1] < 120 && pixel[2] < 120
    });

    assert!(
        red > 0,
        "raw text lost the colour of its own glyphs when it was recorded"
    );
}

// --- Caret and selection ------------------------------------------------

#[test]
fn a_focused_editor_shows_its_selection() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    let mut editor = editor("hello");
    editor.perform(crate::core::text::editor::Action::SelectAll);

    let mut state = crate::core::text::editor::State::new();
    state.focus();

    assert!(state.is_focused(), "the editor state did not take focus");

    state.draw(
        &editor,
        &mut renderer,
        TEXT_BOUNDS.position(),
        TEXT_BOUNDS,
        crate::core::text::editor::Style {
            value: Color::BLACK,
            selection: Color::from_rgb(0.2, 0.4, 1.0),
        },
    );

    let buffer = shot(&mut renderer);

    let ranges = match editor.selection() {
        crate::core::text::editor::Selection::Range(ranges) => ranges,
        selection => panic!("expected a selected range, got {selection:?}"),
    };

    let area = ranges
        .iter()
        .map(|range| *range + (TEXT_BOUNDS.position() - Point::ORIGIN))
        .reduce(|a, b| a.union(&b))
        .expect("the editor reports no selection range");

    let selected = ink_where(&buffer, area, |pixel| {
        i16::from(pixel[2]) > i16::from(pixel[0]) + 40 && pixel[2] > 150
    });

    assert!(
        selected > (area.width * area.height / 2.0) as usize,
        "the selection is not visible: only {selected} selected pixels in {area:?}"
    );

    // The selection must be painted over the background and under the text.
    assert!(
        pixel(&buffer, area.x as u32 + 1, area.y as u32 + 1)[2] > 150,
        "the selection background is missing at its top-left corner"
    );
}

#[test]
fn a_focused_editor_shows_its_caret() {
    let mut renderer = renderer();
    begin(&mut renderer, Color::WHITE);

    let editor = editor("hello");

    let mut state = crate::core::text::editor::State::new();
    state.focus();

    let caret = match editor.selection() {
        crate::core::text::editor::Selection::Caret(position) => position,
        selection => panic!("expected an empty selection, got {selection:?}"),
    };

    state.draw(
        &editor,
        &mut renderer,
        TEXT_BOUNDS.position(),
        TEXT_BOUNDS,
        crate::core::text::editor::Style {
            value: Color::BLACK,
            selection: Color::from_rgb(0.2, 0.4, 1.0),
        },
    );

    let buffer = shot(&mut renderer);

    let x = (TEXT_BOUNDS.x + caret.x) as u32;
    let y = (TEXT_BOUNDS.y + caret.y + 2.0) as u32;

    assert!(
        pixel(&buffer, x, y)[0] < 100,
        "the caret is not visible at ({x}, {y})"
    );
}
