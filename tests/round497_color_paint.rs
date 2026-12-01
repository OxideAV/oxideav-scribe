//! `COLR` version 1 colour glyphs (paint graphs) through
//! `Face::color_paint_node` / `Face::color_glyph_node` /
//! `Face::glyph_node`.
//!
//! Two sources of graphs:
//!
//! * hand-built `COLR` version 1 + `CPAL` tables grafted onto DejaVu
//!   Sans Mono, so each test knows the exact graph it draws. Layouts
//!   follow the staged references: table directory —
//!   `docs/text/opentype/otspec-otff.html`; `COLR` header,
//!   BaseGlyphList, LayerList, ClipList and Paint formats —
//!   `docs/text/opentype/otspec-colr-v1-paint-graph.md` §2, §4, §6;
//!   `CPAL` — `docs/text/opentype/otspec-cpal.html`;
//! * the paint-graph test font `fixtures/test_glyphs-glyf_colr_1.ttf`
//!   (see `fixtures/COLOR-FONTS-APACHE-LICENSE.txt`), walked glyph by
//!   glyph.

use oxideav_core::{Node, Paint, Transform2D};
use oxideav_scribe::Face;

const DEJAVU_MONO: &[u8] = include_bytes!("fixtures/DejaVuSansMono.ttf");
const COLOR: &[u8] = include_bytes!("fixtures/test_glyphs-glyf_colr_1.ttf");

fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Re-pack `font` with `extra` tables added (replacing same-tag ones).
fn with_tables(font: &[u8], extra: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let num_tables = be16(font, 4) as usize;
    let mut tables: Vec<([u8; 4], Vec<u8>)> = (0..num_tables)
        .map(|i| {
            let rec = 12 + i * 16;
            let tag = [font[rec], font[rec + 1], font[rec + 2], font[rec + 3]];
            let offset = be32(font, rec + 8) as usize;
            let length = be32(font, rec + 12) as usize;
            (tag, font[offset..offset + length].to_vec())
        })
        .filter(|(tag, _)| !extra.iter().any(|(t, _)| t == tag))
        .collect();
    tables.extend(extra.iter().cloned());
    // Table records are sorted by tag.
    tables.sort_by_key(|table| table.0);

    let n = tables.len() as u16;
    let entry_selector = 15 - n.leading_zeros() as u16; // floor(log2 n)
    let search_range = (1u16 << entry_selector) * 16;
    let mut out = Vec::new();
    out.extend_from_slice(&font[0..4]); // sfntVersion
    out.extend_from_slice(&n.to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&(n * 16 - search_range).to_be_bytes());
    let mut offset = 12 + tables.len() * 16;
    let mut body = Vec::new();
    for (tag, data) in &tables {
        // Checksum: the table as big-endian u32 words, zero padded.
        let mut padded = data.clone();
        padded.resize(data.len().next_multiple_of(4), 0);
        let checksum = padded
            .chunks(4)
            .fold(0u32, |sum, w| sum.wrapping_add(be32(w, 0)));
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        // Tables begin on four-byte boundaries.
        offset += padded.len();
        body.extend_from_slice(&padded);
    }
    out.extend_from_slice(&body);
    out
}

/// `CPAL` version 0 with every palette `entries` RGBA colours long.
fn cpal_v0(palettes: &[&[[u8; 4]]]) -> Vec<u8> {
    let entries = palettes[0].len() as u16;
    let mut t = Vec::new();
    t.extend_from_slice(&0u16.to_be_bytes()); // version
    t.extend_from_slice(&entries.to_be_bytes()); // numPaletteEntries
    t.extend_from_slice(&(palettes.len() as u16).to_be_bytes());
    t.extend_from_slice(&(entries * palettes.len() as u16).to_be_bytes()); // numColorRecords
    t.extend_from_slice(&(12 + 2 * palettes.len() as u32).to_be_bytes()); // colorRecordsArrayOffset
    for i in 0..palettes.len() as u16 {
        t.extend_from_slice(&(i * entries).to_be_bytes()); // colorRecordIndices
    }
    for palette in palettes {
        for &[r, g, b, a] in *palette {
            t.extend_from_slice(&[b, g, r, a]); // ColorRecord is BGRA
        }
    }
    t
}

/// One Paint table of a hand-built graph. `child` / `source` /
/// `backdrop` are indices into the paint list and must be greater than
/// the paint's own index (offsets are unsigned).
#[derive(Clone, Copy)]
enum P {
    /// Format 1.
    Layers { count: u8, first: u32 },
    /// Format 2; `alpha` as F2DOT14 bits.
    Solid { entry: u16, alpha: i16 },
    /// Format 10.
    Glyph { child: usize, gid: u16 },
    /// Format 11.
    ColrGlyph { gid: u16 },
    /// Format 14.
    Translate { child: usize, dx: i16, dy: i16 },
    /// Format 16; factors as F2DOT14 bits.
    Scale { child: usize, sx: i16, sy: i16 },
    /// Format 24; angle as F2DOT14 bits (1.0 = 180°).
    Rotate { child: usize, angle: i16 },
    /// Format 28; angles as F2DOT14 bits.
    Skew { child: usize, x: i16, y: i16 },
    /// Format 32.
    Composite {
        source: usize,
        mode: u8,
        backdrop: usize,
    },
}

impl P {
    fn len(self) -> usize {
        match self {
            P::Layers { .. } => 6,
            P::Solid { .. } => 5,
            P::Glyph { .. } => 6,
            P::ColrGlyph { .. } => 3,
            P::Translate { .. } | P::Scale { .. } | P::Skew { .. } => 8,
            P::Rotate { .. } => 6,
            P::Composite { .. } => 8,
        }
    }
}

fn offset24(v: usize) -> [u8; 3] {
    let b = (v as u32).to_be_bytes();
    [b[1], b[2], b[3]]
}

/// `COLR` version 1: `roots` = (base glyph, paint index) sorted by
/// glyph id; `layers` = paint indices of the LayerList; `clips` =
/// (glyph, xMin, yMin, xMax, yMax).
fn colr_v1(
    roots: &[(u16, usize)],
    layers: &[usize],
    paints: &[P],
    clips: &[(u16, [i16; 4])],
) -> Vec<u8> {
    const HEADER: usize = 34;
    let base_list = HEADER;
    let layer_list = base_list + 4 + 6 * roots.len();
    let paint_area = layer_list + 4 + 4 * layers.len();
    let mut at = Vec::with_capacity(paints.len());
    let mut end = paint_area;
    for p in paints {
        at.push(end);
        end += p.len();
    }
    let clip_list = end;

    let mut t = Vec::new();
    t.extend_from_slice(&1u16.to_be_bytes()); // version
    t.extend_from_slice(&0u16.to_be_bytes()); // numBaseGlyphRecords
    t.extend_from_slice(&0u32.to_be_bytes()); // baseGlyphRecordsOffset
    t.extend_from_slice(&0u32.to_be_bytes()); // layerRecordsOffset
    t.extend_from_slice(&0u16.to_be_bytes()); // numLayerRecords
    t.extend_from_slice(&(base_list as u32).to_be_bytes());
    t.extend_from_slice(&(layer_list as u32).to_be_bytes());
    let clip_offset = if clips.is_empty() {
        0
    } else {
        clip_list as u32
    };
    t.extend_from_slice(&clip_offset.to_be_bytes());
    t.extend_from_slice(&0u32.to_be_bytes()); // varIndexMapOffset
    t.extend_from_slice(&0u32.to_be_bytes()); // itemVariationStoreOffset
    assert_eq!(t.len(), HEADER);

    t.extend_from_slice(&(roots.len() as u32).to_be_bytes());
    for &(gid, paint) in roots {
        t.extend_from_slice(&gid.to_be_bytes());
        t.extend_from_slice(&((at[paint] - base_list) as u32).to_be_bytes());
    }
    t.extend_from_slice(&(layers.len() as u32).to_be_bytes());
    for &paint in layers {
        t.extend_from_slice(&((at[paint] - layer_list) as u32).to_be_bytes());
    }
    for (i, p) in paints.iter().enumerate() {
        let rel = |child: usize| {
            assert!(child > i, "children come after their parent");
            offset24(at[child] - at[i])
        };
        match *p {
            P::Layers { count, first } => {
                t.extend_from_slice(&[1, count]);
                t.extend_from_slice(&first.to_be_bytes());
            }
            P::Solid { entry, alpha } => {
                t.push(2);
                t.extend_from_slice(&entry.to_be_bytes());
                t.extend_from_slice(&alpha.to_be_bytes());
            }
            P::Glyph { child, gid } => {
                t.push(10);
                t.extend_from_slice(&rel(child));
                t.extend_from_slice(&gid.to_be_bytes());
            }
            P::ColrGlyph { gid } => {
                t.push(11);
                t.extend_from_slice(&gid.to_be_bytes());
            }
            P::Translate { child, dx, dy } => {
                t.push(14);
                t.extend_from_slice(&rel(child));
                t.extend_from_slice(&dx.to_be_bytes());
                t.extend_from_slice(&dy.to_be_bytes());
            }
            P::Scale { child, sx, sy } => {
                t.push(16);
                t.extend_from_slice(&rel(child));
                t.extend_from_slice(&sx.to_be_bytes());
                t.extend_from_slice(&sy.to_be_bytes());
            }
            P::Rotate { child, angle } => {
                t.push(24);
                t.extend_from_slice(&rel(child));
                t.extend_from_slice(&angle.to_be_bytes());
            }
            P::Skew { child, x, y } => {
                t.push(28);
                t.extend_from_slice(&rel(child));
                t.extend_from_slice(&x.to_be_bytes());
                t.extend_from_slice(&y.to_be_bytes());
            }
            P::Composite {
                source,
                mode,
                backdrop,
            } => {
                t.push(32);
                t.extend_from_slice(&rel(source));
                t.push(mode);
                t.extend_from_slice(&rel(backdrop));
            }
        }
    }
    assert_eq!(t.len(), clip_list);
    if !clips.is_empty() {
        t.push(1); // format
        t.extend_from_slice(&(clips.len() as u32).to_be_bytes());
        let boxes = 5 + 7 * clips.len();
        for (i, &(gid, _)) in clips.iter().enumerate() {
            t.extend_from_slice(&gid.to_be_bytes()); // startGlyphID
            t.extend_from_slice(&gid.to_be_bytes()); // endGlyphID
            t.extend_from_slice(&offset24(boxes + 9 * i));
        }
        for &(_, corners) in clips {
            t.push(1); // ClipBoxFormat1
            for v in corners {
                t.extend_from_slice(&v.to_be_bytes());
            }
        }
    }
    t
}

const RED: [u8; 4] = [220, 20, 30, 255];
const GREEN: [u8; 4] = [10, 200, 40, 128];
const INK: [u8; 4] = [7, 8, 9, 200];

/// F2DOT14 bits of `v`.
fn f2dot14(v: f32) -> i16 {
    (v * 16384.0).round() as i16
}

fn gid(face: &Face, ch: char) -> u16 {
    face.with_font(|f| f.glyph_index(ch)).unwrap().unwrap()
}

struct Glyphs {
    a: u16,
    b: u16,
    c: u16,
    d: u16,
    e: u16,
    o: u16,
    x: u16,
    space: u16,
}

fn glyphs() -> Glyphs {
    let plain = Face::from_ttf_bytes(DEJAVU_MONO.to_vec()).unwrap();
    let g = Glyphs {
        a: gid(&plain, 'A'),
        b: gid(&plain, 'B'),
        c: gid(&plain, 'C'),
        d: gid(&plain, 'D'),
        e: gid(&plain, 'E'),
        o: gid(&plain, 'O'),
        x: gid(&plain, 'x'),
        space: gid(&plain, ' '),
    };
    assert!(g.a < g.b && g.b < g.c && g.c < g.d && g.d < g.e);
    g
}

fn face_with(colr: Vec<u8>) -> Face {
    let bytes = with_tables(
        DEJAVU_MONO,
        &[(*b"COLR", colr), (*b"CPAL", cpal_v0(&[&[RED, GREEN]]))],
    );
    Face::from_ttf_bytes(bytes).unwrap()
}

/// The children of the outer pixel-space group of a paint-graph node.
fn unwrap_outer(node: &Node, size_px: f32, upem: u16) -> &[Node] {
    let Node::Group(outer) = node else {
        panic!("outer group expected, got {node:?}");
    };
    let scale = size_px / f32::from(upem);
    assert_eq!(outer.transform, Transform2D::scale(scale, -scale));
    assert!(outer.clip.is_none());
    &outer.children
}

fn solid(node: &Node) -> [u8; 4] {
    let Node::Path(p) = node else {
        panic!("filled path expected, got {node:?}");
    };
    match p.fill {
        Some(Paint::Solid(c)) => [c.r, c.g, c.b, c.a],
        ref other => panic!("solid fill expected, got {other:?}"),
    }
}

/// 'A' = layers [ O red ; translate(100, 50) of x in the foreground
/// colour at half alpha, its solid sitting under a scale ].
#[test]
fn layers_solids_and_transforms_become_groups_and_paths() {
    let g = glyphs();
    let paints = [
        P::Layers { count: 2, first: 0 },
        P::Glyph { child: 2, gid: g.o },
        P::Solid {
            entry: 0,
            alpha: f2dot14(1.0),
        },
        P::Translate {
            child: 4,
            dx: 100,
            dy: 50,
        },
        P::Glyph { child: 5, gid: g.x },
        P::Scale {
            child: 6,
            sx: f2dot14(1.5),
            sy: f2dot14(1.5),
        },
        P::Solid {
            entry: 0xFFFF,
            alpha: f2dot14(0.5),
        },
    ];
    let face = face_with(colr_v1(&[(g.a, 0)], &[1, 3], &paints, &[]));
    assert!(face.has_color_paint_graphs());
    let upem = face.units_per_em();

    let node = face.color_paint_node(g.a, 32.0, 0, INK).unwrap();
    let [Node::Group(layers)] = unwrap_outer(&node, 32.0, upem) else {
        panic!("one layer group expected");
    };
    assert_eq!(layers.transform, Transform2D::identity());
    assert_eq!(layers.children.len(), 2);

    // Bottom layer: the outline of 'O', in font units, palette red.
    assert_eq!(solid(&layers.children[0]), RED);
    let Node::Path(bottom) = &layers.children[0] else {
        unreachable!()
    };
    assert_eq!(bottom.path.commands, face.glyph_path(g.o).unwrap().commands);

    // Top layer: a translation group around 'x' in the foreground
    // colour, alpha 200 × 0.5.
    let Node::Group(moved) = &layers.children[1] else {
        panic!("translation group expected");
    };
    assert_eq!(moved.transform, Transform2D::translate(100.0, 50.0));
    assert_eq!(solid(&moved.children[0]), [INK[0], INK[1], INK[2], 100]);
    let Node::Path(top) = &moved.children[0] else {
        unreachable!()
    };
    assert_eq!(top.path.commands, face.glyph_path(g.x).unwrap().commands);

    // The general entry points pick the graph up, with the default
    // palette and a black foreground.
    let via_color = face.color_glyph_node(g.a, 32.0, 0, INK).unwrap();
    assert_eq!(format!("{via_color:?}"), format!("{node:?}"));
    let via_glyph = face.glyph_node(g.a, 32.0).unwrap();
    let [Node::Group(layers)] = unwrap_outer(&via_glyph, 32.0, upem) else {
        panic!("one layer group expected");
    };
    let Node::Group(moved) = &layers.children[1] else {
        panic!("translation group expected");
    };
    assert_eq!(solid(&moved.children[0]), [0, 0, 0, 128]);
    let shared = face.glyph_node_shared(g.a, 32.0).unwrap();
    assert_eq!(format!("{shared:?}"), format!("{via_glyph:?}"));

    // A glyph without a paint record is not a colour glyph.
    assert!(face.color_paint_node(g.b, 32.0, 0, INK).is_none());
    assert!(matches!(face.glyph_node(g.b, 32.0), Some(Node::Path(_))));
    for size in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert!(face.color_paint_node(g.a, size, 0, INK).is_none());
    }
}

/// A rotation by 90° counter-clockwise about the origin maps (x, y) to
/// (−y, x) in the font's Y-up space; a glyph under a non-solid child
/// becomes a clip; a clip box wraps the whole glyph.
#[test]
fn rotation_clip_and_clip_box() {
    let g = glyphs();
    let paints = [
        // 'A': O clips a rotated x in green.
        P::Glyph { child: 1, gid: g.o },
        P::Rotate {
            child: 2,
            angle: f2dot14(0.5),
        },
        P::Glyph { child: 3, gid: g.x },
        P::Solid {
            entry: 1,
            alpha: f2dot14(0.5),
        },
    ];
    let face = face_with(colr_v1(
        &[(g.a, 0)],
        &[],
        &paints,
        &[(g.a, [-10, -20, 900, 1500])],
    ));
    let node = face.color_paint_node(g.a, 20.0, 0, INK).unwrap();
    let [Node::Group(boxed)] = unwrap_outer(&node, 20.0, face.units_per_em()) else {
        panic!("clip-box group expected");
    };
    let clip_box = boxed.clip.as_ref().expect("the glyph has a clip box");
    assert_eq!(
        format!("{:?}", clip_box.commands),
        format!("{:?}", {
            let mut p = oxideav_core::Path::new();
            p.move_to(oxideav_core::Point::new(-10.0, -20.0))
                .line_to(oxideav_core::Point::new(900.0, -20.0))
                .line_to(oxideav_core::Point::new(900.0, 1500.0))
                .line_to(oxideav_core::Point::new(-10.0, 1500.0))
                .close();
            p.commands
        })
    );
    let [Node::Group(clipped)] = boxed.children.as_slice() else {
        panic!("outline clip group expected");
    };
    assert_eq!(
        clipped.clip.as_ref().unwrap().commands,
        face.glyph_path(g.o).unwrap().commands
    );
    let [Node::Group(rotated)] = clipped.children.as_slice() else {
        panic!("rotation group expected");
    };
    let t = rotated.transform;
    // (1, 0) → (0, 1); (0, 1) → (−1, 0).
    assert!(t.a.abs() < 1e-6 && (t.b - 1.0).abs() < 1e-6);
    assert!((t.c + 1.0).abs() < 1e-6 && t.d.abs() < 1e-6);
    assert!(t.e.abs() < 1e-4 && t.f.abs() < 1e-4);
    // GREEN's own alpha (128) times the paint's 0.5.
    assert_eq!(
        solid(&rotated.children[0]),
        [GREEN[0], GREEN[1], GREEN[2], 64]
    );
}

/// Composite modes that need no blending: clear paints nothing, source
/// and destination pick one side, source-over stacks them.
#[test]
fn trivial_composite_modes() {
    let g = glyphs();
    let build = |mode: u8| {
        let paints = [
            P::Composite {
                source: 1,
                mode,
                backdrop: 3,
            },
            P::Glyph { child: 2, gid: g.o },
            P::Solid {
                entry: 0,
                alpha: f2dot14(1.0),
            },
            P::Glyph { child: 4, gid: g.x },
            P::Solid {
                entry: 1,
                alpha: f2dot14(1.0),
            },
        ];
        face_with(colr_v1(&[(g.a, 0)], &[], &paints, &[]))
    };
    // 0 = clear: nothing to draw, the glyph falls back to its outline.
    let face = build(0);
    assert!(face.color_paint_node(g.a, 16.0, 0, INK).is_none());
    assert!(matches!(face.glyph_node(g.a, 16.0), Some(Node::Path(_))));
    // 1 = source, 2 = destination.
    for (mode, color) in [(1u8, RED), (2, GREEN)] {
        let face = build(mode);
        let node = face.color_paint_node(g.a, 16.0, 0, INK).unwrap();
        let [only] = unwrap_outer(&node, 16.0, face.units_per_em()) else {
            panic!("one path expected");
        };
        assert_eq!(solid(only), color);
    }
    // 3 = source over: backdrop below, source above.
    let face = build(3);
    let node = face.color_paint_node(g.a, 16.0, 0, INK).unwrap();
    let [Node::Group(stack)] = unwrap_outer(&node, 16.0, face.units_per_em()) else {
        panic!("stack expected");
    };
    assert_eq!(solid(&stack.children[0]), GREEN);
    assert_eq!(solid(&stack.children[1]), RED);
    // 23 = multiply: needs blending, not drawn from the graph.
    let face = build(23);
    assert!(face.color_paint_node(g.a, 16.0, 0, INK).is_none());
    assert!(matches!(face.glyph_node(g.a, 16.0), Some(Node::Path(_))));
}

/// Graphs this crate does not draw, and graphs that are not
/// well-formed, fall back to the plain outline instead of failing.
#[test]
fn undrawable_and_malformed_graphs_fall_back() {
    let g = glyphs();
    let paints = [
        // 0 — 'A': a glyph reference to itself (a cycle).
        P::ColrGlyph { gid: g.a },
        // 1 — 'B': a skew over real content.
        P::Glyph { child: 2, gid: g.o },
        P::Skew {
            child: 3,
            x: f2dot14(0.25),
            y: 0,
        },
        P::Glyph { child: 4, gid: g.x },
        P::Solid {
            entry: 0,
            alpha: f2dot14(1.0),
        },
        // 5 — 'C': a solid with no outline around it (unbounded).
        P::Solid {
            entry: 0,
            alpha: f2dot14(1.0),
        },
        // 6 — 'D': a reference to a glyph with no paint record.
        P::ColrGlyph { gid: g.x },
        // 7 — 'E': layers whose glyph has no outline, and a palette
        // entry the palette lacks: nothing to paint.
        P::Layers { count: 2, first: 0 },
        P::Glyph {
            child: 9,
            gid: g.space,
        },
        P::Solid {
            entry: 0,
            alpha: f2dot14(1.0),
        },
        P::Glyph {
            child: 11,
            gid: g.o,
        },
        P::Solid {
            entry: 9,
            alpha: f2dot14(1.0),
        },
    ];
    let face = face_with(colr_v1(
        &[(g.a, 0), (g.b, 1), (g.c, 5), (g.d, 6), (g.e, 7)],
        &[8, 10],
        &paints,
        &[],
    ));
    for glyph in [g.a, g.b, g.c, g.d, g.e] {
        assert!(
            face.color_paint_node(glyph, 24.0, 0, INK).is_none(),
            "glyph {glyph}"
        );
        // Still drawn: the plain outline.
        let Some(Node::Path(p)) = face.glyph_node(glyph, 24.0) else {
            panic!("glyph {glyph}: outline fallback expected");
        };
        assert!(!p.path.commands.is_empty());
    }
    // A skew over a solid changes nothing about the colour: drawn.
    let paints = [
        P::Glyph { child: 1, gid: g.o },
        P::Skew {
            child: 2,
            x: f2dot14(0.25),
            y: 0,
        },
        P::Solid {
            entry: 0,
            alpha: f2dot14(1.0),
        },
    ];
    let face = face_with(colr_v1(&[(g.a, 0)], &[], &paints, &[]));
    let node = face.color_paint_node(g.a, 24.0, 0, INK).unwrap();
    let [only] = unwrap_outer(&node, 24.0, face.units_per_em()) else {
        panic!("one path expected");
    };
    assert_eq!(solid(only), RED);
}

/// Every glyph of the paint-graph test font goes through the walker:
/// nothing panics, results are repeatable, a drawn graph is an outer
/// pixel-space group, and an undrawn one still yields the glyph's
/// outline (or nothing, for a glyph with no outline).
#[test]
fn test_font_walks_every_graph() {
    let face = Face::from_ttf_bytes(COLOR.to_vec()).unwrap();
    assert!(face.has_color_paint_graphs());
    let count = face.with_font(|f| f.glyph_count()).unwrap();
    let upem = face.units_per_em();
    let (mut graphs, mut drawn) = (0usize, 0usize);
    for glyph in 0..count {
        let has_graph = face
            .with_font(|f| f.color_paint_root(glyph).is_some())
            .unwrap();
        let node = face.color_paint_node(glyph, 40.0, 0, [0, 0, 0, 255]);
        assert_eq!(
            format!("{node:?}"),
            format!(
                "{:?}",
                face.color_paint_node(glyph, 40.0, 0, [0, 0, 0, 255])
            )
        );
        if !has_graph {
            assert!(node.is_none(), "glyph {glyph} has no paint record");
            continue;
        }
        graphs += 1;
        match &node {
            Some(n) => {
                drawn += 1;
                assert!(!unwrap_outer(n, 40.0, upem).is_empty());
                assert_eq!(
                    format!("{:?}", face.glyph_node(glyph, 40.0)),
                    format!("{node:?}")
                );
            }
            None => {
                // Outline or nothing — never a failure.
                let _ = face.glyph_node(glyph, 40.0);
            }
        }
    }
    println!("paint graphs: {graphs}, drawn from the graph: {drawn}");
    assert!(graphs > 0);
    assert_eq!((graphs, drawn), (GRAPHS, DRAWN));
}

/// Colour glyphs of the test font, and how many of them use only what
/// this crate draws (solid fills, clips, transforms, plain stacking).
const GRAPHS: usize = 200;
const DRAWN: usize = 7;

/// What keeps the other graphs of the test font from being drawn:
/// printed (run with `--nocapture`), and the tally pinned so a change
/// in what the walker accepts shows up here.
#[test]
fn test_font_blocking_paints() {
    use oxideav_ttf::{CompositeMode, Paint as GlyphPaint, PaintRef};
    use std::collections::BTreeMap;

    fn visit(
        font: &oxideav_ttf::Font<'_>,
        paint: PaintRef,
        depth: usize,
        seen: &mut BTreeMap<&'static str, usize>,
    ) {
        if depth > 32 {
            return;
        }
        let Some(decoded) = font.color_paint(paint) else {
            *seen.entry("undecodable").or_default() += 1;
            return;
        };
        match decoded {
            GlyphPaint::ColrLayers { layers } => {
                for l in layers {
                    visit(font, l, depth + 1, seen);
                }
            }
            GlyphPaint::Solid { .. } => {}
            GlyphPaint::LinearGradient { .. } => *seen.entry("linear gradient").or_default() += 1,
            GlyphPaint::RadialGradient { .. } => *seen.entry("radial gradient").or_default() += 1,
            GlyphPaint::SweepGradient { .. } => *seen.entry("sweep gradient").or_default() += 1,
            GlyphPaint::Glyph { paint, .. } => visit(font, paint, depth + 1, seen),
            GlyphPaint::ColrGlyph { glyph_id } => {
                if let Some(root) = font.color_paint_root(glyph_id) {
                    visit(font, root, depth + 1, seen);
                }
            }
            GlyphPaint::Transform { paint, .. }
            | GlyphPaint::Translate { paint, .. }
            | GlyphPaint::Scale { paint, .. }
            | GlyphPaint::Rotate { paint, .. } => visit(font, paint, depth + 1, seen),
            GlyphPaint::Skew { paint, .. } => {
                *seen.entry("skew").or_default() += 1;
                visit(font, paint, depth + 1, seen);
            }
            GlyphPaint::Composite {
                source,
                mode,
                backdrop,
            } => {
                if !matches!(
                    mode,
                    CompositeMode::Clear
                        | CompositeMode::Src
                        | CompositeMode::Dest
                        | CompositeMode::SrcOver
                ) {
                    *seen.entry("composite mode").or_default() += 1;
                }
                visit(font, source, depth + 1, seen);
                visit(font, backdrop, depth + 1, seen);
            }
            _ => *seen.entry("other").or_default() += 1,
        }
    }

    let face = Face::from_ttf_bytes(COLOR.to_vec()).unwrap();
    let count = face.with_font(|f| f.glyph_count()).unwrap();
    // Glyphs whose graph contains at least one paint of each kind.
    let mut glyphs_with: BTreeMap<&'static str, usize> = BTreeMap::new();
    face.with_font(|font| {
        for glyph in 0..count {
            let Some(root) = font.color_paint_root(glyph) else {
                continue;
            };
            let mut seen = BTreeMap::new();
            visit(font, root, 0, &mut seen);
            for kind in seen.keys() {
                *glyphs_with.entry(kind).or_default() += 1;
            }
        }
    })
    .unwrap();
    println!("glyphs whose graph contains: {glyphs_with:?}");
    let tally: Vec<(&str, usize)> = glyphs_with.into_iter().collect();
    assert_eq!(
        tally,
        [
            ("composite mode", 51),
            ("linear gradient", 28),
            ("radial gradient", 14),
            ("skew", 6),
            ("sweep gradient", 98),
        ]
    );
}
