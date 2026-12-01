//! `COLR` version 1 colour glyphs — paint graphs — as vector nodes.
//!
//! A version 1 colour glyph is a directed acyclic graph of Paint
//! tables rooted at the glyph's BaseGlyphPaintRecord
//! (`docs/text/opentype/otspec-colr-v1-paint-graph.md` §4, §6). The
//! font parser decodes the tables (at the installed variation
//! instance); this module walks the graph in the order of the staged
//! rendering algorithm (§8) and builds the equivalent
//! [`oxideav_core::Node`] tree:
//!
//! | Paint | Node |
//! |-------|------|
//! | PaintColrLayers | a [`Group`] of the layers, bottom first |
//! | PaintGlyph over a PaintSolid (through any transforms) | the outline as a filled [`Node::Path`] |
//! | PaintGlyph over anything else | a [`Group`] clipped to the outline |
//! | PaintColrGlyph | the referenced glyph's graph |
//! | PaintTransform / Translate / Scale / Rotate (and the around-centre and variable forms) | a [`Group`] with that transform |
//! | PaintComposite, modes clear / source / destination / source-over | nothing / the source / the backdrop / backdrop then source |
//! | the glyph's ClipBox | a clipping [`Group`] around the whole glyph |
//!
//! The tree is built in font units, Y up — the space the Paint tables
//! are written in — under one outer group whose transform scales to
//! pixels and flips to Y down, so the node has the same origin and
//! orientation as every other [`Face::glyph_node`] result.
//!
//! ## What is not rendered
//!
//! A graph that needs any of the following makes
//! [`Face::color_paint_node`] return `None`, and the glyph is drawn
//! from its version 0 layer stack or its plain outline instead:
//!
//! * gradient fills (PaintLinearGradient, PaintRadialGradient,
//!   PaintSweepGradient) — the staged reference gives their fields
//!   but not the geometry of the linear gradient's rotation point, the
//!   two-circle radial construction or the sweep's colour-line
//!   extension;
//! * PaintSkew — the direction of a positive skew angle is not given;
//! * PaintComposite in the remaining Porter-Duff and blend modes —
//!   they need a compositing node the scene vocabulary does not have;
//! * a graph that is not bounded, not acyclic, deeper than
//!   64 tables or larger than 4096 tables.

use crate::color::Rgba;
use crate::face::Face;
use oxideav_core::{FillRule, Group, Node, Paint, Path, PathNode, Point, Transform2D};
use oxideav_ttf::{CompositeMode, Font, Paint as GlyphPaint, PaintRef};

/// `paletteIndex` value meaning "the text foreground colour".
const FOREGROUND_ENTRY: u16 = 0xFFFF;

/// Deepest chain of Paint tables followed from a glyph's root.
const MAX_DEPTH: usize = 64;

/// Most Paint tables decoded for one colour glyph (a graph may reuse
/// a sub-graph many times; this bounds the expanded tree).
const MAX_PAINTS: u32 = 4096;

/// The graph cannot be drawn by this module (see the module docs);
/// the caller falls back.
struct NotRendered;

/// State of one walk over a colour glyph's graph.
struct Walk<'f, 'a> {
    face: &'f Face,
    font: &'f Font<'a>,
    palette: u16,
    foreground: Rgba,
    /// Paint tables on the path from the root to the current one.
    path: Vec<u32>,
    /// Paint tables still allowed to be decoded.
    budget: u32,
}

impl Walk<'_, '_> {
    /// Decode `paint`, charging the budget.
    fn decode(&mut self, paint: PaintRef) -> Result<GlyphPaint, NotRendered> {
        self.budget = self.budget.checked_sub(1).ok_or(NotRendered)?;
        self.font.color_paint(paint).ok_or(NotRendered)
    }

    /// The colour of a palette reference with the Paint table's alpha
    /// applied (§5). `None`: the palette has no such entry, so nothing
    /// is painted.
    fn color(&self, palette_index: u16, alpha: f32) -> Option<oxideav_core::Rgba> {
        let [r, g, b, a] = if palette_index == FOREGROUND_ENTRY {
            let [r, g, b, a] = self.foreground;
            let a = (f32::from(a) * alpha.clamp(0.0, 1.0)).round() as u8;
            [r, g, b, a]
        } else {
            self.font
                .colr_effective_color(self.palette, palette_index, alpha)?
        };
        Some(oxideav_core::Rgba::new(r, g, b, a))
    }

    /// If the sub-graph at `paint` is a solid fill — a PaintSolid,
    /// possibly under transforms, which do not change a uniform colour
    /// — its colour reference `(paletteIndex, alpha)`.
    fn solid_fill(&mut self, mut paint: PaintRef) -> Result<Option<(u16, f32)>, NotRendered> {
        for _ in 0..MAX_DEPTH {
            paint = match self.decode(paint)? {
                GlyphPaint::Solid {
                    palette_index,
                    alpha,
                } => return Ok(Some((palette_index, alpha))),
                GlyphPaint::Transform { paint, .. }
                | GlyphPaint::Translate { paint, .. }
                | GlyphPaint::Scale { paint, .. }
                | GlyphPaint::Rotate { paint, .. }
                | GlyphPaint::Skew { paint, .. } => paint,
                _ => return Ok(None),
            };
        }
        Err(NotRendered)
    }

    /// The node for the sub-graph at `paint`; `Ok(None)` when it
    /// paints nothing.
    fn node(&mut self, paint: PaintRef) -> Result<Option<Node>, NotRendered> {
        if self.path.len() >= MAX_DEPTH || self.path.contains(&paint.0) {
            // Too deep, or a cycle: not a well-formed colour glyph.
            return Err(NotRendered);
        }
        self.path.push(paint.0);
        let built = self.build(paint);
        self.path.pop();
        built
    }

    fn build(&mut self, paint: PaintRef) -> Result<Option<Node>, NotRendered> {
        match self.decode(paint)? {
            GlyphPaint::ColrLayers { layers } => {
                let mut children = Vec::with_capacity(layers.len());
                for layer in layers {
                    children.extend(self.node(layer)?);
                }
                Ok(group(Transform2D::identity(), None, children))
            }
            GlyphPaint::Glyph { paint, glyph_id } => {
                // The outline, in font units; a glyph without one
                // clips everything away.
                let Some(outline) = self.face.glyph_path_shared(glyph_id) else {
                    return Ok(None);
                };
                if let Some((palette_index, alpha)) = self.solid_fill(paint)? {
                    let Some(color) = self.color(palette_index, alpha) else {
                        return Ok(None);
                    };
                    return Ok(Some(Node::Path(PathNode {
                        path: Path::clone(&outline),
                        fill: Some(Paint::Solid(color)),
                        stroke: None,
                        fill_rule: FillRule::NonZero,
                    })));
                }
                let Some(child) = self.node(paint)? else {
                    return Ok(None);
                };
                Ok(group(
                    Transform2D::identity(),
                    Some(Path::clone(&outline)),
                    vec![child],
                ))
            }
            GlyphPaint::ColrGlyph { glyph_id } => {
                // No paint record for the glyph: not well-formed (§6,
                // format 11).
                let root = self.font.color_paint_root(glyph_id).ok_or(NotRendered)?;
                self.node(root)
            }
            GlyphPaint::Transform { paint, transform } => {
                // x' = xx·x + xy·y + dx ; y' = yx·x + yy·y + dy.
                let t = Transform2D {
                    a: transform.xx,
                    b: transform.yx,
                    c: transform.xy,
                    d: transform.yy,
                    e: transform.dx,
                    f: transform.dy,
                };
                self.transformed(paint, t)
            }
            GlyphPaint::Translate { paint, dx, dy } => {
                self.transformed(paint, Transform2D::translate(dx, dy))
            }
            GlyphPaint::Scale {
                paint,
                scale_x,
                scale_y,
                center_x,
                center_y,
            } => {
                // Scale about the centre: p' = c + S·(p − c).
                let t = Transform2D {
                    a: scale_x,
                    b: 0.0,
                    c: 0.0,
                    d: scale_y,
                    e: center_x - scale_x * center_x,
                    f: center_y - scale_y * center_y,
                };
                self.transformed(paint, t)
            }
            GlyphPaint::Rotate {
                paint,
                angle_degrees,
                center_x,
                center_y,
            } => {
                // Counter-clockwise in the font's Y-up space, about
                // the centre: p' = c + R·(p − c).
                let (sin, cos) = angle_degrees.to_radians().sin_cos();
                let t = Transform2D {
                    a: cos,
                    b: sin,
                    c: -sin,
                    d: cos,
                    e: center_x - cos * center_x + sin * center_y,
                    f: center_y - sin * center_x - cos * center_y,
                };
                self.transformed(paint, t)
            }
            GlyphPaint::Composite {
                source,
                mode,
                backdrop,
            } => match mode {
                CompositeMode::Clear => Ok(None),
                CompositeMode::Src => self.node(source),
                CompositeMode::Dest => self.node(backdrop),
                CompositeMode::SrcOver => {
                    // Backdrop first, then the source over it.
                    let mut children = Vec::with_capacity(2);
                    children.extend(self.node(backdrop)?);
                    children.extend(self.node(source)?);
                    Ok(group(Transform2D::identity(), None, children))
                }
                _ => Err(NotRendered),
            },
            // A solid or gradient outside a PaintGlyph fills the whole
            // plane (not bounded); gradients, skews and paint formats
            // this crate does not know are not drawn (module docs).
            _ => Err(NotRendered),
        }
    }

    fn transformed(
        &mut self,
        paint: PaintRef,
        transform: Transform2D,
    ) -> Result<Option<Node>, NotRendered> {
        let children: Vec<Node> = self.node(paint)?.into_iter().collect();
        Ok(group(transform, None, children))
    }
}

/// A group of `children`, or nothing when there are none.
fn group(transform: Transform2D, clip: Option<Path>, children: Vec<Node>) -> Option<Node> {
    if children.is_empty() {
        return None;
    }
    Some(Node::Group(Group {
        transform,
        clip,
        children,
        ..Group::default()
    }))
}

/// The rectangle `x_min..x_max` × `y_min..y_max` as a closed path.
fn rect_path(x_min: f32, y_min: f32, x_max: f32, y_max: f32) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(x_min, y_min))
        .line_to(Point::new(x_max, y_min))
        .line_to(Point::new(x_max, y_max))
        .line_to(Point::new(x_min, y_max))
        .close();
    path
}

impl Face {
    /// `true` when this face's `COLR` table defines colour glyphs as
    /// version 1 paint graphs (it may define version 0 layer stacks as
    /// well).
    pub fn has_color_paint_graphs(&self) -> bool {
        self.ttf().map(|f| f.has_colr_v1()).unwrap_or(false)
    }

    /// The version 1 colour glyph `glyph_id` — its paint graph — as a
    /// render-ready node in the same Y-down pixel space at `size_px`
    /// as [`Face::glyph_node`]: an outer [`Group`] that scales font
    /// units to pixels and flips the Y axis, holding the graph's
    /// layers, clips and transforms in font units.
    ///
    /// Colours come from palette `palette`; a reference to the text
    /// foreground colour is painted with `foreground` (straight-alpha
    /// RGBA) scaled by the reference's own alpha. Layers whose palette
    /// entry the palette lacks, and layers whose glyph has no outline,
    /// are left out.
    ///
    /// Returns `None` when `glyph_id` has no paint graph, when the
    /// graph paints nothing, when it uses a paint this crate does not
    /// draw (gradients, skews, most compositing modes — see the
    /// [module docs](crate::color_paint)), when it is not well-formed
    /// (unbounded, cyclic, oversized), or for a non-positive /
    /// non-finite `size_px`. [`Face::color_glyph_node`] and
    /// [`Face::glyph_node`] then fall back to the glyph's version 0
    /// layers or its plain outline.
    pub fn color_paint_node(
        &self,
        glyph_id: u16,
        size_px: f32,
        palette: u16,
        foreground: Rgba,
    ) -> Option<Node> {
        if size_px <= 0.0 || !size_px.is_finite() {
            return None;
        }
        let font = self.ttf().ok()?;
        let root = font.color_paint_root(glyph_id)?;
        // "A version-1 color glyph definition must be bounded" (§9).
        if font.color_glyph_is_bounded(glyph_id) != Some(true) {
            return None;
        }
        let mut walk = Walk {
            face: self,
            font,
            palette,
            foreground,
            path: Vec::new(),
            budget: MAX_PAINTS,
        };
        let mut content = walk.node(root).ok().flatten()?;
        // "Content outside the clip box must not render" (§4).
        if let Some(clip) = font.color_clip_box(glyph_id) {
            content = Node::Group(Group {
                clip: Some(rect_path(
                    clip.x_min as f32,
                    clip.y_min as f32,
                    clip.x_max as f32,
                    clip.y_max as f32,
                )),
                children: vec![content],
                ..Group::default()
            });
        }
        let scale = size_px / f32::from(self.units_per_em().max(1));
        Some(Node::Group(Group {
            transform: Transform2D::scale(scale, -scale),
            children: vec![content],
            ..Group::default()
        }))
    }
}
