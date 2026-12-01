//! The cost of a frame of text, end to end.
//!
//! `cargo bench --bench frame` — std-only timing, no bench framework.
//! Each line is the **fastest** of several batches (the machine this
//! runs on is usually busy; the minimum is the least disturbed
//! measurement). Pass a substring to run only matching cases.
//!
//! Scenarios:
//!
//! * **frame** — a text field plus thirty labelled buttons (about 600
//!   glyphs), drawn the way an immediate-mode toolkit does: every
//!   glyph of every label, every frame. Measured per drawing entry
//!   point, cold (a new face, nothing kept) and warm, on a TrueType
//!   face of 5 800 glyphs, a CFF face, a variable-font instance and a
//!   paint-graph colour font.
//! * **page** — a page of mixed-script paragraphs through
//!   `layout_text`.
//! * **line** — one unbroken line of 1 000 to 100 000 characters, to
//!   show how per-character cost moves with length.
//! * **memory** — what the caches hold after the frames above.

use oxideav_scribe::{Face, FaceChain, LayoutOptions, OutlineCache, Shaper, layout, layout_text};
use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

const DEJAVU: &[u8] = include_bytes!("../tests/fixtures/DejaVuSans.ttf");
const INTER: &[u8] = include_bytes!("../tests/fixtures/InterVariable.ttf");
const SOURCE_SANS: &[u8] = include_bytes!("../tests/fixtures/SourceSans3-Regular.otf");
const NOTO_ARABIC: &[u8] = include_bytes!("../tests/fixtures/NotoSansArabic-Regular.ttf");
const COLOR: &[u8] = include_bytes!("../tests/fixtures/test_glyphs-glyf_colr_1.ttf");

const SIZE: f32 = 14.0;

/// One text field and thirty buttons.
fn frame_labels() -> Vec<String> {
    let mut v = vec![String::from(
        "Type here to search the whole document for a word or a phrase…",
    )];
    for i in 0..30 {
        v.push(format!("Button with label {i}"));
    }
    v
}

/// The same frame for the colour test font: every character it maps,
/// repeated to the same glyph count.
fn color_labels(face: &Face, glyphs: usize) -> Vec<String> {
    let mapped: Vec<char> = (0x20u32..0x11_0000)
        .filter_map(char::from_u32)
        .filter(|&c| {
            face.with_font(|f| f.glyph_index(c))
                .ok()
                .flatten()
                .is_some_and(|g| g != 0)
        })
        .take(4096)
        .collect();
    if mapped.is_empty() {
        return Vec::new();
    }
    let per_label = 20;
    (0..glyphs.div_ceil(per_label))
        .map(|l| {
            (0..per_label)
                .map(|i| mapped[(l * per_label + i) % mapped.len()])
                .collect()
        })
        .collect()
}

struct Bench {
    filter: Option<String>,
}

impl Bench {
    /// Fastest of `batches` batches of `iters` calls, in nanoseconds.
    fn time(mut f: impl FnMut(), batches: usize, iters: usize) -> f64 {
        let mut best = f64::MAX;
        for _ in 0..batches {
            let t = Instant::now();
            for _ in 0..iters {
                f();
            }
            best = best.min(t.elapsed().as_nanos() as f64 / iters as f64);
        }
        best
    }

    fn wanted(&self, name: &str) -> bool {
        self.filter
            .as_ref()
            .is_none_or(|s| name.contains(s.as_str()))
    }

    fn line(name: &str, ns: f64, units: usize, unit: &str) {
        println!(
            "{name:<58} {:>11.1} µs {:>9.1} ns/{unit} ({units} {unit}s)",
            ns / 1e3,
            ns / units.max(1) as f64
        );
    }

    /// A warm case: one untimed call, then timed batches.
    fn warm(&self, name: &str, units: usize, unit: &str, mut f: impl FnMut()) {
        if !self.wanted(name) {
            return;
        }
        f();
        Self::line(name, Self::time(f, 15, 4), units, unit);
    }

    /// A cold case: every timed call starts from `setup`'s fresh
    /// state (the setup itself is not timed).
    fn cold<S>(
        &self,
        name: &str,
        units: usize,
        unit: &str,
        mut setup: impl FnMut() -> S,
        mut f: impl FnMut(&S),
    ) {
        if !self.wanted(name) {
            return;
        }
        let mut best = f64::MAX;
        for _ in 0..15 {
            let state = setup();
            let t = Instant::now();
            f(&state);
            best = best.min(t.elapsed().as_nanos() as f64);
        }
        Self::line(name, best, units, unit);
    }
}

type MakeFace = Box<dyn Fn() -> Face>;

fn faces() -> Vec<(&'static str, MakeFace)> {
    vec![
        (
            "DejaVu Sans (TrueType)",
            Box::new(|| Face::from_ttf_bytes(DEJAVU.to_vec()).unwrap()),
        ),
        (
            "Source Sans 3 (CFF)",
            Box::new(|| Face::from_otf_bytes(SOURCE_SANS.to_vec()).unwrap()),
        ),
        (
            "Inter Variable wght=700",
            Box::new(|| {
                let mut f = Face::from_ttf_bytes(INTER.to_vec()).unwrap();
                // Inter's axes are (opsz, wght).
                let mut coords = f.variation_coords().to_vec();
                if coords.is_empty() {
                    coords = f.variation_axes().iter().map(|a| a.default).collect();
                }
                if let Some(w) = f.variation_axes().iter().position(|a| &a.tag == b"wght") {
                    coords[w] = 700.0;
                }
                f.set_variation_coords(&coords).unwrap();
                f
            }),
        ),
        (
            "colour test font (COLR v1)",
            Box::new(|| Face::from_ttf_bytes(COLOR.to_vec()).unwrap()),
        ),
    ]
}

/// `(face index, glyph id)` of every glyph of the frame.
fn frame_gids(chain: &FaceChain, labels: &[String]) -> Vec<u16> {
    labels
        .iter()
        .flat_map(|l| chain.shape(l, SIZE).unwrap_or_default())
        .map(|g| g.glyph_id)
        .collect()
}

fn frames(b: &Bench) {
    for (label, make) in faces() {
        let colour = label.starts_with("colour");
        let labels = if colour {
            color_labels(&make(), 600)
        } else {
            frame_labels()
        };
        // A private cache per case, so one case's entries are not
        // another's warm-up.
        let fresh = |cached: bool| {
            let mut face = make();
            face.set_outline_cache(cached.then(|| Arc::new(OutlineCache::default())));
            FaceChain::new(face)
        };
        let chain = fresh(true);
        let gids = frame_gids(&chain, &labels);
        let n = gids.len();
        let bare = fresh(false);

        // --- the drawing entry points alone (glyph ids in hand) -----
        b.warm(
            &format!("frame {label}: glyph_node, no cache"),
            n,
            "glyph",
            || {
                for &g in &gids {
                    black_box(bare.primary().glyph_node(g, SIZE));
                }
            },
        );
        b.warm(&format!("frame {label}: glyph_node"), n, "glyph", || {
            for &g in &gids {
                black_box(chain.primary().glyph_node(g, SIZE));
            }
        });
        // NEW-API-BEGIN
        b.warm(
            &format!("frame {label}: glyph_node_shared"),
            n,
            "glyph",
            || {
                for &g in &gids {
                    black_box(chain.primary().glyph_node_shared(g, SIZE));
                }
            },
        );
        b.cold(
            &format!("frame {label}: glyph_node_shared, cold"),
            n,
            "glyph",
            || fresh(true),
            |chain| {
                for &g in &gids {
                    black_box(chain.primary().glyph_node_shared(g, SIZE));
                }
            },
        );
        // NEW-API-END
        b.cold(
            &format!("frame {label}: glyph_node, cold"),
            n,
            "glyph",
            || fresh(true),
            |chain| {
                for &g in &gids {
                    black_box(chain.primary().glyph_node(g, SIZE));
                }
            },
        );

        // --- the whole frame: shape every label, get its glyphs -----
        b.warm(&format!("frame {label}: shape only"), n, "glyph", || {
            for l in &labels {
                black_box(chain.shape(l, SIZE).unwrap_or_default());
            }
        });
        b.warm(
            &format!("frame {label}: shape_to_paths"),
            n,
            "glyph",
            || {
                for l in &labels {
                    black_box(Shaper::shape_to_paths(&chain, l, SIZE));
                }
            },
        );
        b.cold(
            &format!("frame {label}: shape_to_paths, cold"),
            n,
            "glyph",
            || fresh(true),
            |chain| {
                for l in &labels {
                    black_box(Shaper::shape_to_paths(chain, l, SIZE));
                }
            },
        );
        // NEW-API-BEGIN
        b.warm(
            &format!("frame {label}: shape_to_nodes"),
            n,
            "glyph",
            || {
                for l in &labels {
                    black_box(Shaper::shape_to_nodes(&chain, l, SIZE));
                }
            },
        );
        b.cold(
            &format!("frame {label}: shape_to_nodes, cold"),
            n,
            "glyph",
            || fresh(true),
            |chain| {
                for l in &labels {
                    black_box(Shaper::shape_to_nodes(chain, l, SIZE));
                }
            },
        );
        // NEW-API-END
        b.cold(
            &format!("frame {label}: build the face"),
            1,
            "face",
            || (),
            |_| {
                black_box(make());
            },
        );

        // --- memory -------------------------------------------------
        if b.wanted("memory")
            && let Some(cache) = chain.primary().outline_cache()
        {
            let s = cache.stats();
            println!(
                "memory {label}: cache holds {} entries, {:.1} KiB after the frames above",
                s.entries,
                s.bytes as f64 / 1024.0
            );
        }
    }
}

const PAGE_PARAGRAPHS: [&str; 6] = [
    "The quick brown fox jumps over the lazy dog. Sphinx of black quartz, judge my vow! \
     Pack my box with five dozen liquor jugs; how vexingly quick daft zebras jump.",
    "الخط العربي فن وتصميم الكتابة في مختلف اللغات التي تستعمل الحروف العربية. تتميز الكتابة \
     العربية بكونها متصلة مما يجعلها قابلة لاكتساب أشكال هندسية مختلفة.",
    "Mixed: the word שלום means peace, مرحبا means hello, and Ελληνικά is Greek; \
     кириллица sits next to Latin with numbers 0123456789 (and brackets).",
    "Ξεσκεπάζω την ψυχοφθόρα βδελυγμία. Съешь же ещё этих мягких французских булок, да выпей чаю.",
    "עברית נכתבת מימין לשמאל, with an English aside in the middle, ואז ממשיכה הלאה עד סוף השורה.",
    "Office affluent fjord waffle — “quoted” text, an em dash, ellipsis… and a résumé naïve café.",
];

fn page(b: &Bench) {
    let build = || {
        FaceChain::new(Face::from_ttf_bytes(DEJAVU.to_vec()).unwrap())
            .push_fallback(Face::from_ttf_bytes(NOTO_ARABIC.to_vec()).unwrap())
    };
    let text = vec![PAGE_PARAGRAPHS.join("\n"); 4].join("\n");
    let chars = text.chars().count();
    let chain = build();
    let opts = LayoutOptions::new(480.0);
    let Ok(lines) = layout_text(&chain, &text, 16.0, &opts) else {
        println!("page: not shapeable");
        return;
    };
    let name = format!("page mixed scripts ({} lines): layout_text", lines.len());
    b.warm(&name, chars, "char", || {
        black_box(layout_text(&chain, black_box(&text), 16.0, &opts).ok());
    });
    b.cold(&format!("{name}, cold"), chars, "char", build, |chain| {
        black_box(layout_text(chain, black_box(&text), 16.0, &opts).ok());
    });
    b.warm(
        "page mixed scripts: shape_paragraphs",
        chars,
        "char",
        || {
            black_box(layout::shape_paragraphs(&chain, black_box(&text), 16.0, 480.0, None).ok());
        },
    );
}

fn long_line(b: &Bench) {
    let latin = "The quick brown fox jumps over the lazy dog, again and again. ";
    let arabic = "الخط العربي فن وتصميم الكتابة في مختلف اللغات. ";
    for (label, bytes, sample) in [
        ("Latin, DejaVu Sans", DEJAVU, latin),
        ("Arabic, Noto Sans Arabic", NOTO_ARABIC, arabic),
    ] {
        let chain = FaceChain::new(Face::from_ttf_bytes(bytes.to_vec()).unwrap());
        for len in [1_000usize, 10_000, 100_000] {
            let text: String = sample.chars().cycle().take(len).collect();
            let run = |name: &str, f: &mut dyn FnMut()| {
                if !b.wanted(name) {
                    return;
                }
                f();
                let batches = if len >= 100_000 { 5 } else { 9 };
                Bench::line(name, Bench::time(f, batches, 1), len, "char");
            };
            run(&format!("line {len} chars, {label}: shape"), &mut || {
                black_box(chain.shape(black_box(&text), 16.0).unwrap_or_default());
            });
            run(
                &format!("line {len} chars, {label}: shape_visual_line"),
                &mut || {
                    black_box(layout::shape_visual_line(&chain, black_box(&text), 16.0, None).ok());
                },
            );
            let unbroken = LayoutOptions::new(f32::INFINITY);
            run(
                &format!("line {len} chars, {label}: layout_text, no wrap"),
                &mut || {
                    black_box(layout_text(&chain, black_box(&text), 16.0, &unbroken).ok());
                },
            );
            let wrapped = LayoutOptions::new(480.0);
            run(
                &format!("line {len} chars, {label}: layout_text, 480 px"),
                &mut || {
                    black_box(layout_text(&chain, black_box(&text), 16.0, &wrapped).ok());
                },
            );
            run(
                &format!("line {len} chars, {label}: wrap_lines, 480 px"),
                &mut || {
                    black_box(
                        layout::wrap_lines(chain.primary(), black_box(&text), 16.0, 480.0).ok(),
                    );
                },
            );
        }
    }
}

fn main() {
    let b = Bench {
        filter: std::env::args().skip(1).find(|a| !a.starts_with('-')),
    };
    frames(&b);
    page(&b);
    long_line(&b);
}
