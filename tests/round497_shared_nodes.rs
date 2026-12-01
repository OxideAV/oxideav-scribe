//! Shared, position-free glyph nodes and their cache identity:
//! `Face::glyph_node_shared`, `Face::glyph_cache_key`,
//! `Shaper::shape_to_nodes`, the process-wide default outline cache,
//! and the per-instance positioning memo behind shaping at a
//! variation instance.

use oxideav_core::Node;
use oxideav_scribe::{Face, FaceChain, OutlineCache, Shaper};
use std::sync::Arc;

const DEJAVU: &[u8] = include_bytes!("fixtures/DejaVuSans.ttf");
const INTER: &[u8] = include_bytes!("fixtures/InterVariable.ttf");
const SOURCE_SANS: &[u8] = include_bytes!("fixtures/SourceSans3-Regular.otf");
const COLOR: &[u8] = include_bytes!("fixtures/test_glyphs-glyf_colr_1.ttf");

const TEXT: &str = "Sphinx of black quartz, judge my vow! AV To fi é ế";
const ARABIC: &str = "الخطّ العربي فنٌّ وتصميم لا إله";

fn ttf(bytes: &[u8]) -> Face {
    Face::from_ttf_bytes(bytes.to_vec()).unwrap()
}

fn private(face: Face) -> (Face, Arc<OutlineCache>) {
    let cache = Arc::new(OutlineCache::default());
    (face.with_outline_cache(cache.clone()), cache)
}

fn debug<T: std::fmt::Debug>(v: &T) -> String {
    format!("{v:?}")
}

fn glyph_count(face: &Face) -> u16 {
    match face.kind() {
        oxideav_scribe::FaceKind::Otf => face.with_otf_font(|f| f.glyph_count()).unwrap(),
        _ => face.with_font(|f| f.glyph_count()).unwrap(),
    }
}

#[test]
fn a_new_face_uses_the_process_wide_cache() {
    let face = ttf(DEJAVU);
    assert!(Arc::ptr_eq(
        face.outline_cache().unwrap(),
        OutlineCache::process_default()
    ));
    let otf = Face::from_otf_bytes(SOURCE_SANS.to_vec()).unwrap();
    assert!(Arc::ptr_eq(
        otf.outline_cache().unwrap(),
        OutlineCache::process_default()
    ));
    let mut face = face;
    face.set_outline_cache(None);
    assert!(face.outline_cache().is_none());
    // Still draws, just keeps nothing.
    let a = face.with_font(|f| f.glyph_index('A')).unwrap().unwrap();
    let one = face.glyph_node_shared(a, 20.0).unwrap();
    let two = face.glyph_node_shared(a, 20.0).unwrap();
    assert!(!Arc::ptr_eq(&one, &two));
    assert_eq!(debug(&one), debug(&two));
}

/// The shared node is exactly the node `glyph_node` builds, for every
/// glyph of every flavour, cached or not, first call or repeat.
#[test]
fn shared_nodes_equal_owned_nodes() {
    let faces: Vec<Face> = vec![
        ttf(DEJAVU),
        Face::from_otf_bytes(SOURCE_SANS.to_vec()).unwrap(),
        ttf(COLOR),
        {
            let mut f = ttf(INTER);
            f.set_variation_coords(&[20.0, 650.0]).unwrap();
            f
        },
    ];
    for face in faces {
        let mut bare = face;
        bare.set_outline_cache(None);
        let n = glyph_count(&bare);
        // Every glyph of the small fonts, a spread of the large ones.
        let step = (n / 400).max(1) as usize;
        let reference: Vec<(u16, f32, String)> = (0..n)
            .step_by(step)
            .flat_map(|g| [9.0f32, 16.5, 48.0].map(|s| (g, s, debug(&bare.glyph_node(g, s)))))
            .collect();
        let (cached, cache) = private(bare);
        for (g, s, want) in &reference {
            let first = cached.glyph_node_shared(*g, *s);
            assert_eq!(&debug(&first.as_deref()), want, "glyph {g} at {s}");
            let again = cached.glyph_node_shared(*g, *s);
            match (&first, &again) {
                (Some(a), Some(b)) => assert!(Arc::ptr_eq(a, b), "glyph {g} at {s} not shared"),
                (None, None) => {}
                _ => panic!("glyph {g} at {s}: presence changed between calls"),
            }
            // The owned entry point agrees with a warm cache too.
            assert_eq!(&debug(&cached.glyph_node(*g, *s)), want);
        }
        let stats = cache.stats();
        assert!(stats.bytes <= cache.budget_bytes());
        assert!(stats.hits >= reference.len() as u64);
    }
}

#[test]
fn invalid_sizes_give_no_node() {
    let face = ttf(DEJAVU);
    for size in [0.0, -4.0, f32::NAN, f32::INFINITY] {
        assert!(face.glyph_node_shared(36, size).is_none());
    }
}

/// One node per (glyph, size, instance): sizes and instances do not
/// alias, and going back to an instance finds its node again.
#[test]
fn nodes_are_kept_per_size_and_instance() {
    let (mut face, _cache) = private(ttf(INTER));
    let a = face.with_font(|f| f.glyph_index('a')).unwrap().unwrap();
    let regular_16 = face.glyph_node_shared(a, 16.0).unwrap();
    let regular_17 = face.glyph_node_shared(a, 17.0).unwrap();
    assert_ne!(debug(&regular_16), debug(&regular_17));
    face.set_variation_coords(&[14.0, 900.0]).unwrap();
    let black_16 = face.glyph_node_shared(a, 16.0).unwrap();
    assert_ne!(debug(&regular_16), debug(&black_16));
    face.clear_variation_coords();
    assert!(Arc::ptr_eq(
        &regular_16,
        &face.glyph_node_shared(a, 16.0).unwrap()
    ));
    face.set_variation_coords(&[14.0, 900.0]).unwrap();
    assert!(Arc::ptr_eq(
        &black_16,
        &face.glyph_node_shared(a, 16.0).unwrap()
    ));
}

/// The cache key names the drawn glyph: content-derived, so equal
/// across loads; different per glyph, size and variation instance.
#[test]
fn cache_key_separates_variation_instances() {
    let mut a = ttf(INTER);
    let b = ttf(INTER);
    let gid = a.with_font(|f| f.glyph_index('g')).unwrap().unwrap();
    let default_key = a.glyph_cache_key(gid, 16.0);
    assert_eq!(default_key, b.glyph_cache_key(gid, 16.0));
    assert_ne!(default_key, a.glyph_cache_key(gid + 1, 16.0));
    assert_ne!(default_key, a.glyph_cache_key(gid, 16.5));

    a.set_variation_coords(&[14.0, 700.0]).unwrap();
    let bold_key = a.glyph_cache_key(gid, 16.0);
    assert_ne!(default_key, bold_key);
    let mut c = ttf(INTER);
    c.set_variation_coords(&[14.0, 700.0]).unwrap();
    assert_eq!(bold_key, c.glyph_cache_key(gid, 16.0));
    c.set_variation_coords(&[14.0, 701.0]).unwrap();
    assert_ne!(bold_key, c.glyph_cache_key(gid, 16.0));
    a.clear_variation_coords();
    assert_eq!(default_key, a.glyph_cache_key(gid, 16.0));

    // `shape_to_paths` carries the same keys.
    let mut chain = FaceChain::new(ttf(INTER));
    for coords in [None, Some([14.0f32, 700.0])] {
        if let Some(c) = coords {
            chain.face_mut(0).set_variation_coords(&c).unwrap();
        }
        let shaped = chain.shape("gag", 16.0).unwrap();
        let placed = Shaper::shape_to_paths(&chain, "gag", 16.0);
        assert_eq!(shaped.len(), placed.len());
        for (g, (_, node, _)) in shaped.iter().zip(&placed) {
            let Node::Group(group) = node else {
                panic!("glyph group expected");
            };
            assert_eq!(
                group.cache_key,
                Some(chain.primary().glyph_cache_key(g.glyph_id, 16.0))
            );
        }
    }
}

/// `shape_to_nodes` is `shape_to_paths` with shared nodes: same
/// glyphs, same positions, same keys, same geometry.
#[test]
fn shape_to_nodes_matches_shape_to_paths() {
    let chain = FaceChain::new(ttf(DEJAVU)).push_fallback(ttf(INTER));
    for text in [TEXT, ARABIC, "", " ", "a b"] {
        for size in [11.0f32, 32.0] {
            let paths = Shaper::shape_to_paths(&chain, text, size);
            let nodes = Shaper::shape_to_nodes(&chain, text, size);
            assert_eq!(paths.len(), nodes.len(), "{text:?}");
            for ((face_idx, group, transform), placed) in paths.iter().zip(&nodes) {
                assert_eq!(*face_idx, placed.face_idx);
                assert_eq!(debug(transform), debug(&placed.transform()));
                let Node::Group(group) = group else {
                    panic!("glyph group expected");
                };
                assert_eq!(group.cache_key, Some(placed.cache_key));
                assert_eq!(debug(&group.children[0]), debug(&*placed.node));
            }
        }
    }
    assert!(Shaper::shape_to_nodes(&chain, TEXT, 0.0).is_empty());
    assert!(Shaper::shape_to_nodes(&chain, TEXT, f32::NAN).is_empty());

    // Repeated glyphs share one allocation, across calls too.
    let (face, _cache) = private(ttf(DEJAVU));
    let chain = FaceChain::new(face);
    let first = Shaper::shape_to_nodes(&chain, "aaa", 20.0);
    let second = Shaper::shape_to_nodes(&chain, "a", 20.0);
    assert!(Arc::ptr_eq(&first[0].node, &first[2].node));
    assert!(Arc::ptr_eq(&first[0].node, &second[0].node));
    assert!(first[0].x < first[1].x && first[1].x < first[2].x);
    assert_eq!(first[0].cluster, 0);
    assert_eq!(first[2].cluster, 2);
}

/// Shaping at a variation instance keeps instance-dependent
/// positioning values per face. Moving a face between instances must
/// give what a face that only ever had that instance gives.
#[test]
fn instance_changes_do_not_leak_positioning() {
    let at = |coords: Option<[f32; 2]>| {
        let mut f = ttf(INTER);
        if let Some(c) = coords {
            f.set_variation_coords(&c).unwrap();
        }
        FaceChain::new(f)
    };
    let shape_all = |chain: &FaceChain| {
        [TEXT, ARABIC, "AVAVAV To To", "é ế ǘ"]
            .iter()
            .map(|t| {
                debug(&(
                    chain.shape(t, 18.0).ok(),
                    oxideav_scribe::layout::shape_visual_line(chain, t, 18.0, None)
                        .ok()
                        .map(|l| l.glyphs),
                ))
            })
            .collect::<Vec<_>>()
    };
    let instances = [
        None,
        Some([14.0, 700.0]),
        Some([32.0, 100.0]),
        Some([14.0, 900.0]),
    ];
    let fresh: Vec<Vec<String>> = instances.iter().map(|c| shape_all(&at(*c))).collect();
    assert_ne!(fresh[0], fresh[1], "the weight axis must move advances");

    let mut wandering = at(None);
    for round in 0..3 {
        for (i, coords) in instances.iter().enumerate() {
            match coords {
                Some(c) => wandering.face_mut(0).set_variation_coords(c).unwrap(),
                None => wandering.face_mut(0).clear_variation_coords(),
            }
            // Twice: once filling the memo, once reading it.
            assert_eq!(
                shape_all(&wandering),
                fresh[i],
                "round {round}, instance {i}"
            );
            assert_eq!(
                shape_all(&wandering),
                fresh[i],
                "round {round}, instance {i}"
            );
        }
    }
}

#[test]
fn budget_can_be_changed_and_turned_off() {
    let cache = Arc::new(OutlineCache::new(1 << 20));
    let face = ttf(DEJAVU).with_outline_cache(cache.clone());
    for g in 30..230 {
        face.glyph_node_shared(g, 24.0);
        face.glyph_path_shared(g);
    }
    let full = cache.stats();
    assert!(full.entries > 200 && full.bytes > 16 << 10);

    cache.set_budget_bytes(8 << 10);
    assert_eq!(cache.budget_bytes(), 8 << 10);
    assert!(cache.stats().bytes <= 8 << 10);
    for g in 30..230 {
        face.glyph_node_shared(g, 24.0);
        assert!(cache.stats().bytes <= 8 << 10);
    }

    cache.set_budget_bytes(0);
    assert_eq!(cache.stats().entries, 0);
    let a = face.glyph_node_shared(40, 24.0).unwrap();
    let b = face.glyph_node_shared(40, 24.0).unwrap();
    assert!(!Arc::ptr_eq(&a, &b), "a zero budget keeps nothing");
    assert_eq!(cache.stats().entries, 0);
}

/// `layout_text` keeps what it measured on the chain. A repeat call,
/// a call after other sizes / options / instances were laid out in
/// between, and a call on a brand-new chain must all give the same
/// lines.
#[test]
fn kept_layout_measurements_never_change_a_layout() {
    use oxideav_scribe::{Align, LayoutOptions, ShapeOptions, layout_text};

    let build = |coords: Option<[f32; 2]>| {
        let mut f = ttf(INTER);
        if let Some(c) = coords {
            f.set_variation_coords(&c).unwrap();
        }
        FaceChain::new(f).push_fallback(ttf(DEJAVU))
    };
    let text = "Sphinx of black quartz, judge my vow!\nAV To fi é ế — الخطّ العربي فنٌّ \
                وتصميم, שלום עולם.\tTabbed\ttext and a verylongwordthatdoesnotfitonasinglelineatall.";
    let cases: Vec<(f32, LayoutOptions, Option<[f32; 2]>)> = vec![
        (16.0, LayoutOptions::new(180.0), None),
        (
            16.0,
            LayoutOptions::new(90.0).with_align(Align::Justify),
            None,
        ),
        (11.5, LayoutOptions::new(180.0), None),
        (
            16.0,
            LayoutOptions::new(180.0)
                .with_shape_options(ShapeOptions::new().with_feature(*b"kern", false)),
            None,
        ),
        (16.0, LayoutOptions::new(180.0), Some([14.0, 800.0])),
        (16.0, LayoutOptions::new(f32::INFINITY), Some([14.0, 800.0])),
    ];
    let fresh: Vec<String> = cases
        .iter()
        .map(|(size, opts, coords)| {
            debug(&layout_text(&build(*coords), text, *size, opts).unwrap())
        })
        .collect();
    assert_ne!(fresh[0], fresh[2]);
    assert_ne!(fresh[0], fresh[3], "kerning off must move something");
    assert_ne!(fresh[0], fresh[4]);

    // One chain through every case, three times over, each twice in a
    // row (the second call reads what the first kept).
    let mut chain = build(None);
    for round in 0..3 {
        for (i, (size, opts, coords)) in cases.iter().enumerate() {
            match coords {
                Some(c) => chain.face_mut(0).set_variation_coords(c).unwrap(),
                None => chain.face_mut(0).clear_variation_coords(),
            }
            for _ in 0..2 {
                assert_eq!(
                    debug(&layout_text(&chain, text, *size, opts).unwrap()),
                    fresh[i],
                    "round {round}, case {i}"
                );
            }
        }
    }
    // Other text under the same settings shares the kept widths.
    let other = "judge my vow, black quartz! To AV";
    let opts = LayoutOptions::new(120.0);
    chain.face_mut(0).clear_variation_coords();
    let warm = debug(&layout_text(&chain, other, 16.0, &opts).unwrap());
    assert_eq!(
        warm,
        debug(&layout_text(&build(None), other, 16.0, &opts).unwrap())
    );
}

/// Advances at a variation instance are the instance's own — the
/// `HVAR` delta and the varied pair adjustment applied exactly once,
/// whichever of the two is done by the font parser's run engine and
/// whichever by this crate (releases of the parser differ; the shaper
/// asks the engine which it is).
///
/// Expected values: a black-box shaper run on the same font and
/// instance, in font units —
/// `hb-shape --variations="opsz=14,wght=700" --no-glyph-names
/// --no-clusters tests/fixtures/InterVariable.ttf "AVAV To"`.
#[test]
fn instance_advances_are_applied_exactly_once() {
    let mut face = ttf(INTER);
    face.set_variation_coords(&[14.0, 700.0]).unwrap();
    let upem = f32::from(face.units_per_em());
    let chain = FaceChain::new(face);
    let shaped = chain.shape("AVAV To", upem).unwrap();
    let got: Vec<(u16, i32)> = shaped
        .iter()
        .map(|g| (g.glyph_id, g.x_advance.round() as i32))
        .collect();
    assert_eq!(
        got,
        [
            (2, 1367),
            (457, 1367),
            (2, 1367),
            (457, 1529),
            (1771, 485),
            (412, 1207),
            (792, 1256),
        ]
    );
    // And again from the kept values.
    assert_eq!(
        debug(&chain.shape("AVAV To", upem).unwrap()),
        debug(&shaped)
    );
}

/// The italic angle a face reports is read from the `post` table
/// header at construction (without decoding the glyph names); it is
/// the value the font parser gives.
#[test]
fn italic_angle_matches_the_parsed_post_table() {
    const MONO: &[u8] = include_bytes!("fixtures/DejaVuSansMono.ttf");
    const OBLIQUE: &[u8] = include_bytes!("fixtures/DejaVuSansMono-Oblique.ttf");
    const ARABIC: &[u8] = include_bytes!("fixtures/NotoSansArabic-Regular.ttf");
    let mut slanted = 0;
    for bytes in [DEJAVU, MONO, OBLIQUE, INTER, ARABIC, COLOR] {
        let face = ttf(bytes);
        let parsed = face.with_font(|f| f.italic_angle()).unwrap();
        assert_eq!(face.italic_angle().to_bits(), parsed.to_bits());
        slanted += usize::from(parsed != 0.0);
    }
    assert!(slanted >= 1, "the oblique fixture has a non-zero angle");
}
