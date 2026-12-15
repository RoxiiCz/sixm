//! Other players' nameplates, drawn with egui in the browser's look: a
//! soft dark card with the pink bar down its left, the name, and the
//! player's number in a pink badge. Farther plates are smaller and fainter,
//! and never cover a nearer one.
//!
//! Each plate's picture is made once ([`Pictures`]): laid out, measured and
//! turned into triangles by egui, then kept. Each frame only moves and fades
//! the pictures kept, so plates alone on the screen need no egui frame at
//! all ([`Pictures::quick`]).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sixm_egui::egui::{
    self, Color32, FontId, Rect, Stroke,
    epaint::{ClippedPrimitive, ClippedShape, Galley, Mesh, Primitive, RectShape, Shape},
    vec2,
};

use super::browser::PINK;

/// A nameplate to draw this frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Plate {
    /// Above the player's head, as a share of the screen across and down.
    pub x: f32,
    pub y: f32,
    pub name: String,
    pub id: u32,
    /// 1 near, smaller farther away; and how opaque, from 1 to 0.
    pub scale: f32,
    pub opacity: f32,
}

/// The name's size, in points, at scale 1.
const NAME: f32 = 15.0;
/// The badge's number, in points, at scale 1.
const BADGE: f32 = 12.0;
/// Sizes come in steps of 1/50: one picture is kept for each step.
const STEPS: f32 = 50.0;
/// A picture not drawn for this long is let go.
const UNUSED: Duration = Duration::from_secs(5);

/// The size step nearest `scale`.
fn step(scale: f32) -> f32 {
    (scale.clamp(0.5, 1.5) * STEPS).round() / STEPS
}

/// What a plate looks like, apart from where it is and how faded.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Look {
    name: String,
    id: u32,
    /// The size step, in fiftieths.
    size: u16,
}

impl Look {
    fn of(p: &Plate) -> Self {
        Self {
            name: p.name.clone(),
            id: p.id,
            size: (step(p.scale) * STEPS).round() as u16,
        }
    }
    fn scale(&self) -> f32 {
        f32::from(self.size) / STEPS
    }
    fn badge(&self) -> String {
        format!("{:02}", self.id)
    }
}

/// A card's size, and its badge's width, from the name's and the badge
/// number's widths at scale `s`.
fn measure(s: f32, name: f32, number: f32) -> (egui::Vec2, f32) {
    let pad = 8.0 * s;
    let badge = number + 2.0 * 6.0 * s;
    (
        vec2(
            4.0 * s + pad + name + pad + badge + 4.0 * s,
            NAME * s + 2.0 * 6.0 * s,
        ),
        badge,
    )
}

/// Where each card goes on `screen`, nearest first as given, at the size
/// `size` gives it: `None` for one that would cover a nearer one. Each is put
/// on a whole pixel, so a picture moved there stays as sharp as made.
fn layout(
    screen: Rect,
    plates: &[Plate],
    pixels_per_point: f32,
    mut size: impl FnMut(&Plate) -> egui::Vec2,
) -> Vec<Option<Rect>> {
    let mut placed: Vec<Rect> = Vec::new();
    plates
        .iter()
        .map(|p| {
            let s = step(p.scale);
            let size = size(p);
            let at = egui::pos2(
                screen.left() + p.x * screen.width(),
                screen.top() + p.y * screen.height(),
            );
            // Just above the head, kept on the screen.
            let card = Rect::from_min_size(at - vec2(size.x / 2.0, size.y + 4.0 * s), size);
            let margin = 8.0;
            let shift = (screen.left() + margin - card.left()).max(0.0)
                - (card.right() - (screen.right() - margin)).max(0.0);
            let min = card.min + vec2(shift, 0.0);
            // Kept off the edge it was pushed from by a part of a pixel too.
            let across = match shift {
                s if s > 0.0 => f32::ceil,
                s if s < 0.0 => f32::floor,
                _ => f32::round,
            };
            let pixel = |v: f32, to: fn(f32) -> f32| to(v * pixels_per_point) / pixels_per_point;
            let card = Rect::from_min_size(
                egui::pos2(pixel(min.x, across), pixel(min.y, f32::round)),
                size,
            );
            if placed.iter().any(|r| r.expand(3.0).intersects(card)) {
                return None;
            }
            placed.push(card);
            Some(card)
        })
        .collect()
}

/// The shapes of a plate with the look `look`, its card `size` with its
/// corner at nothing, unfaded. `text` lays out a line in a size and colour.
fn shapes(
    look: &Look,
    size: egui::Vec2,
    badge_width: f32,
    mut text: impl FnMut(String, f32, Color32) -> Arc<Galley>,
) -> Vec<Shape> {
    let s = look.scale();
    let card = Rect::from_min_size(egui::Pos2::ZERO, size);
    let mut out = vec![
        RectShape::filled(
            card.translate(vec2(0.0, 2.0)),
            6.0 * s,
            Color32::from_black_alpha(90),
        )
        .into(),
        RectShape::filled(
            card,
            6.0 * s,
            Color32::from_rgba_unmultiplied(18, 18, 24, 225),
        )
        .into(),
        RectShape::stroke(
            card,
            6.0 * s,
            Stroke::new(1.0, Color32::from_white_alpha(28)),
            egui::StrokeKind::Inside,
        )
        .into(),
    ];
    let bar = Rect::from_min_size(
        card.min + vec2(0.0, 5.0 * s),
        vec2(3.0 * s, card.height() - 10.0 * s),
    );
    out.push(RectShape::filled(bar, 1.5 * s, PINK).into());
    let mut line = |at: egui::Pos2, anchor: egui::Align2, words: String, size: f32, colour| {
        let galley = text(words, size, colour);
        let rect = anchor.anchor_size(at, galley.size());
        Shape::galley(rect.min, galley, colour)
    };
    let text_left = card.left() + 4.0 * s + 8.0 * s;
    let middle = card.center().y;
    out.push(line(
        egui::pos2(text_left + 1.0, middle + 1.0),
        egui::Align2::LEFT_CENTER,
        look.name.clone(),
        NAME * s,
        Color32::from_black_alpha(200),
    ));
    out.push(line(
        egui::pos2(text_left, middle),
        egui::Align2::LEFT_CENTER,
        look.name.clone(),
        NAME * s,
        Color32::from_gray(240),
    ));
    let badge = Rect::from_min_max(
        egui::pos2(card.right() - 4.0 * s - badge_width, card.top() + 4.0 * s),
        egui::pos2(card.right() - 4.0 * s, card.bottom() - 4.0 * s),
    );
    out.push(RectShape::filled(badge, 4.0 * s, PINK.gamma_multiply(0.22)).into());
    out.push(line(
        badge.center(),
        egui::Align2::CENTER_CENTER,
        look.badge(),
        BADGE * s,
        PINK,
    ));
    out
}

/// A plate's picture: its card's size, and its triangles with the card's
/// corner at nothing.
struct Picture {
    size: egui::Vec2,
    meshes: Vec<Mesh>,
    used: Instant,
}

/// The plate pictures made so far, for one size of pixel and one state of
/// egui's font texture (the letters' triangles point into it).
#[derive(Default)]
pub struct Pictures {
    kept: HashMap<Look, Picture>,
    pixels_per_point: f32,
}

impl Pictures {
    /// Lets every picture go when `pixels_per_point` is not theirs.
    fn keep_for(&mut self, pixels_per_point: f32) {
        if self.pixels_per_point != pixels_per_point {
            self.kept.clear();
            self.pixels_per_point = pixels_per_point;
        }
    }

    /// After a frame of egui's: when its font texture was made anew, the
    /// letters may be elsewhere in it, so every picture is made again.
    pub fn after(&mut self, textures: &egui::TexturesDelta) {
        if remade(textures) {
            self.kept.clear();
        }
    }

    /// Every plate's picture moved to its place and faded, farthest first,
    /// so a nearer plate is drawn over it: `None` while one is not made yet,
    /// or was made at another size of pixel.
    fn placed(
        &mut self,
        screen: Rect,
        plates: &[Plate],
        pixels_per_point: f32,
    ) -> Option<Vec<Mesh>> {
        if self.pixels_per_point != pixels_per_point {
            return None;
        }
        let looks: Vec<Look> = plates.iter().map(Look::of).collect();
        if looks.iter().any(|l| !self.kept.contains_key(l)) {
            return None;
        }
        let kept = &self.kept;
        let mut sizes = looks.iter().map(|l| kept[l].size);
        let places = layout(screen, plates, pixels_per_point, |_| {
            sizes.next().unwrap_or_default()
        });
        let now = Instant::now();
        let mut out: Vec<Mesh> = Vec::new();
        for ((p, look), place) in plates.iter().zip(&looks).zip(places).rev() {
            let Some(picture) = self.kept.get_mut(look) else {
                continue;
            };
            picture.used = now;
            let Some(card) = place else { continue };
            let opacity = p.opacity.clamp(0.0, 1.0);
            for mesh in &picture.meshes {
                let mut mesh = mesh.clone();
                mesh.translate(card.min.to_vec2());
                if opacity < 1.0 {
                    for v in &mut mesh.vertices {
                        v.color = v.color.gamma_multiply(opacity);
                    }
                }
                match out.last_mut() {
                    Some(last) if last.texture_id == mesh.texture_id => last.append(mesh),
                    _ => out.push(mesh),
                }
            }
        }
        self.kept.retain(|_, p| now.duration_since(p.used) < UNUSED);
        Some(out)
    }

    /// The plates alone, ready for the painter, without an egui frame:
    /// `None` while a picture is still to be made (an egui frame makes it).
    pub fn quick(
        &mut self,
        plates: &[Plate],
        screen: Rect,
        pixels_per_point: f32,
    ) -> Option<Vec<ClippedPrimitive>> {
        let meshes = self.placed(screen, plates, pixels_per_point)?;
        Some(
            meshes
                .into_iter()
                .map(|mesh| ClippedPrimitive {
                    clip_rect: screen,
                    primitive: Primitive::Mesh(mesh),
                })
                .collect(),
        )
    }

    /// Makes the picture of each plate not made yet, in egui's frame.
    fn make(&mut self, ctx: &egui::Context, plates: &[Plate]) {
        let pixels_per_point = ctx.pixels_per_point();
        self.keep_for(pixels_per_point);
        for p in plates {
            let look = Look::of(p);
            if self.kept.contains_key(&look) {
                continue;
            }
            let s = look.scale();
            let layout = |words: String, size: f32, colour| {
                ctx.fonts_mut(|f| {
                    f.layout(words, FontId::proportional(size), colour, f32::INFINITY)
                })
            };
            let width = |galley: Arc<Galley>| galley.size().x;
            let name = width(layout(look.name.clone(), NAME * s, Color32::WHITE));
            let number = width(layout(look.badge(), BADGE * s, Color32::WHITE));
            let (size, badge) = measure(s, name, number);
            let shapes = shapes(&look, size, badge, layout)
                .into_iter()
                .map(|shape| ClippedShape {
                    clip_rect: Rect::EVERYTHING,
                    shape,
                    transform_after_tessellation: egui::emath::TSTransform::IDENTITY,
                })
                .collect();
            let meshes = ctx
                .tessellate(shapes, pixels_per_point)
                .into_iter()
                .filter_map(|c| match c.primitive {
                    Primitive::Mesh(mesh) => Some(mesh),
                    _ => None,
                })
                .collect();
            self.kept.insert(
                look,
                Picture {
                    size,
                    meshes,
                    used: Instant::now(),
                },
            );
        }
    }
}

/// Whether egui sent its font texture whole: made anew, or grown.
fn remade(textures: &egui::TexturesDelta) -> bool {
    textures
        .set
        .get(&egui::TextureId::default())
        .is_some_and(|deltas| deltas.iter().any(|d| d.pos.is_none()))
}

/// Draws `plates` (nearest first) under everything else on the screen,
/// making any picture not made yet.
pub fn paint(ui: &egui::Ui, plates: &[Plate], pictures: &mut Pictures) {
    if plates.is_empty() {
        return;
    }
    let ctx = ui.ctx();
    pictures.make(ctx, plates);
    let Some(meshes) = pictures.placed(ui.max_rect(), plates, ctx.pixels_per_point()) else {
        return;
    };
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Background,
        egui::Id::unique("sixm-nameplates"),
    ));
    for mesh in meshes {
        painter.add(Shape::mesh(mesh));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plate(x: f32, y: f32, name: &str, id: u32, scale: f32) -> Plate {
        Plate {
            x,
            y,
            name: name.into(),
            id,
            scale,
            opacity: 1.0,
        }
    }

    /// Text as wide as 0.6 of its size a letter, as egui's font about is.
    fn width(text: &str, size: f32) -> f32 {
        text.chars().count() as f32 * size * 0.6
    }

    fn size(p: &Plate) -> egui::Vec2 {
        let s = step(p.scale);
        measure(
            s,
            width(&p.name, NAME * s),
            width(&format!("{:02}", p.id), BADGE * s),
        )
        .0
    }

    const SCREEN: Rect = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1920.0, 1080.0));

    /// Pictures made in a real egui frame, as the game's are.
    fn made(
        plates: &[Plate],
        pixels_per_point: f32,
    ) -> (Pictures, egui::FullOutput, egui::Context) {
        let ctx = egui::Context::default();
        let mut pictures = Pictures::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                SCREEN.size() / pixels_per_point,
            )),
            ..Default::default()
        };
        ctx.set_pixels_per_point(pixels_per_point);
        // The first frame loads the fonts: their texture is sent whole.
        let mut first = ctx.run_ui(input.clone(), |ui| paint(ui, plates, &mut pictures));
        assert!(remade(&first.textures_delta));
        pictures.after(&first.textures_delta);
        first.textures_delta.clear();
        assert!(
            pictures.kept.is_empty(),
            "made before the fonts were sent: made again"
        );
        let mut output = ctx.run_ui(input, |ui| paint(ui, plates, &mut pictures));
        pictures.after(&output.textures_delta);
        output.textures_delta.clear();
        (pictures, output, ctx)
    }

    #[test]
    fn a_plate_sits_above_the_head_with_its_badge_inside() {
        let p = plate(0.5, 0.5, "Ann", 24, 1.0);
        let card = layout(SCREEN, std::slice::from_ref(&p), 1.0, size)[0].unwrap();
        assert!(card.bottom() <= 540.0 && card.bottom() > 520.0, "{card:?}");
        assert!((card.center().x - 960.0).abs() <= 1.0);
    }

    #[test]
    fn a_farther_plate_is_smaller_and_never_covers_a_nearer_one() {
        let near = plate(0.5, 0.5, "Ann", 7, 1.0);
        let far = plate(0.5, 0.5, "Bo", 9, 0.72);
        assert_eq!(
            layout(SCREEN, &[near.clone(), far.clone()], 1.0, size)[1],
            None
        );
        let apart = plate(0.8, 0.5, "Bo", 9, 0.72);
        let places = layout(SCREEN, &[near, apart], 1.0, size);
        let (a, b) = (places[0].unwrap(), places[1].unwrap());
        assert!(b.height() < a.height());
    }

    #[test]
    fn plates_at_the_edge_stay_on_the_screen() {
        for x in [0.0, 1.0] {
            let card = layout(
                SCREEN,
                &[plate(x, 0.5, "A long name here", 3, 1.0)],
                1.0,
                size,
            )[0]
            .unwrap();
            assert!(card.left() >= 8.0 && card.right() <= 1912.0, "{card:?}");
        }
    }

    #[test]
    fn cards_go_on_whole_pixels() {
        for ppp in [1.0, 1.25, 1.5, 2.0] {
            let p = plate(0.4321, 0.5432, "Ann", 2, 0.86);
            let card = layout(SCREEN, std::slice::from_ref(&p), ppp, size)[0].unwrap();
            for v in [card.min.x, card.min.y] {
                assert!(((v * ppp) - (v * ppp).round()).abs() < 1e-3, "{v} at {ppp}");
            }
        }
    }

    #[test]
    fn a_picture_is_made_once_then_only_moved_and_faded() {
        let near = plate(0.5, 0.5, "Ann", 7, 1.0);
        let (mut pictures, _, _) = made(std::slice::from_ref(&near), 1.25);
        assert_eq!(pictures.kept.len(), 1);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, SCREEN.size() / 1.25);
        let here = pictures
            .quick(std::slice::from_ref(&near), screen, 1.25)
            .unwrap();
        let moved = plate(0.25, 0.75, "Ann", 7, 1.0);
        let there = pictures
            .quick(std::slice::from_ref(&moved), screen, 1.25)
            .unwrap();
        let faded = Plate {
            opacity: 0.5,
            ..near.clone()
        };
        let dim = pictures
            .quick(std::slice::from_ref(&faded), screen, 1.25)
            .unwrap();
        let mesh = |c: &[ClippedPrimitive]| match &c[0].primitive {
            Primitive::Mesh(m) => m.clone(),
            _ => panic!("a mesh"),
        };
        let (a, b, c) = (mesh(&here), mesh(&there), mesh(&dim));
        assert_eq!(a.indices, b.indices);
        assert_eq!(a.vertices.len(), b.vertices.len());
        let shift = b.vertices[0].pos - a.vertices[0].pos;
        assert!(shift.length() > 100.0);
        for ((a, b), c) in a.vertices.iter().zip(&b.vertices).zip(&c.vertices) {
            assert!(
                (b.pos - a.pos - shift).length() < 1e-3,
                "the same shape, moved"
            );
            assert_eq!((a.uv, a.pos), (c.uv, c.pos));
            assert_eq!(c.color, a.color.gamma_multiply(0.5));
        }
        assert!(
            a.vertices.iter().any(|v| v.uv != egui::epaint::WHITE_UV),
            "the name's letters"
        );
        // Another name, or another size, needs a frame of egui's.
        assert!(
            pictures
                .quick(&[plate(0.5, 0.5, "Bo", 7, 1.0)], screen, 1.25)
                .is_none()
        );
        assert!(
            pictures
                .quick(&[plate(0.5, 0.5, "Ann", 7, 0.8)], screen, 1.25)
                .is_none()
        );
        assert!(
            pictures
                .quick(std::slice::from_ref(&near), screen, 1.0)
                .is_none()
        );
    }

    #[test]
    fn a_picture_looks_as_the_frame_drew_it() {
        // What egui's own frame drew, and what the quick way draws, the same.
        let plates = [
            plate(0.5, 0.5, "Ann", 7, 1.0),
            plate(0.7, 0.4, "Bo", 12, 0.8),
        ];
        let (mut pictures, output, ctx) = made(&plates, 1.0);
        let drawn: Vec<_> = ctx
            .tessellate(output.shapes, 1.0)
            .into_iter()
            .filter_map(|c| match c.primitive {
                Primitive::Mesh(m) => Some(m),
                _ => None,
            })
            .collect();
        let quick = pictures.quick(&plates, SCREEN, 1.0).unwrap();
        let quick: Vec<_> = quick
            .into_iter()
            .map(|c| match c.primitive {
                Primitive::Mesh(m) => m,
                _ => panic!("a mesh"),
            })
            .collect();
        let points = |m: &[Mesh]| {
            m.iter()
                .flat_map(|m| m.vertices.iter().map(|v| (v.pos, v.color)))
                .collect::<Vec<_>>()
        };
        assert_eq!(points(&drawn), points(&quick));
    }

    #[test]
    fn a_new_font_texture_makes_every_picture_again() {
        let (mut pictures, _, _) = made(&[plate(0.5, 0.5, "Ann", 7, 1.0)], 1.0);
        let mut delta = egui::TexturesDelta::default();
        pictures.after(&delta);
        assert_eq!(pictures.kept.len(), 1, "nothing new: kept");
        let image = egui::ColorImage::filled([2, 2], Color32::WHITE);
        let font = delta.set.entry(egui::TextureId::default()).or_default();
        font.push(egui::epaint::ImageDelta::partial(
            [0, 0],
            image.clone(),
            Default::default(),
        ));
        pictures.after(&delta);
        assert_eq!(pictures.kept.len(), 1, "letters added: kept");
        let font = delta.set.entry(egui::TextureId::default()).or_default();
        font.push(egui::epaint::ImageDelta::full(image, Default::default()));
        pictures.after(&delta);
        assert!(pictures.kept.is_empty());
        delta.clear();
    }
}
