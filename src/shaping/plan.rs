//! Per-face layout plan: the lookup-table facts shaping needs on every
//! call, derived from the font once.
//!
//! Shaping a run asks the font the same structural questions each
//! time — which lookup has which type, which features (and so which
//! lookups) a script publishes, which `GPOS` lookups are single /
//! cursive / contextual positioning. The parser answers each by
//! walking the `GSUB` / `GPOS` ScriptList, FeatureList and LookupList
//! and building a fresh list. None of the answers depends on the text
//! or on the variation instance, so a [`LayoutPlan`] computes each one
//! on first use and keeps it; a [`crate::Face`] holds one plan for its
//! whole life.
//!
//! A plan is only ever valid for the font it was filled from. The
//! font-taking public entry points build a throw-away plan per call;
//! the `Face` / `FaceChain` entry points pass the face's own.

use crate::shaping::staged::StageLookup;
use oxideav_ttf::Font;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// One feature record of a script's default language system.
#[derive(Debug, Clone)]
pub(crate) struct PlannedFeature {
    pub(crate) tag: [u8; 4],
    pub(crate) lookups: Vec<u16>,
}

/// The `GPOS` lookups the positioning pass dispatches by type.
#[derive(Debug, Default)]
pub(crate) struct GposPlan {
    /// SinglePos (type 1) lookups, in lookup-list order.
    pub(crate) single: Vec<u16>,
    /// Cursive-attachment (type 3) lookups as `(lookup index, whether
    /// the lookup's RIGHT_TO_LEFT flag is set)`, in lookup-list order.
    pub(crate) cursive: Vec<(u16, bool)>,
    /// Contextual / chained-contextual (type 7 / 8) lookups as
    /// `(lookup index, type)`, in lookup-list order.
    pub(crate) contextual: Vec<(u16, u16)>,
}

/// `lookupFlag` bit 0x0001 — used only by cursive attachment (GPOS
/// lookup type 3): the last glyph of a connected sequence stays on the
/// baseline and the preceding ones are adjusted.
const RIGHT_TO_LEFT: u16 = 0x0001;

/// Most scripts whose feature lists one plan keeps (the OpenType
/// script-tag registry has under two hundred entries; a font uses a
/// handful).
const MAX_KEPT_SCRIPTS: usize = 256;

/// Script tags the always-on `ccmp` / `calt` passes probe, in priority
/// order; the first one publishing the feature wins.
const GENERAL_SCRIPT_TAGS: [[u8; 4]; 4] = [*b"latn", *b"cyrl", *b"grek", *b"DFLT"];

/// Lazily filled, thread-safe layout facts of one font.
#[derive(Debug, Default)]
pub(crate) struct LayoutPlan {
    /// `(lookup index, effective type)` for every `GSUB` lookup.
    gsub_types: OnceLock<Vec<(u16, u16)>>,
    gpos_types: OnceLock<Vec<(u16, u16)>>,
    gpos: OnceLock<GposPlan>,
    ccmp: OnceLock<Vec<u16>>,
    calt: OnceLock<Vec<u16>>,
    /// `GSUB` features of each script's default language system.
    script_features: Mutex<HashMap<[u8; 4], Arc<[PlannedFeature]>>>,
    /// GPOS mirror of `script_features`.
    gpos_script_features: Mutex<HashMap<[u8; 4], Arc<[PlannedFeature]>>>,
    /// Per script tag: which positioning lookup types its features
    /// reach (bit `n` set = a lookup of type `n`).
    gpos_script_types: Mutex<HashMap<[u8; 4], u16>>,
    /// GDEF mark class per glyph, learned as glyphs are asked about.
    marks: Mutex<GlyphSet>,
    /// Per `(lookupFlag, markFilteringSet)`: the glyphs a lookup with
    /// those settings skips, learned as glyphs are asked about.
    skip_sets: Mutex<HashMap<(u16, Option<u16>), GlyphSet>>,
    /// Results of single-substitution lookups (see
    /// [`LayoutPlan::single_substitute`]).
    single_memo: OnceLock<Box<[AtomicU64]>>,
    /// Resolved stages of the staged engine, keyed by a digest of the
    /// request; the request is kept to rule out a digest collision.
    stages: Mutex<HashMap<u64, KeptStage>>,
    /// Which consonant forms the font has (the Indic procedure's
    /// "dynamic character properties"), keyed by script tag, feature
    /// and the two characters tried.
    forms: Mutex<HashMap<FormKey, bool>>,
    /// Positioning values that depend on the variation instance, for
    /// the instance currently installed on the font (see
    /// [`InstanceMemo`]).
    instance: Mutex<InstanceMemo>,
}

/// Instance-dependent positioning values, kept for one variation
/// instance at a time.
///
/// The variation-aware parser lookups (pair adjustment, mark anchors,
/// single adjustment, `HVAR` advances) resolve their deltas against
/// the `GDEF` item variation store, which the parser reads from the
/// table on every call — tens of microseconds per glyph pair. Their
/// results depend only on the glyphs and on the installed instance, so
/// they are kept here, tagged with the coordinates they were resolved
/// at: a lookup made under other coordinates empties the memo first.
/// Each map is bounded ([`MAX_INSTANCE_ENTRIES`]); a full map is
/// emptied rather than grown.
#[derive(Debug, Default)]
struct InstanceMemo {
    /// Bit patterns of the font's user-space coordinates the entries
    /// were resolved at.
    coords: Vec<u32>,
    /// `false` until the first lookup tagged the memo.
    tagged: bool,
    /// Whether `coords` is anything other than the default instance.
    varies: bool,
    /// Whether the font parser's run engine already reports advances
    /// (and positioning values) at the installed instance; `None`
    /// until a probe settled it (see
    /// [`LayoutPlan::engine_applies_instance`]).
    engine_varies: Option<bool>,
    kerning: HashMap<(u16, u16), i16>,
    /// Varied minus default pair adjustment.
    kerning_shift: HashMap<(u16, u16), i32>,
    mark_to_base: HashMap<(u16, u16), Option<(i16, i16)>>,
    mark_to_mark: HashMap<(u16, u16), Option<(i16, i16)>>,
    /// Keyed by `(lookup index, glyph)`.
    single_pos: HashMap<(u16, u16), Option<oxideav_ttf::PosValue>>,
    advances: HashMap<u16, i16>,
}

/// Most entries one map of the instance memo keeps (about 200 KiB
/// per map when full).
const MAX_INSTANCE_ENTRIES: usize = 16_384;

impl InstanceMemo {
    /// Make the memo describe the instance installed on `font`,
    /// dropping entries resolved at another one.
    fn retag(&mut self, font: &Font<'_>) {
        let now = font.variation_coords();
        if self.tagged
            && self.coords.len() == now.len()
            && self.coords.iter().zip(now).all(|(a, b)| *a == b.to_bits())
        {
            return;
        }
        self.coords.clear();
        self.coords.extend(now.iter().map(|c| c.to_bits()));
        self.tagged = true;
        self.varies = font.is_variable() && font.normalised_coords().iter().any(|&c| c != 0.0);
        self.engine_varies = None;
        self.kerning.clear();
        self.kerning_shift.clear();
        self.mark_to_base.clear();
        self.mark_to_mark.clear();
        self.single_pos.clear();
        self.advances.clear();
    }
}

/// `(script tag, feature tag, first character, second character)`.
pub(crate) type FormKey = ([u8; 4], [u8; 4], char, char);

/// One resolved stage and the request it answers.
type KeptStage = (StageRequest, Arc<[StageLookup]>);

/// `(positioning table?, script tag, features of the stage)`.
type StageRequest = (bool, [u8; 4], Vec<([u8; 4], u32, u32)>);

/// A set of glyph ids with a "known" bit per glyph, for per-glyph
/// facts that are computed on first demand and never change.
#[derive(Debug, Default)]
pub(crate) struct GlyphSet {
    known: Vec<u64>,
    member: Vec<u64>,
}

impl GlyphSet {
    /// The kept answer for `gid`, or the result of `compute`, which
    /// is then kept.
    #[inline]
    pub(crate) fn get_or(&mut self, gid: u16, compute: impl FnOnce() -> bool) -> bool {
        let (word, bit) = (usize::from(gid) / 64, 1u64 << (gid % 64));
        if word >= self.known.len() {
            self.known.resize(word + 1, 0);
            self.member.resize(word + 1, 0);
        }
        if self.known[word] & bit == 0 {
            self.known[word] |= bit;
            if compute() {
                self.member[word] |= bit;
            }
        }
        self.member[word] & bit != 0
    }
}

/// Slots of the single-substitution memo (a power of two).
const SINGLE_MEMO_SLOTS: usize = 4096;

impl LayoutPlan {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The effective type of `GSUB` lookup `index`.
    pub(crate) fn gsub_lookup_type(&self, font: &Font<'_>, index: u16) -> Option<u16> {
        let types = self.gsub_types.get_or_init(|| {
            font.gsub_lookup_list()
                .into_iter()
                .map(|(i, ty, _)| (i, ty))
                .collect()
        });
        // The list is in lookup-index order, so the entry for `index`
        // normally sits at that position.
        match types.get(index as usize) {
            Some(&(i, ty)) if i == index => Some(ty),
            _ => types.iter().find(|&&(i, _)| i == index).map(|&(_, ty)| ty),
        }
    }

    /// The `GPOS` lookups grouped the way the positioning pass uses
    /// them.
    /// Effective type of GPOS lookup `index` (extension lookups
    /// unwrapped).
    pub(crate) fn gpos_lookup_type(&self, font: &Font<'_>, index: u16) -> Option<u16> {
        let types = self.gpos_types.get_or_init(|| {
            font.gpos_lookup_list()
                .into_iter()
                .map(|(i, ty, _)| (i, ty))
                .collect()
        });
        match types.get(index as usize) {
            Some(&(i, ty)) if i == index => Some(ty),
            _ => types.iter().find(|&&(i, _)| i == index).map(|&(_, ty)| ty),
        }
    }

    pub(crate) fn gpos(&self, font: &Font<'_>) -> &GposPlan {
        self.gpos.get_or_init(|| {
            let mut plan = GposPlan::default();
            for (index, ty, _) in font.gpos_lookup_list() {
                match ty {
                    1 => plan.single.push(index),
                    3 => plan
                        .cursive
                        .push((index, font.gpos_lookup_flags(index) & RIGHT_TO_LEFT != 0)),
                    7 | 8 => plan.contextual.push((index, ty)),
                    _ => {}
                }
            }
            plan
        })
    }

    /// The `GSUB` features `script_tag` publishes under its default
    /// language system, in declaration order.
    pub(crate) fn gsub_features(
        &self,
        font: &Font<'_>,
        script_tag: [u8; 4],
    ) -> Arc<[PlannedFeature]> {
        // Whole-entry updates only, so a poisoned lock is still
        // consistent.
        if let Some(hit) = self
            .script_features
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&script_tag)
        {
            return hit.clone();
        }
        let features: Arc<[PlannedFeature]> = font
            .gsub_features_for_script(script_tag, None)
            .into_iter()
            .map(|f| PlannedFeature {
                tag: f.tag,
                lookups: f.lookup_indices,
            })
            .collect();
        let mut kept = self
            .script_features
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Callers choose the tags they ask about; keep a bounded number
        // of answers so arbitrary tags cannot grow the plan without
        // limit. Past the bound a query is simply resolved per call.
        if kept.len() < MAX_KEPT_SCRIPTS {
            kept.insert(script_tag, features.clone());
        }
        features
    }

    /// Lookup indices of every `feature_tag` record `script_tag`
    /// publishes, in declaration order.
    /// The GPOS features (default language system) of `script_tag`,
    /// resolved once per tag.
    pub(crate) fn gpos_features(
        &self,
        font: &Font<'_>,
        script_tag: [u8; 4],
    ) -> Arc<[PlannedFeature]> {
        if let Some(hit) = self
            .gpos_script_features
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&script_tag)
        {
            return hit.clone();
        }
        let features: Arc<[PlannedFeature]> = font
            .gpos_features_for_script(script_tag, None)
            .into_iter()
            .map(|f| PlannedFeature {
                tag: f.tag,
                lookups: f.lookup_indices,
            })
            .collect();
        let mut kept = self
            .gpos_script_features
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if kept.len() < MAX_KEPT_SCRIPTS {
            kept.insert(script_tag, features.clone());
        }
        features
    }

    /// Bit set of the GPOS lookup types reachable from the features
    /// of `script_tag` (bit `n` = lookup type `n`).
    pub(crate) fn gpos_types_for_script(&self, font: &Font<'_>, script_tag: [u8; 4]) -> u16 {
        if let Some(&hit) = self
            .gpos_script_types
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&script_tag)
        {
            return hit;
        }
        let mut types = 0u16;
        for feature in self.gpos_features(font, script_tag).iter() {
            for &index in &feature.lookups {
                if let Some(ty) = self.gpos_lookup_type(font, index)
                    && ty < 16
                {
                    types |= 1 << ty;
                }
            }
        }
        let mut kept = self
            .gpos_script_types
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if kept.len() < MAX_KEPT_SCRIPTS {
            kept.insert(script_tag, types);
        }
        types
    }

    /// GDEF mark class (class 3) of every glyph of `gids`, written to
    /// `out` (cleared first). One lock for the whole batch; each glyph
    /// is classified by the font once per face.
    pub(crate) fn marks_of(
        &self,
        font: &Font<'_>,
        gids: impl Iterator<Item = u16>,
        out: &mut Vec<bool>,
    ) {
        out.clear();
        let mut marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
        out.extend(gids.map(|g| marks.get_or(g, || font.is_mark_glyph(g))));
    }

    /// Run `visit` with the kept skip set of a lookup's
    /// `(lookupFlag, markFilteringSet)` pair: `visit` gets a function
    /// answering "does such a lookup skip this glyph?", each glyph
    /// being asked of the font once per face.
    pub(crate) fn with_skips<R>(
        &self,
        font: &Font<'_>,
        flags: u16,
        mark_filtering_set: Option<u16>,
        visit: impl FnOnce(&mut dyn FnMut(u16) -> bool) -> R,
    ) -> R {
        let mut sets = self.skip_sets.lock().unwrap_or_else(|e| e.into_inner());
        if sets.len() >= MAX_KEPT_SCRIPTS && !sets.contains_key(&(flags, mark_filtering_set)) {
            // A hostile font with thousands of flag combinations:
            // answer without keeping.
            drop(sets);
            return visit(&mut |g| font.lookup_skips_glyph(flags, mark_filtering_set, g));
        }
        let set = sets.entry((flags, mark_filtering_set)).or_default();
        visit(&mut |g| set.get_or(g, || font.lookup_skips_glyph(flags, mark_filtering_set, g)))
    }

    /// `Font::gsub_apply_lookup_type_1` through a small per-face memo:
    /// a single substitution depends on the lookup and the glyph
    /// only, and shaping asks the same few hundred pairs over and
    /// over (every glyph of a run against every active lookup).
    pub(crate) fn single_substitute(&self, font: &Font<'_>, lookup: u16, gid: u16) -> Option<u16> {
        const VALID: u64 = 1 << 63;
        const HIT: u64 = 1 << 62;
        let memo = self.single_memo.get_or_init(|| {
            (0..SINGLE_MEMO_SLOTS)
                .map(|_| AtomicU64::new(0))
                .collect::<Vec<_>>()
                .into_boxed_slice()
        });
        let key = (u32::from(lookup) << 16) | u32::from(gid);
        let slot = &memo[(key.wrapping_mul(0x9E37_79B1) >> 20) as usize & (SINGLE_MEMO_SLOTS - 1)];
        let entry = slot.load(Ordering::Relaxed);
        if entry & VALID != 0 && ((entry >> 16) & 0xFFFF_FFFF) as u32 == key {
            return (entry & HIT != 0).then_some(entry as u16);
        }
        let result = font.gsub_apply_lookup_type_1(lookup, gid);
        let packed = VALID
            | if result.is_some() { HIT } else { 0 }
            | (u64::from(key) << 16)
            | u64::from(result.unwrap_or(0));
        slot.store(packed, Ordering::Relaxed);
        result
    }

    /// Look `key` up in one map of the instance memo, resolving it
    /// with `resolve` (outside the lock) when it is not there.
    fn instance_value<K: std::hash::Hash + Eq + Copy, V: Copy>(
        &self,
        font: &Font<'_>,
        map: impl Fn(&mut InstanceMemo) -> &mut HashMap<K, V>,
        key: K,
        resolve: impl FnOnce() -> V,
    ) -> V {
        {
            let mut memo = self.instance.lock().unwrap_or_else(|e| e.into_inner());
            memo.retag(font);
            if let Some(&kept) = map(&mut memo).get(&key) {
                return kept;
            }
        }
        let value = resolve();
        let mut memo = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        // Another thread may have shaped with a different font view
        // of the same plan in between only if the plan were shared
        // across instances, which a `Face` never does; retagging keeps
        // the entry honest regardless.
        memo.retag(font);
        let map = map(&mut memo);
        if map.len() >= MAX_INSTANCE_ENTRIES {
            map.clear();
        }
        map.insert(key, value);
        value
    }

    /// `true` when a variation instance other than the default is
    /// installed on `font`.
    pub(crate) fn instance_varies(&self, font: &Font<'_>) -> bool {
        if !font.is_variable() {
            return false;
        }
        let mut memo = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        memo.retag(font);
        memo.varies
    }

    /// Does the font parser's run engine (`Font::shape`) measure at
    /// the installed variation instance — advances with their `HVAR`
    /// delta, positioning values with their variation deltas — or at
    /// the default instance, leaving the instance to the caller?
    ///
    /// Releases of the parser differ, so the engine is asked: one of
    /// `candidates` whose advance differs between the default and the
    /// installed instance is shaped on its own with no features, and
    /// the advance that comes back tells which it is. The answer is
    /// kept for the instance. `false` (and nothing kept) when no
    /// candidate's advance varies — then there is no advance delta to
    /// apply either way.
    pub(crate) fn engine_applies_instance(
        &self,
        font: &Font<'_>,
        script_tag: [u8; 4],
        candidates: impl Iterator<Item = char>,
    ) -> bool {
        {
            let mut memo = self.instance.lock().unwrap_or_else(|e| e.into_inner());
            memo.retag(font);
            if !memo.varies {
                return false;
            }
            if let Some(known) = memo.engine_varies {
                return known;
            }
        }
        // The run's own characters first, then a few that most fonts
        // have and vary.
        const COMMON: [char; 8] = ['n', 'H', 'o', '0', 'a', 'e', 'm', ' '];
        let mut buf = [0u8; 4];
        for c in candidates.take(64).chain(COMMON) {
            let Some(gid) = font.glyph_index(c).filter(|&g| g != 0) else {
                continue;
            };
            let default = i32::from(font.glyph_advance(gid));
            let varied = i32::from(font.glyph_advance_varied(gid));
            if default == varied {
                continue;
            }
            let shaped = font.shape(c.encode_utf8(&mut buf), script_tag, None, &[]);
            let [only] = shaped.as_slice() else {
                continue;
            };
            if only.glyph_id != gid {
                continue;
            }
            let applies = if only.x_advance == varied {
                true
            } else if only.x_advance == default {
                false
            } else {
                continue;
            };
            let mut memo = self.instance.lock().unwrap_or_else(|e| e.into_inner());
            memo.retag(font);
            memo.engine_varies = Some(applies);
            return applies;
        }
        false
    }

    /// `Font::lookup_kerning_var`, kept per glyph pair and instance.
    pub(crate) fn kerning_var(&self, font: &Font<'_>, left: u16, right: u16) -> i16 {
        self.instance_value(
            font,
            |m| &mut m.kerning,
            (left, right),
            || font.lookup_kerning_var(left, right),
        )
    }

    /// How far the instance moves a pair adjustment: the varied value
    /// minus the default instance's, kept per glyph pair and instance.
    pub(crate) fn kerning_shift(&self, font: &Font<'_>, left: u16, right: u16) -> i32 {
        self.instance_value(
            font,
            |m| &mut m.kerning_shift,
            (left, right),
            || {
                i32::from(font.lookup_kerning_var(left, right))
                    - i32::from(font.lookup_kerning(left, right))
            },
        )
    }

    /// `Font::lookup_mark_to_base_var`, kept per pair and instance.
    pub(crate) fn mark_to_base_var(
        &self,
        font: &Font<'_>,
        base: u16,
        mark: u16,
    ) -> Option<(i16, i16)> {
        self.instance_value(
            font,
            |m| &mut m.mark_to_base,
            (base, mark),
            || font.lookup_mark_to_base_var(base, mark),
        )
    }

    /// `Font::lookup_mark_to_mark_var`, kept per pair and instance.
    pub(crate) fn mark_to_mark_var(
        &self,
        font: &Font<'_>,
        below: u16,
        above: u16,
    ) -> Option<(i16, i16)> {
        self.instance_value(
            font,
            |m| &mut m.mark_to_mark,
            (below, above),
            || font.lookup_mark_to_mark_var(below, above),
        )
    }

    /// `Font::gpos_apply_lookup_type_1_var`, kept per lookup, glyph
    /// and instance.
    pub(crate) fn single_pos_var(
        &self,
        font: &Font<'_>,
        lookup: u16,
        gid: u16,
    ) -> Option<oxideav_ttf::PosValue> {
        self.instance_value(
            font,
            |m| &mut m.single_pos,
            (lookup, gid),
            || font.gpos_apply_lookup_type_1_var(lookup, gid),
        )
    }

    /// `Font::glyph_advance_varied`, kept per glyph and instance.
    pub(crate) fn advance_varied(&self, font: &Font<'_>, gid: u16) -> i16 {
        self.instance_value(
            font,
            |m| &mut m.advances,
            gid,
            || font.glyph_advance_varied(gid),
        )
    }

    /// The kept resolution of one stage of the staged engine for a
    /// script tag (default language system), built on first request.
    pub(crate) fn stage(
        &self,
        positioning: bool,
        script_tag: [u8; 4],
        features: &[([u8; 4], u32, u32)],
        build: impl FnOnce() -> Vec<StageLookup>,
    ) -> Arc<[StageLookup]> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (positioning, script_tag, features).hash(&mut h);
        let digest = h.finish();
        if let Some((request, kept)) = self
            .stages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&digest)
            && request.0 == positioning
            && request.1 == script_tag
            && request.2 == features
        {
            return kept.clone();
        }
        let built: Arc<[StageLookup]> = build().into();
        let mut stages = self.stages.lock().unwrap_or_else(|e| e.into_inner());
        if stages.len() < MAX_KEPT_SCRIPTS {
            stages.insert(
                digest,
                ((positioning, script_tag, features.to_vec()), built.clone()),
            );
        }
        built
    }

    /// The kept answer to "does the font have this consonant form?",
    /// or the result of `probe`, which is then kept.
    pub(crate) fn form(&self, key: FormKey, probe: impl FnOnce() -> bool) -> bool {
        if let Some(&hit) = self
            .forms
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
        {
            return hit;
        }
        let formed = probe();
        let mut forms = self.forms.lock().unwrap_or_else(|e| e.into_inner());
        if forms.len() < 4096 {
            forms.insert(key, formed);
        }
        formed
    }

    pub(crate) fn gsub_feature_lookups(
        &self,
        font: &Font<'_>,
        script_tag: [u8; 4],
        feature_tag: &[u8; 4],
    ) -> Vec<u16> {
        let mut hits = Vec::new();
        for feature in self.gsub_features(font, script_tag).iter() {
            if &feature.tag == feature_tag {
                hits.extend_from_slice(&feature.lookups);
            }
        }
        hits
    }

    /// Lookups of an always-on general-script feature: those of the
    /// first of `latn` / `cyrl` / `grek` / `DFLT` that publishes
    /// `feature_tag`. `ccmp` and `calt` are kept; other tags are
    /// resolved per call.
    pub(crate) fn general_lookups<'p>(
        &'p self,
        font: &Font<'_>,
        feature_tag: &[u8; 4],
    ) -> std::borrow::Cow<'p, [u16]> {
        let resolve = || {
            GENERAL_SCRIPT_TAGS
                .iter()
                .map(|&tag| self.gsub_feature_lookups(font, tag, feature_tag))
                .find(|hits| !hits.is_empty())
                .unwrap_or_default()
        };
        match feature_tag {
            b"ccmp" => self.ccmp.get_or_init(resolve).as_slice().into(),
            b"calt" => self.calt.get_or_init(resolve).as_slice().into(),
            _ => resolve().into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asking about arbitrarily many script tags does not grow the
    /// plan past its bound, and answers stay correct beyond it.
    #[test]
    fn memos_answer_like_the_font() {
        for face in fonts() {
            let font = face.ttf().unwrap();
            let plan = LayoutPlan::new();
            let glyphs = font.glyph_count().min(3000);
            // Mark classes, asked twice (learned, then kept).
            for _ in 0..2 {
                let mut marks = Vec::new();
                plan.marks_of(font, 0..glyphs, &mut marks);
                for g in 0..glyphs {
                    assert_eq!(marks[usize::from(g)], font.is_mark_glyph(g), "glyph {g}");
                }
            }
            // Skip sets for the flag combinations fonts use.
            for flags in [0x0008u16, 0x0002, 0x0004, 0x0100, 0x0200] {
                for _ in 0..2 {
                    plan.with_skips(font, flags, None, |skips| {
                        for g in (0..glyphs).step_by(7) {
                            assert_eq!(skips(g), font.lookup_skips_glyph(flags, None, g));
                        }
                    });
                }
            }
            // Single substitutions: every type-1 lookup against a
            // spread of glyphs, twice, so memo hits and evictions are
            // both exercised.
            let singles: Vec<u16> = font
                .gsub_lookup_list()
                .into_iter()
                .filter(|&(_, ty, _)| ty == 1)
                .map(|(i, _, _)| i)
                .collect();
            assert!(!singles.is_empty());
            for _ in 0..2 {
                for &lookup in &singles {
                    for g in (0..glyphs).step_by(3) {
                        assert_eq!(
                            plan.single_substitute(font, lookup, g),
                            font.gsub_apply_lookup_type_1(lookup, g),
                            "lookup {lookup} glyph {g}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn stages_and_forms_are_built_once() {
        let [face, _] = fonts();
        let _ = face;
        let plan = LayoutPlan::new();
        let mut built = 0;
        let features = [(*b"liga", 1u32, 1u32)];
        for _ in 0..3 {
            let stage = plan.stage(false, *b"latn", &features, || {
                built += 1;
                Vec::new()
            });
            assert!(stage.is_empty());
        }
        assert_eq!(built, 1);
        // A different request is a different stage.
        plan.stage(true, *b"latn", &features, || {
            built += 1;
            Vec::new()
        });
        plan.stage(false, *b"arab", &features, || {
            built += 1;
            Vec::new()
        });
        assert_eq!(built, 3);

        let mut probed = 0;
        let key = (*b"dev2", *b"half", '\u{915}', '\u{94d}');
        for _ in 0..3 {
            assert!(plan.form(key, || {
                probed += 1;
                true
            }));
        }
        assert_eq!(probed, 1);
    }

    #[test]
    fn kept_script_lists_are_bounded() {
        let [face, _] = fonts();
        let font = face.ttf().unwrap();
        let plan = LayoutPlan::new();
        for i in 0..2000u32 {
            let tag = [b'q', (i >> 16) as u8, (i >> 8) as u8, i as u8];
            assert!(plan.gsub_features(font, tag).is_empty());
        }
        assert_eq!(plan.script_features.lock().unwrap().len(), MAX_KEPT_SCRIPTS);
        let direct = font.gsub_features_for_script(*b"latn", None);
        assert!(!direct.is_empty());
        assert_eq!(plan.gsub_features(font, *b"latn").len(), direct.len());
    }

    fn fonts() -> [crate::Face; 2] {
        [
            crate::Face::from_ttf_bytes(
                include_bytes!("../../tests/fixtures/InterVariable.ttf").to_vec(),
            )
            .unwrap(),
            crate::Face::from_ttf_bytes(
                include_bytes!("../../tests/fixtures/DejaVuSans.ttf").to_vec(),
            )
            .unwrap(),
        ]
    }

    /// Every planned fact equals what the font reports directly, on
    /// the first (filling) and second (kept) query alike.
    #[test]
    fn plan_matches_the_font() {
        for face in fonts() {
            let font = face.ttf().unwrap();
            let plan = LayoutPlan::new();
            for _ in 0..2 {
                let list = font.gsub_lookup_list();
                assert!(!list.is_empty());
                for &(index, ty, _) in &list {
                    assert_eq!(plan.gsub_lookup_type(font, index), Some(ty));
                }
                assert_eq!(plan.gsub_lookup_type(font, list.len() as u16 + 7), None);

                let gpos = font.gpos_lookup_list();
                let planned = plan.gpos(font);
                let of_type = |want: &[u16]| -> Vec<(u16, u16)> {
                    gpos.iter()
                        .filter(|&&(_, ty, _)| want.contains(&ty))
                        .map(|&(i, ty, _)| (i, ty))
                        .collect()
                };
                assert_eq!(
                    planned.single,
                    of_type(&[1]).iter().map(|p| p.0).collect::<Vec<_>>()
                );
                assert_eq!(
                    planned.cursive.iter().map(|c| c.0).collect::<Vec<_>>(),
                    of_type(&[3]).iter().map(|p| p.0).collect::<Vec<_>>()
                );
                for &(index, rtl) in &planned.cursive {
                    assert_eq!(rtl, font.gpos_lookup_flags(index) & 1 != 0);
                }
                assert_eq!(planned.contextual, of_type(&[7, 8]));

                for tag in [*b"latn", *b"cyrl", *b"arab", *b"DFLT", *b"zzzz"] {
                    let direct = font.gsub_features_for_script(tag, None);
                    let kept = plan.gsub_features(font, tag);
                    assert_eq!(kept.len(), direct.len());
                    for (k, d) in kept.iter().zip(&direct) {
                        assert_eq!((k.tag, &k.lookups), (d.tag, &d.lookup_indices));
                    }
                    let liga: Vec<u16> = direct
                        .iter()
                        .filter(|f| &f.tag == b"liga")
                        .flat_map(|f| f.lookup_indices.iter().copied())
                        .collect();
                    assert_eq!(plan.gsub_feature_lookups(font, tag, b"liga"), liga);
                }

                for feature in [b"ccmp", b"calt", b"liga", b"zzzz"] {
                    let direct = GENERAL_SCRIPT_TAGS
                        .iter()
                        .map(|&tag| {
                            font.gsub_features_for_script(tag, None)
                                .iter()
                                .filter(|f| &f.tag == feature)
                                .flat_map(|f| f.lookup_indices.iter().copied())
                                .collect::<Vec<u16>>()
                        })
                        .find(|hits| !hits.is_empty())
                        .unwrap_or_default();
                    assert_eq!(&*plan.general_lookups(font, feature), &direct[..]);
                }
            }
        }
    }
}
