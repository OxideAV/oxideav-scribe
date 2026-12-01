//! Round 89 / 125 / 128 / 156 — caller-driven GSUB single + multiple +
//! ligature + alternate substitution feature application.
//!
//! Where the round-15 [`crate::shaping::general`] pass hard-codes the
//! two OpenType "always-on" features (`ccmp` + `calt`) into the run
//! pipeline, this module exposes the inverse capability: an
//! **explicit, user-provided feature list** — typical entries are the
//! display-toggled features `smcp` (small caps), `c2sc` (small caps
//! from caps), `case` (case-sensitive forms), `frac` (fractions),
//! `salt` (stylistic alternates), `ss01..ss20` (stylistic sets),
//! `sups` / `subs` (superscript / subscript), `numr` / `dnom`
//! (numerator / denominator), `ordn` (ordinal), `zero` (slashed
//! zero), `pnum` / `tnum` (proportional / tabular numerals),
//! `aalt` (access all alternates), and the `cv01..cv99` per-character
//! variant family — and applies the single-/multiple-/ligature-/
//! alternate-substitution lookups those features dispatch.
//!
//! ## What's wired
//!
//! - **GSUB LookupType 1 (Single Substitution)** (round 89). The
//!   OpenType spec §6.2.1 (a.k.a. chapter 6 "GSUB - Glyph Substitution
//!   Table", section 2.1 "Single Substitution Subtable") defines two
//!   formats — **Format 1 (delta)** replaces every covered glyph by
//!   `gid + deltaGlyphID` (mod 65536), and **Format 2 (substitute-array)**
//!   replaces every covered glyph by the entry at the same coverage
//!   index in a `substituteGlyphIDs[]` array. Both formats are
//!   implemented inside `oxideav-ttf`'s
//!   [`oxideav_ttf::Font::gsub_apply_lookup_type_1`]; this module is
//!   pure dispatcher logic on top.
//! - **GSUB LookupType 2 (Multiple Substitution)** (round 125). The
//!   OpenType spec §6.2.2 ("Multiple Substitution Subtable") defines
//!   **Format 1** — a Coverage on the first input glyph plus a
//!   per-coverage `Sequence` record with a `glyphCount` and a
//!   `substituteGlyphIDs[]` array. The substitution replaces the
//!   covered input glyph with the `glyphCount`-long sequence
//!   (`glyphCount = 0` is legal and is interpreted as a deletion —
//!   the input glyph is removed without replacement). The decode
//!   itself lives in `oxideav-ttf`'s
//!   [`oxideav_ttf::Font::gsub_apply_lookup_type_2`]; this module
//!   walks every covered slot and splices the returned sequence into
//!   the running glyph buffer, advancing past the inserted run so a
//!   re-application of the same lookup doesn't re-match the
//!   substitution's output.
//! - **GSUB LookupType 4 (Ligature Substitution)** (round 128). The
//!   OpenType spec §6.2.4 ("Ligature Substitution Subtable") defines
//!   **Format 1** — a Coverage on the *first* component glyph plus a
//!   per-coverage `LigatureSet`, each of which lists `Ligature`
//!   records carrying the trailing component glyph IDs (positions 2,
//!   3, …) and the replacement `ligGlyph`. When the input prefix
//!   starting at the cursor matches all components, the matched
//!   `componentCount` glyphs are replaced by the single ligature
//!   glyph. The decode itself lives in `oxideav-ttf`'s
//!   [`oxideav_ttf::Font::gsub_apply_lookup_type_4`] which returns
//!   `Some((replacement_gid, consumed))` on a hit; this module walks
//!   the glyph run left-to-right, splices `gids[pos..pos+consumed]`
//!   to `[replacement]`, and advances the cursor by 1 (past the new
//!   ligature glyph). The advance-by-1 is what `Shaper::shape`'s
//!   round-1 ligature pass does as well — and it's correct because a
//!   ligature lookup's coverage is on the *first* component, so the
//!   ligature glyph (whose GID typically lives outside the basic
//!   alphabet) won't re-match the same lookup.
//! - **GSUB LookupType 3 (Alternate Substitution)** (round 156). The
//!   OpenType spec §6.2.3 ("Alternate Substitution Subtable") defines
//!   **Format 1** — a Coverage on each input glyph plus, per-coverage,
//!   an `AlternateSet` listing one or more `alternateGlyphIDs[]`. The
//!   substitution replaces a covered glyph with one entry from its
//!   `AlternateSet`; the spec doesn't pin an inter-alternate selection
//!   policy ("the application of the OpenType Layout engine selects an
//!   alternate") so we default to `alternateIndex = 0`, which is what
//!   `aalt` / `salt` are designed to produce when consulted without a
//!   user-specified pick. The decode itself lives in `oxideav-ttf`'s
//!   [`oxideav_ttf::Font::gsub_apply_lookup_type_3`]; this module
//!   walks every covered slot and substitutes the alternate-0 glyph
//!   (length-preserving, mirrors the Type-1 walker — Alternate is
//!   single-substitution-with-a-twist).
//! - **LookupType 7 (Extension)** wrappers around a Type 1 / Type 2
//!   / Type 3 / Type 4 lookup are transparent — the underlying
//!   `oxideav-ttf` accessor unwraps ExtensionSubst before reporting
//!   the lookup type.
//!
//! - **LookupType 5 (Contextual)** and **LookupType 6 (Chained
//!   Contexts)** are applied through `apply_context_lookup`, which
//!   scans every input position left-to-right and adopts the rewritten
//!   run the dependency's `gsub_apply_lookup_type_5` /
//!   `gsub_apply_lookup_type_6` return (nested `SequenceLookupRecord`
//!   sub-lookups already dispatched). This is the same scan model the
//!   always-on `ccmp` / `calt` passes in [`crate::shaping::general`]
//!   use; round 353 brought it to the caller-driven `shape_text`
//!   surface so e.g. `frac`'s contextual `1/2` collapse, contextual
//!   `case` punctuation, and stylistic-set chained rules fire when the
//!   caller requests those features explicitly.
//! - **LookupType 8 (Reverse Chaining Contextual Single)** is applied
//!   through `apply_reverse_chain_lookup`, which walks the buffer
//!   right-to-left per the GSUB chapter's reverse-processing
//!   requirement so a substitution becomes the lookahead context of an
//!   earlier (more-leftward) position.
//!
//! ## What lookup types the display-toggled catalogue uses
//!
//! Most display-toggled features the caller-driven `shape_text` API
//! is meant to expose are dispatched as one or more of the four
//! supported lookup types. The mapping:
//!
//! - `smcp` / `c2sc` → one upper / lower glyph → one small-cap glyph
//!   (LookupType 1, typically Format 2 array).
//! - `case` → one paren / bracket / hyphen → its case-sensitive
//!   variant (LookupType 1, typically Format 2).
//! - `salt` / `ss01..ss20` → one glyph → one stylistic alternate
//!   (LookupType 1, Format 1 delta or Format 2 array; some fonts
//!   use LookupType 3 here when there's more than one alternate per
//!   covered glyph — the round-156 pass picks alternate 0).
//! - `aalt` → "access all alternates" — typically a mix of LookupType
//!   1 (single substitution into the principal alternate) and
//!   LookupType 3 (the full per-glyph `AlternateSet` for ad-hoc
//!   alternate access). Round 156 dispatches both.
//! - `frac` → digit-to-numerator / denominator routing (LookupType 1
//!   for the digit reshape; the contextual `1/2` collapse is a
//!   chained-context Type-6 rule, now dispatched via
//!   `apply_context_lookup`).
//! - `sups` / `subs` → digit → superscript / subscript digit
//!   (LookupType 1, Format 2 typically).
//! - `liga` / `dlig` / `rlig` → multi-glyph → single ligature glyph
//!   (LookupType 4, Format 1 — exclusively in practice).
//! - `ccmp` → split precomposed glyph → base + combining mark
//!   (LookupType 2 Format 1 — already wired in round 125).
//!
//! Fonts that ship a non-Type-1/2/4 sub-lookup under `frac` (the
//! contextual collapse rule) get the type-1 component applied here
//! and the contextual rule **silently skipped** — which is enough
//! for the round-89 surface (digits visibly reshape) but doesn't
//! exhaust the `frac` feature.
//!
//! ## Script tag probing
//!
//! The auto-probing entry [`shape_text_with_font`] walks the registered
//! OpenType script tag priority list:
//! `latn` → `cyrl` → `grek` → `arab` → `hebr` → `thai` → `deva` →
//! `beng` → `taml` / `tml2` → `gujr` / `gjr2` → `guru` / `gur2` →
//! `knda` / `knd2` → `mlym` / `mlm2` → `orya` / `ory2` → `telu` /
//! `tel2` → `sinh` → `khmr` → `lao ` → `mymr` / `mym2` → `hang` →
//! `hani` → `kana` → `DFLT`. The first script tag whose feature list
//! contains a requested feature wins — its lookup-index list is
//! harvested, the remaining tags are not consulted for that feature.
//! Two requested features can resolve under two different script tags
//! (e.g. `smcp` under `latn`, a Cyrillic-specific `salt` under
//! `cyrl`); each is resolved independently. The Indic v2 tags
//! (`tml2`, `dev2`, etc.) and Hangul / Han / Kana tags broaden the
//! caller-driven surface to scripts that previously only had GSUB
//! reachable through the per-script shaping pipelines.
//!
//! Callers that already know the script of their run — typically
//! because the run came out of a script-segmenter or because the
//! caller is shaping a known-language string — should prefer
//! [`shape_text_with_script_with_font`] which takes an explicit
//! script tag, skipping the priority walk and avoiding the
//! occasional ambiguity when two scripts publish the same feature
//! tag (e.g. `liga` under both `latn` and `arab`).
//!
//! ## Caller-driven Type-3 alternate-index selection (round 183)
//!
//! The OpenType spec doesn't pin which entry of an `AlternateSet` the
//! layout engine picks for a Type-3 (Alternate Substitution) hit —
//! §6.2.3 reads "the application of the OpenType Layout engine selects
//! an alternate". The round-89/125/128/156 surface defaults to
//! `alternateIndex = 0`, which matches what `aalt` / `salt` are designed
//! to produce without an explicit pick. Round 183 adds two paired
//! entry points — [`shape_text_with_alternates_with_font`] and
//! [`shape_text_with_script_and_alternates_with_font`] — that take a
//! caller-provided per-feature alternate index, so a higher-level shaper
//! can expose the "show me alternate #1" / "show me alternate #2" UX
//! that fonts like Inter Variable and DejaVu ship multi-entry
//! AlternateSets for.
//!
//! - The per-feature index is only consulted on Type-3 (Alternate)
//!   lookups. Lookups of Type 1 / 2 / 4 referenced by the same feature
//!   tag dispatch through their existing length-changing / length-
//!   preserving walkers unchanged — the alternate index is silently
//!   ignored for those.
//! - When `alternate_index` is out of range for a covered slot's
//!   `AlternateSet` (the underlying `oxideav-ttf` accessor returns
//!   `None`), the slot passes through unchanged rather than panicking
//!   or substituting a different index. This is the safest fallback
//!   for callers that don't know the per-font alternate count — they
//!   can request index 3 unconditionally and get "alternate 3 if the
//!   font has one, default cmap glyph otherwise".
//! - Features not present in the caller's per-feature list use the
//!   round-156 default `alternateIndex = 0`. So
//!   `shape_text_with_alternates(text, &[(*b"salt", 2)])` flips `salt`
//!   to alternate-2 while leaving `aalt` / any other Type-3 feature
//!   the caller bundles in at the default-0 contract.
//!
//! Two paired script-resolution surfaces mirror the round-89 /
//! round-175 split: [`shape_text_with_alternates_with_font`] auto-probes
//! the broadened script-tag priority list;
//! [`shape_text_with_script_and_alternates_with_font`] takes an explicit
//! script tag and resolves every feature against it directly.
//!
//! ## Idempotence + ordering
//!
//! Features are applied in the order they appear in the caller's
//! `features` slice. The OpenType spec doesn't pin an inter-feature
//! application order beyond "required-feature first"; production
//! shapers either follow the font's declaration order or apply
//! features per a registered-feature priority list. We pick the
//! simpler "caller-controlled order" so calling
//! `shape_text(text, &[*b"smcp", *b"salt"])` lets the caller flip
//! the order if needed without scribe imposing one.
//!
//! Each lookup is applied independently across the run; the lookup's
//! coverage table determines per-glyph whether it fires. Lookups
//! whose coverage doesn't match are a silent no-op.

use crate::shaping::plan::LayoutPlan;
use oxideav_ttf::Font;

/// Shape `text` against `font` with the caller-specified GSUB
/// feature tags applied. Returns the post-substitution glyph IDs.
///
/// Steps:
/// 1. cmap every character in `text` (`.notdef` for missing chars).
/// 2. For each requested feature tag (in caller order), resolve the
///    lookup-index list under the script-tag priority and apply
///    every LookupType-1 (single), LookupType-2 (multiple),
///    LookupType-3 (alternate, default `alternateIndex = 0`),
///    LookupType-4 (ligature), LookupType-5 (contextual),
///    LookupType-6 (chained-contextual), and LookupType-8 (reverse-
///    chaining contextual single) lookup to the running glyph list.
/// 3. Return the final glyph IDs (length may differ from the cmap'd
///    input when a LookupType-2 lookup splits or deletes glyphs, or
///    when a LookupType-4 lookup collapses N components into one
///    ligature glyph).
///
/// Empty `text` yields an empty `Vec`. Empty `features` yields the
/// pure-cmap output (no GSUB applied) — useful as a "what does this
/// font do for cmap-only" baseline.
///
/// See the module-level docs for the lookup-type and script-tag
/// scoping rules.
pub fn shape_text_with_font(font: &Font<'_>, text: &str, features: &[[u8; 4]]) -> Vec<u16> {
    shape_text_inner(font, &LayoutPlan::new(), text, features, None, &[])
}

/// Round 183 — shape `text` against `font` with the caller-specified
/// GSUB feature tags applied, allowing per-feature **alternate-index**
/// selection for Type-3 (Alternate Substitution) lookups.
///
/// `feature_alternates` is a list of `(feature_tag, alternate_index)`
/// pairs. When a feature in `feature_alternates` dispatches a Type-3
/// lookup, the named `alternate_index` is used instead of the
/// round-156 default `0`. Features not in this list (whether
/// present in some other way or implicitly via the priority walk)
/// retain the default `alternateIndex = 0` contract.
///
/// The set of features applied is the union of the tags listed in
/// `feature_alternates` (so the caller doesn't need to repeat tags
/// in a separate `features` argument). Feature application order is
/// the order they appear in `feature_alternates`.
///
/// When `alternate_index` is out of range for a covered glyph's
/// `AlternateSet`, the slot passes through unchanged — the safe
/// fallback for callers that don't pre-probe per-font alternate
/// counts. Length-preservation of Type-3 lookups is unchanged.
///
/// Type-1 (Single), Type-2 (Multiple), and Type-4 (Ligature)
/// lookups dispatched by the same feature tag ignore the alternate
/// index and follow the round-89 / round-125 / round-128 semantics
/// unchanged.
///
/// Mirrors the auto-probe script-tag resolution of
/// [`shape_text_with_font`] — every feature tag is resolved against
/// the broadened priority list (`script_tag_probe_list`). Use
/// [`shape_text_with_script_and_alternates_with_font`] for the
/// deterministic-resolution mirror.
pub fn shape_text_with_alternates_with_font(
    font: &Font<'_>,
    text: &str,
    feature_alternates: &[([u8; 4], u16)],
) -> Vec<u16> {
    let features: Vec<[u8; 4]> = feature_alternates.iter().map(|(tag, _)| *tag).collect();
    shape_text_inner(
        font,
        &LayoutPlan::new(),
        text,
        &features,
        None,
        feature_alternates,
    )
}

/// Shape `text` against `font` with the caller-specified GSUB feature
/// tags applied under the explicit `script_tag`. Returns the post-
/// substitution glyph IDs.
///
/// Unlike [`shape_text_with_font`], this entry point bypasses the
/// script-tag priority walk and resolves every feature tag against
/// `script_tag` alone (with the language system's `DefaultLangSys`).
/// If `script_tag` is unknown to the font, every requested feature
/// resolves to an empty lookup list and the function returns the
/// pure-cmap output.
///
/// Callers should use this entry point when they already know the
/// script of the run — typically because the run came out of a
/// script-segmenter or because the caller is shaping a known-language
/// string. Two examples:
///
/// - An Arabic shaper that has already done its joining-class pass
///   and wants `liga` resolved against `arab` rather than `latn`
///   (the script-priority walk would otherwise pick `latn` first if
///   the font publishes `liga` under both — a rare but real case
///   for multi-script fonts).
/// - A CJK pipeline that wants `vert` / `vrt2` resolved against
///   `hani` / `kana` / `hang` to switch a horizontal-form run to
///   the vertical-form glyphs.
///
/// Mirrors [`shape_text_with_font`]'s LookupType-1/2/3/4 dispatch
/// semantics: Type 1 (single substitution) and Type 3 (alternate,
/// `alternateIndex = 0`) are length-preserving; Type 2 (multiple
/// substitution) may split or delete; Type 4 (ligature) shortens the
/// run. Lookups of other declared types referenced by the requested
/// features are silently skipped.
pub fn shape_text_with_script_with_font(
    font: &Font<'_>,
    text: &str,
    script_tag: [u8; 4],
    features: &[[u8; 4]],
) -> Vec<u16> {
    shape_text_inner(
        font,
        &LayoutPlan::new(),
        text,
        features,
        Some(script_tag),
        &[],
    )
}

/// Round 183 — explicit-script-tag mirror of
/// [`shape_text_with_alternates_with_font`].
///
/// Every requested feature is resolved against `script_tag` alone (no
/// priority walk); per-feature Type-3 alternate indices come from
/// `feature_alternates`. Semantics for Type-1 / 2 / 3 / 4 dispatch are
/// identical to [`shape_text_with_alternates_with_font`] except for the
/// single-script resolution.
///
/// Useful for callers that already know the script of their run and
/// also want non-default Type-3 alternates — for example, a CJK
/// pipeline forcing `aalt` against `hani` with alternate-1 to expose
/// the font's second-stylistic-set glyph for a particular CJK
/// codepoint.
pub fn shape_text_with_script_and_alternates_with_font(
    font: &Font<'_>,
    text: &str,
    script_tag: [u8; 4],
    feature_alternates: &[([u8; 4], u16)],
) -> Vec<u16> {
    let features: Vec<[u8; 4]> = feature_alternates.iter().map(|(tag, _)| *tag).collect();
    shape_text_inner(
        font,
        &LayoutPlan::new(),
        text,
        &features,
        Some(script_tag),
        feature_alternates,
    )
}

/// Round 362 — shape `text` against `font` with the caller-specified
/// GSUB feature tags applied **and then positioned** through the full
/// GPOS pass, returning [`crate::PositionedGlyph`]s rather than bare glyph IDs.
///
/// Where [`shape_text_with_font`] stops after GSUB substitution and
/// hands back the post-substitution glyph IDs, this entry point bridges
/// the substitution half to the positioning half: the substituted run is
/// fed to [`crate::shaper::position_run_with_font`], which applies pair
/// kerning, SinglePos (LookupType 1), mark-to-base / mark-to-mark /
/// mark-to-ligature attachment (LookupTypes 4 / 6 / 5), cursive
/// attachment (LookupType 3), and contextual / chained-contextual
/// positioning (LookupTypes 7 / 8). The result is a render-ready run with
/// per-glyph advances and offsets, exactly as the always-on
/// [`crate::shaper::shape_run_with_font`] pipeline produces — but with
/// the caller's optional/discretionary features (`smcp`, `frac`, `sups`,
/// `onum`, stylistic sets, …) folded into the substitution stage.
///
/// `size_px` and the font's `unitsPerEm` set the design-unit→raster-pixel
/// scale. `face_idx` tags every output glyph (0 for a single-face
/// caller).
///
/// Component-count tracking: when a requested feature dispatches a
/// LookupType-4 ligature, the collapsed glyph's component count is
/// recorded so the mark-to-ligature positioning path can associate a
/// trailing mark with the right ligature component. Length-changing
/// contextual rewrites (LookupTypes 5 / 6) reset every component count to
/// 1 — the mark-to-ligature path then simply doesn't fire on that run,
/// falling back to mark-to-base (the correct graceful degradation; see
/// [`crate::shaper::position_run_with_font`]).
///
/// Empty `text` or `size_px <= 0.0` yields an empty `Vec`. Empty
/// `features` positions the pure-cmap run — equivalent to the always-on
/// pipeline minus its `ccmp` / `calt` passes.
pub fn position_text_with_features_with_font(
    font: &Font<'_>,
    text: &str,
    size_px: f32,
    features: &[[u8; 4]],
    face_idx: u16,
) -> Vec<crate::shaper::PositionedGlyph> {
    position_text_inner(
        font,
        &LayoutPlan::new(),
        text,
        size_px,
        features,
        None,
        &[],
        face_idx,
    )
}

/// Round 362 — explicit-script-tag mirror of
/// [`position_text_with_features_with_font`].
///
/// Every requested feature is resolved against `script_tag` alone (no
/// priority walk), then the substituted run is positioned through the
/// full GPOS pass. Use this when the caller already knows the run's
/// script (e.g. from a script-segmenter) so a feature published under
/// two scripts resolves deterministically.
pub fn position_text_with_script_and_features_with_font(
    font: &Font<'_>,
    text: &str,
    size_px: f32,
    script_tag: [u8; 4],
    features: &[[u8; 4]],
    face_idx: u16,
) -> Vec<crate::shaper::PositionedGlyph> {
    position_text_inner(
        font,
        &LayoutPlan::new(),
        text,
        size_px,
        features,
        Some(script_tag),
        &[],
        face_idx,
    )
}

/// Round 362 — alternate-index-aware mirror of
/// [`position_text_with_features_with_font`].
///
/// `feature_alternates` carries `(feature_tag, alternate_index)` pairs
/// consumed by Type-3 (Alternate) lookups exactly as in
/// [`shape_text_with_alternates_with_font`]; the substituted run is then
/// positioned through the full GPOS pass. The applied feature set is the
/// union of the tags in `feature_alternates`.
pub fn position_text_with_alternates_with_font(
    font: &Font<'_>,
    text: &str,
    size_px: f32,
    feature_alternates: &[([u8; 4], u16)],
    face_idx: u16,
) -> Vec<crate::shaper::PositionedGlyph> {
    let features: Vec<[u8; 4]> = feature_alternates.iter().map(|(tag, _)| *tag).collect();
    position_text_inner(
        font,
        &LayoutPlan::new(),
        text,
        size_px,
        &features,
        None,
        feature_alternates,
        face_idx,
    )
}

/// Internal positioned mirror of [`shape_text_inner`]. Runs the same
/// per-feature GSUB dispatch while tracking each output glyph's ligature
/// component count, then positions the substituted run through
/// [`crate::shaper::position_run_with_font`].
///
/// The component-count vector runs parallel to the glyph buffer: 1 for an
/// un-ligated glyph, N for an N-component ligature collapsed by a
/// LookupType-4 lookup. Type-1 / Type-3 substitutions are
/// length-preserving and leave the component count of the slot intact.
/// Type-2 (multiple) substitution splits one glyph into several, all of
/// which become single-component. A length-changing Type-5 / Type-6
/// contextual rewrite cannot be tracked component-wise (the dependency
/// returns an opaque rewritten run), so the whole component vector resets
/// to all-1 — matching the `calt`-mutation fallback in
/// [`crate::shaper::shape_run_with_font`].
#[allow(clippy::too_many_arguments)] // one positioning request, spelled out
pub(crate) fn position_text_inner(
    font: &Font<'_>,
    plan: &LayoutPlan,
    text: &str,
    size_px: f32,
    features: &[[u8; 4]],
    script_tag: Option<[u8; 4]>,
    feature_alternates: &[([u8; 4], u16)],
    face_idx: u16,
) -> Vec<crate::shaper::PositionedGlyph> {
    if text.is_empty() || size_px <= 0.0 || !size_px.is_finite() {
        return Vec::new();
    }
    let upem = font.units_per_em().max(1) as f32;
    let scale = size_px / upem;

    // Step 1: cmap.
    let raw_gids: Vec<u16> = text
        .chars()
        .map(|ch| font.glyph_index(ch).unwrap_or(0))
        .collect();

    let (gids, comps) = substitute_features_tracking_components(
        font,
        plan,
        &raw_gids,
        features,
        script_tag,
        feature_alternates,
    );

    crate::shaper::position_run_planned(font, plan, &gids, &comps, scale, face_idx)
}

/// Round 362 — position an **already-cmap'd** glyph run through the
/// caller-requested GSUB features and the full GPOS pass.
///
/// This is the pre-cmap'd sibling of
/// [`position_text_with_features_with_font`], for callers (notably
/// [`crate::FaceChain`]) that have already done their own
/// codepoint→glyph mapping — including script-specific pre-shaping such
/// as Arabic presentation-form translation or Indic cluster reorder —
/// and want the caller-feature substitution + positioning applied to the
/// resulting glyph IDs. `scale = size_px / unitsPerEm`.
///
/// The same component-count tracking, length-changing-rewrite reset, and
/// graceful mark-to-base fallback as
/// [`position_text_with_features_with_font`] apply.
pub fn position_gids_with_features_with_font(
    font: &Font<'_>,
    raw_gids: &[u16],
    scale: f32,
    features: &[[u8; 4]],
    face_idx: u16,
) -> Vec<crate::shaper::PositionedGlyph> {
    position_gids_with_features_planned(
        font,
        &LayoutPlan::new(),
        raw_gids,
        scale,
        features,
        face_idx,
    )
}

/// [`position_gids_with_features_with_font`] with the font's kept
/// [`LayoutPlan`].
pub(crate) fn position_gids_with_features_planned(
    font: &Font<'_>,
    plan: &LayoutPlan,
    raw_gids: &[u16],
    scale: f32,
    features: &[[u8; 4]],
    face_idx: u16,
) -> Vec<crate::shaper::PositionedGlyph> {
    if raw_gids.is_empty() {
        return Vec::new();
    }
    let (gids, comps) =
        substitute_features_tracking_components(font, plan, raw_gids, features, None, &[]);
    crate::shaper::position_run_planned(font, plan, &gids, &comps, scale, face_idx)
}

/// Apply the caller-requested GSUB `features` to `raw_gids`, returning
/// the substituted glyph run alongside a parallel ligature-component
/// tally for the GPOS mark-to-ligature pass.
///
/// The component-count vector runs parallel to the glyph buffer: 1 for an
/// un-ligated glyph, N for an N-component ligature collapsed by a
/// LookupType-4 lookup. Type-1 / Type-3 substitutions are
/// length-preserving and leave the component count of the slot intact.
/// Type-2 (multiple) substitution splits one glyph into several, all of
/// which become single-component. A length-changing Type-5 / Type-6
/// contextual rewrite cannot be tracked component-wise (the dependency
/// returns an opaque rewritten run), so the whole component vector resets
/// to all-1 — matching the `calt`-mutation fallback in
/// [`crate::shaper::shape_run_with_font`].
///
/// `script_tag` `Some(tag)` resolves every feature against `tag` alone;
/// `None` walks the script-tag priority list. `feature_alternates`
/// provides per-feature Type-3 alternate indices (default 0).
fn substitute_features_tracking_components(
    font: &Font<'_>,
    plan: &LayoutPlan,
    raw_gids: &[u16],
    features: &[[u8; 4]],
    script_tag: Option<[u8; 4]>,
    feature_alternates: &[([u8; 4], u16)],
) -> (Vec<u16>, Vec<u16>) {
    let mut gids: Vec<u16> = raw_gids.to_vec();
    // Parallel ligature-component tally — every input glyph is a single
    // component until a Type-4 ligature collapses several into one.
    let mut comps: Vec<u16> = vec![1u16; gids.len()];

    if features.is_empty() {
        return (gids, comps);
    }

    let lookup_type_of = |idx: u16| plan.gsub_lookup_type(font, idx);

    for feature_tag in features {
        let lookups = match script_tag {
            Some(tag) => plan.gsub_feature_lookups(font, tag, feature_tag),
            None => resolve_feature_lookups(font, plan, feature_tag),
        };
        let alt_index: u16 = feature_alternates
            .iter()
            .find(|(t, _)| t == feature_tag)
            .map(|(_, idx)| *idx)
            .unwrap_or(0);
        for lookup_idx in lookups {
            match lookup_type_of(lookup_idx) {
                Some(1) => {
                    // Single substitution — length-preserving, leaves
                    // every slot's component count untouched.
                    for slot in gids.iter_mut() {
                        if let Some(rep) = font.gsub_apply_lookup_type_1(lookup_idx, *slot) {
                            *slot = rep;
                        }
                    }
                }
                Some(2) => {
                    // Multiple substitution — one glyph splits into N;
                    // each output glyph is single-component.
                    let mut pos = 0usize;
                    while pos < gids.len() {
                        if let Some(seq) = font.gsub_apply_lookup_type_2(lookup_idx, gids[pos]) {
                            let new_len = seq.len();
                            gids.splice(pos..pos + 1, seq);
                            comps.splice(pos..pos + 1, vec![1u16; new_len]);
                            pos += new_len;
                        } else {
                            pos += 1;
                        }
                    }
                }
                Some(3) => {
                    // Alternate substitution — length-preserving.
                    for slot in gids.iter_mut() {
                        if let Some(rep) =
                            font.gsub_apply_lookup_type_3(lookup_idx, *slot, alt_index)
                        {
                            *slot = rep;
                        }
                    }
                }
                Some(4) => {
                    // Ligature substitution — N components collapse into
                    // one glyph; record the component count so the
                    // mark-to-ligature positioning path can target the
                    // right component.
                    let mut pos = 0usize;
                    while pos < gids.len() {
                        if let Some((replacement, consumed)) =
                            font.gsub_apply_lookup_type_4(lookup_idx, &gids[pos..])
                        {
                            if consumed == 0 {
                                pos += 1;
                                continue;
                            }
                            gids.splice(pos..pos + consumed, std::iter::once(replacement));
                            let comp = consumed.min(u16::MAX as usize) as u16;
                            comps.splice(pos..pos + consumed, std::iter::once(comp));
                            pos += 1;
                        } else {
                            pos += 1;
                        }
                    }
                }
                Some(5) => {
                    let before = gids.len();
                    gids = apply_context_lookup(font, lookup_idx, gids, false);
                    if gids.len() != before {
                        comps = vec![1u16; gids.len()];
                    }
                }
                Some(6) => {
                    let before = gids.len();
                    gids = apply_context_lookup(font, lookup_idx, gids, true);
                    if gids.len() != before {
                        comps = vec![1u16; gids.len()];
                    }
                }
                Some(8) => {
                    // Reverse-chaining single substitution —
                    // length-preserving.
                    apply_reverse_chain_lookup(font, lookup_idx, &mut gids);
                }
                _ => {}
            }
        }
    }

    // Belt-and-braces: a malformed font whose contextual rewrites left
    // the two buffers out of sync shouldn't be able to mis-index the
    // mark-to-ligature pass — `position_run_with_font` already tolerates
    // a short `comps` (missing entries default to single-component), but
    // a length mismatch the other way is normalised here.
    if comps.len() != gids.len() {
        comps = vec![1u16; gids.len()];
    }

    (gids, comps)
}

/// Internal shared body for [`shape_text_with_font`] and
/// [`shape_text_with_script_with_font`] (and the round-183 alternate-
/// index variants). When `script_tag` is `Some(tag)`, every feature is
/// resolved against `tag` alone; when `None`, the script-tag priority
/// list is walked per [`resolve_feature_lookups`].
///
/// `feature_alternates` (round 183) provides per-feature alternate
/// indices for Type-3 dispatch. When a feature being walked appears
/// in this list, its first matching entry's alternate index is used
/// for Type-3 lookups; otherwise the round-156 default `0` applies.
/// The list is short in practice (typically 1-3 entries), so a linear
/// search per feature is cheaper than building a hash map.
pub(crate) fn shape_text_inner(
    font: &Font<'_>,
    plan: &LayoutPlan,
    text: &str,
    features: &[[u8; 4]],
    script_tag: Option<[u8; 4]>,
    feature_alternates: &[([u8; 4], u16)],
) -> Vec<u16> {
    if text.is_empty() {
        return Vec::new();
    }
    // Step 1: cmap.
    let mut gids: Vec<u16> = text
        .chars()
        .map(|ch| font.glyph_index(ch).unwrap_or(0))
        .collect();

    if features.is_empty() {
        return gids;
    }

    // Step 2: per-feature dispatch.
    let lookup_type_of = |idx: u16| plan.gsub_lookup_type(font, idx);

    for feature_tag in features {
        let lookups = match script_tag {
            Some(tag) => plan.gsub_feature_lookups(font, tag, feature_tag),
            None => resolve_feature_lookups(font, plan, feature_tag),
        };
        // Round 183: per-feature Type-3 alternate index — defaults to
        // 0 (round-156 contract) when this feature isn't named in
        // `feature_alternates`.
        let alt_index: u16 = feature_alternates
            .iter()
            .find(|(t, _)| t == feature_tag)
            .map(|(_, idx)| *idx)
            .unwrap_or(0);
        for lookup_idx in lookups {
            match lookup_type_of(lookup_idx) {
                Some(1) => {
                    // LookupType 1 (Single Substitution): one input
                    // glyph → one output glyph. Length-preserving.
                    for slot in gids.iter_mut() {
                        if let Some(rep) = font.gsub_apply_lookup_type_1(lookup_idx, *slot) {
                            *slot = rep;
                        }
                    }
                }
                Some(2) => {
                    // LookupType 2 (Multiple Substitution, Format 1):
                    // one input glyph → N output glyphs (N may be 0
                    // for the deletion edge case the spec permits).
                    // Walk the buffer left-to-right; when a slot is
                    // covered, splice the returned sequence in place
                    // of the single input glyph and advance past the
                    // inserted run so the same lookup doesn't re-
                    // match its own output (mirrors the
                    // `apply_one_lookup` strategy in
                    // `shaping::general`).
                    let mut pos = 0usize;
                    while pos < gids.len() {
                        if let Some(seq) = font.gsub_apply_lookup_type_2(lookup_idx, gids[pos]) {
                            let new_len = seq.len();
                            gids.splice(pos..pos + 1, seq);
                            pos += new_len;
                        } else {
                            pos += 1;
                        }
                    }
                }
                Some(3) => {
                    // LookupType 3 (Alternate Substitution, Format 1):
                    // covered glyph → one entry from its `AlternateSet`.
                    // The spec doesn't pin which alternate the engine
                    // picks ("the application of the OpenType Layout
                    // engine selects an alternate"); the default is
                    // index 0, which is what `aalt` / `salt` are
                    // designed to produce without a user-specified
                    // pick. As of round 183, the caller can provide a
                    // per-feature alternate index via the
                    // `feature_alternates` argument — see the
                    // module-level "Caller-driven Type-3 alternate-
                    // index selection" section. Length-preserving,
                    // mirrors the Type-1 walker exactly. When the
                    // requested `alternate_index` is out of range for
                    // a covered slot's AlternateSet, `oxideav-ttf`'s
                    // `gsub_apply_lookup_type_3` returns `None` and
                    // we leave the slot unchanged (round-183
                    // out-of-range fallback contract).
                    for slot in gids.iter_mut() {
                        if let Some(rep) =
                            font.gsub_apply_lookup_type_3(lookup_idx, *slot, alt_index)
                        {
                            *slot = rep;
                        }
                    }
                }
                Some(4) => {
                    // LookupType 4 (Ligature Substitution, Format 1):
                    // N input component glyphs → one ligature glyph.
                    // Walk the buffer left-to-right; at each cursor
                    // position, ask `oxideav-ttf` whether the lookup
                    // matches the prefix starting at the cursor.
                    // `gsub_apply_lookup_type_4(idx, &gids[pos..])`
                    // returns `Some((replacement, consumed))` when a
                    // ligature applies; we splice
                    // `gids[pos..pos+consumed]` to the single
                    // replacement glyph and advance the cursor by 1
                    // (past the new ligature). The ligature glyph
                    // typically lives outside the basic-alphabet GID
                    // range, so re-matching the same lookup on the
                    // output is benign — but advancing by 1 is what
                    // `Shaper::shape`'s round-1 ligature pass already
                    // does and is the natural mirror of the type-2
                    // walker above.
                    let mut pos = 0usize;
                    while pos < gids.len() {
                        if let Some((replacement, consumed)) =
                            font.gsub_apply_lookup_type_4(lookup_idx, &gids[pos..])
                        {
                            if consumed == 0 {
                                // Defensive: a degenerate
                                // `componentCount = 0` ligature record
                                // would loop without this guard. The
                                // spec doesn't allow it, but a
                                // malformed font shouldn't be able to
                                // hang the shaper.
                                pos += 1;
                                continue;
                            }
                            gids.splice(pos..pos + consumed, std::iter::once(replacement));
                            pos += 1;
                        } else {
                            pos += 1;
                        }
                    }
                }
                Some(5) => {
                    // LookupType 5 (Contextual Substitution): match an
                    // input glyph window (Format 1 sequence rules,
                    // Format 2 class-based, Format 3 coverage-based) and
                    // dispatch the rule's nested `SequenceLookupRecord`
                    // sub-lookups at the matched window. The dependency
                    // resolves the whole rule (including the recursive
                    // sub-lookup expansion) and returns the rewritten
                    // run; this layer only owns the left-to-right scan.
                    gids = apply_context_lookup(font, lookup_idx, gids, false);
                }
                Some(6) => {
                    // LookupType 6 (Chained Contexts Substitution): as
                    // type 5 but the match window is bracketed by a
                    // backtrack (preceding) and lookahead (following)
                    // coverage sequence. Same scan + nested-record
                    // dispatch model — `gsub_apply_lookup_type_6`
                    // returns the rewritten run on a match.
                    gids = apply_context_lookup(font, lookup_idx, gids, true);
                }
                Some(8) => {
                    // LookupType 8 (Reverse Chaining Contextual Single
                    // Substitution): one input glyph → one substitute,
                    // gated on backtrack + lookahead coverage. Per the
                    // GSUB chapter "in processing a reverse chaining
                    // substitution, i begins at the logical end of the
                    // string and moves to the beginning" — we therefore
                    // walk the buffer right-to-left so an earlier
                    // substitution can become the lookahead context of a
                    // later (more-leftward) one, which is the entire
                    // point of the reverse-processing requirement.
                    apply_reverse_chain_lookup(font, lookup_idx, &mut gids);
                }
                _ => {
                    // Any other declared type is silently skipped —
                    // GPOS lookups referenced by a GSUB feature tag,
                    // or a future LookupType the dependency doesn't yet
                    // decode. `oxideav-ttf` returns `None` for a wrong-
                    // type call, so this arm only fires for types with
                    // no GSUB entry point at all.
                }
            }
        }
    }

    gids
}

/// Apply a single GSUB contextual (LookupType 5) or chained-contextual
/// (LookupType 6) lookup across `gids`, scanning every input position
/// left-to-right. Returns the rewritten run.
///
/// `chained` selects the entry point: `false` → `gsub_apply_lookup_type_5`
/// (no backtrack / lookahead, input window only), `true` →
/// `gsub_apply_lookup_type_6` (backtrack + lookahead bracketing).
///
/// Both entry points take `(lookup_index, &run, pos)` and return
/// `Some(rewritten_run)` when a sub-table matches around `pos`, with all
/// nested `SequenceLookupRecord` sub-lookups already dispatched by the
/// dependency. On a hit we adopt the rewrite and advance by one position
/// — re-examining the next slot rather than the just-rewritten one,
/// matching the `apply_one_lookup` strategy in [`crate::shaping::general`]
/// and avoiding a self-feeding loop when a rule's output re-satisfies its
/// own context. Iteration is bounded by `4 * len + 8` as a belt-and-
/// braces guard against a pathological font whose rewrite grows the run.
fn apply_context_lookup(
    font: &Font<'_>,
    lookup_idx: u16,
    gids: Vec<u16>,
    chained: bool,
) -> Vec<u16> {
    let mut current = gids;
    if current.is_empty() {
        return current;
    }
    let mut pos = 0usize;
    let mut iter_budget = current.len() * 4 + 8;
    while pos < current.len() && iter_budget > 0 {
        iter_budget -= 1;
        let hit = if chained {
            font.gsub_apply_lookup_type_6(lookup_idx, &current, pos)
        } else {
            font.gsub_apply_lookup_type_5(lookup_idx, &current, pos)
        };
        if let Some(rewritten) = hit {
            current = rewritten;
        }
        pos += 1;
    }
    current
}

/// Apply a single GSUB reverse-chaining contextual single-substitution
/// (LookupType 8) lookup across `gids` in place.
///
/// The GSUB chapter requires reverse-order processing: "in processing a
/// reverse chaining substitution, i begins at the logical end of the
/// string and moves to the beginning." We therefore walk `pos` from the
/// last glyph back to the first. `gsub_apply_lookup_type_8` answers, per
/// position, "does the input coverage cover `gids[pos]` and do the
/// backtrack / lookahead coverages match the surrounding glyphs?" —
/// returning the single replacement glyph on a hit. Because the lookup
/// is single-substitution it never changes the run length, so the
/// right-to-left walk over fixed indices is exact: a substitution made
/// at a higher index is already in place when a lower index inspects it
/// as part of its lookahead context, which is the behaviour the
/// reverse-processing rule exists to guarantee.
fn apply_reverse_chain_lookup(font: &Font<'_>, lookup_idx: u16, gids: &mut [u16]) {
    if gids.is_empty() {
        return;
    }
    for pos in (0..gids.len()).rev() {
        if let Some(rep) = font.gsub_apply_lookup_type_8(lookup_idx, gids, pos) {
            gids[pos] = rep;
        }
    }
}

/// Resolve `feature_tag` against the broadened script-tag priority
/// list. Returns the lookup indices of the *first* script tag whose
/// feature list contains a matching feature. Empty when no script
/// publishes this feature.
///
/// The list covers the registered OpenType script tags for every
/// shaping context scribe touches today: Latin / Cyrillic / Greek
/// (the round-15 always-on group), the Arabic / Hebrew / Thai script
/// tags whose runs flow through `shaping::arabic` / `shaping::indic`,
/// the Indic v1 + v2 tags (`taml` vs `tml2`, etc. — fonts published
/// after OpenType 1.6 typically expose features under the v2 tag),
/// the South-East Asian Brahmic tags (`khmr`, `lao `, `mymr` /
/// `mym2`), and the CJK tags (`hang` for Hangul, `hani` for Han,
/// `kana` for Hiragana / Katakana). The `DFLT` script tag remains
/// the final fallback per OpenType convention. The list is ordered
/// so that the round-15-original four tags (`latn` / `cyrl` / `grek`
/// / `DFLT`) keep their resolution priority for the legacy pure-
/// Latin usage; non-Latin tags are appended after `DFLT` only when
/// no earlier tag matched — which is a no-op in practice because
/// `DFLT` already terminates the search in the Latin case.
///
/// Two same-named feature tags published under two different scripts
/// (e.g. `liga` under both `latn` and `arab`) resolve to whichever
/// the earlier script tag in the list publishes. Callers that need
/// deterministic single-script resolution should drop to
/// [`shape_text_with_script_with_font`] which takes an explicit
/// script tag.
fn resolve_feature_lookups(font: &Font<'_>, plan: &LayoutPlan, feature_tag: &[u8; 4]) -> Vec<u16> {
    for &tag in script_tag_probe_list() {
        let hits = plan.gsub_feature_lookups(font, tag, feature_tag);
        if !hits.is_empty() {
            return hits;
        }
    }
    Vec::new()
}

/// The script-tag priority list used by [`resolve_feature_lookups`].
/// Order matches the documentation in the module-level doc-comment.
///
/// Each tag is a four-byte OpenType script tag (space-padded where
/// the registered name is shorter than four bytes, e.g. `lao `).
/// The list keeps the round-15 four-tag prefix (Latin / Cyrillic /
/// Greek / DFLT) at the head so existing callers' resolution order
/// is unchanged; the round-175 extension appends the registered
/// non-Latin script tags after `DFLT` so that non-Latin runs can now
/// reach GSUB through the caller-driven surface.
const SCRIPT_TAG_PROBE_LIST: &[[u8; 4]] = &[
    // Round-15 original tags (priority-preserving prefix).
    *b"latn", *b"cyrl", *b"grek", *b"DFLT", // Arabic + Hebrew (RTL scripts).
    *b"arab", *b"hebr", // Thai + Lao (no-halant Brahmic).
    *b"thai", *b"lao ",
    // Indic v1 + v2. OpenType 1.6 introduced the `*v2` tags for
    // Indic-shaping fonts that follow the modernised cluster
    // model; both are probed (v1 first; v2 second).
    *b"deva", *b"dev2", *b"beng", *b"bng2", *b"taml", *b"tml2", *b"gujr", *b"gjr2", *b"guru",
    *b"gur2", *b"knda", *b"knd2", *b"mlym", *b"mlm2", *b"orya", *b"ory2", *b"telu", *b"tel2",
    *b"sinh", // South-East Asian.
    *b"khmr", *b"mymr", *b"mym2", // CJK.
    *b"hang", *b"hani", *b"kana",
];

/// Accessor for the script-tag probe list used by
/// [`resolve_feature_lookups`]. Exposed at module scope (rather than
/// inlined) so the tests can grep the list for the registered tags
/// the documentation claims are covered.
fn script_tag_probe_list() -> &'static [[u8; 4]] {
    SCRIPT_TAG_PROBE_LIST
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEJAVU_BYTES: &[u8] = include_bytes!("../../tests/fixtures/DejaVuSans.ttf");
    const INTER_BYTES: &[u8] = include_bytes!("../../tests/fixtures/InterVariable.ttf");

    /// Empty input is always the empty run — features list shouldn't
    /// matter.
    #[test]
    fn empty_text_is_empty_vec() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            assert_eq!(shape_text_with_font(font, "", &[]).len(), 0);
            assert_eq!(shape_text_with_font(font, "", &[*b"smcp"]).len(), 0);
        })
        .unwrap();
    }

    /// Empty feature list returns the pure-cmap output unchanged.
    #[test]
    fn empty_features_is_cmap_identity() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            let got = shape_text_with_font(font, "abc", &[]);
            let expected: Vec<u16> = "abc"
                .chars()
                .map(|c| font.glyph_index(c).unwrap_or(0))
                .collect();
            assert_eq!(got, expected);
        })
        .unwrap();
    }

    /// Inter Variable publishes `smcp` under `latn`. Applying it to
    /// lowercase "abc" must yield three glyphs that differ — at
    /// minimum some of them — from the cmap output (they're the
    /// small-cap variants). We don't insist *every* slot moves
    /// because Inter's smcp coverage is sparse (the lowercase "c"
    /// shares a glyph with its small-cap form in some Inter
    /// versions, so its slot may legitimately pass through
    /// unchanged); the contract is the substitution surface ran, not
    /// that every glyph rebased.
    #[test]
    fn inter_smcp_substitutes_lowercase_ascii() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "abc", &[]);
            let smcp_on = shape_text_with_font(font, "abc", &[*b"smcp"]);
            assert_eq!(cmap_only.len(), 3);
            assert_eq!(smcp_on.len(), 3);
            assert_ne!(
                cmap_only, smcp_on,
                "smcp must reshape lowercase ASCII to small-cap glyphs"
            );
            // At least one slot changed.
            let changed = cmap_only.iter().zip(smcp_on.iter()).any(|(a, b)| a != b);
            assert!(
                changed,
                "smcp on Inter must remap at least one lowercase ASCII slot"
            );
        })
        .unwrap();
    }

    /// Inter publishes `sups` (superscripts). Applying it to digits
    /// must reshape at least one slot — the digits 0..9 all have
    /// dedicated superscript glyphs in Inter so we expect a
    /// substantial coverage hit, but we don't insist on every slot
    /// changing (a future Inter release might consolidate or move
    /// glyphs).
    #[test]
    fn inter_sups_substitutes_digits() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "0123", &[]);
            let sups_on = shape_text_with_font(font, "0123", &[*b"sups"]);
            assert_eq!(cmap_only.len(), 4);
            assert_eq!(sups_on.len(), 4);
            assert_ne!(cmap_only, sups_on);
            let changed = cmap_only.iter().zip(sups_on.iter()).any(|(a, b)| a != b);
            assert!(changed, "sups must remap at least one digit slot");
        })
        .unwrap();
    }

    /// `subs` (subscripts) mirror of the `sups` test — independent
    /// feature, must produce a different output from both cmap-only
    /// and from `sups`.
    #[test]
    fn inter_subs_is_distinct_from_sups() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "0123", &[]);
            let sups_on = shape_text_with_font(font, "0123", &[*b"sups"]);
            let subs_on = shape_text_with_font(font, "0123", &[*b"subs"]);
            assert_ne!(cmap_only, subs_on);
            assert_ne!(sups_on, subs_on, "sups and subs must reshape distinctly");
        })
        .unwrap();
    }

    /// Two features applied in sequence — first `smcp` turns the
    /// lowercase into small caps, then `case` (case-sensitive forms)
    /// runs against punctuation. The `case` feature on lowercase
    /// alone is a no-op (its coverage targets the punctuation), so
    /// the result is `smcp`-only on a pure-lowercase input.
    #[test]
    fn inter_smcp_then_case_on_lowercase_is_smcp_alone() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let smcp_alone = shape_text_with_font(font, "abc", &[*b"smcp"]);
            let smcp_then_case = shape_text_with_font(font, "abc", &[*b"smcp", *b"case"]);
            assert_eq!(
                smcp_alone, smcp_then_case,
                "case is a no-op on lowercase ASCII; result must match smcp alone"
            );
        })
        .unwrap();
    }

    /// Requesting an unknown feature tag is a clean no-op.
    #[test]
    fn unknown_feature_tag_is_identity() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "abc", &[]);
            // `zzzz` is not a registered OpenType feature.
            let unknown = shape_text_with_font(font, "abc", &[*b"zzzz"]);
            assert_eq!(cmap_only, unknown);
        })
        .unwrap();
    }

    /// A font without GSUB (or without the requested feature) is a
    /// no-op. DejaVu Sans does not publish `smcp` (its small-caps
    /// support is via a separate font file, not GSUB), so requesting
    /// it falls through to cmap identity.
    #[test]
    fn dejavu_smcp_unsupported_is_cmap_identity() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            assert!(
                !face.has_gsub_feature(*b"latn", *b"smcp"),
                "DejaVu Sans is the no-smcp control fixture for this test"
            );
            let cmap_only = shape_text_with_font(font, "abc", &[]);
            let smcp_on = shape_text_with_font(font, "abc", &[*b"smcp"]);
            assert_eq!(cmap_only, smcp_on);
        })
        .unwrap();
    }

    /// LookupType 4 (Ligature Substitution) is dispatched by
    /// `shape_text` as of round 128. DejaVu Sans publishes `liga`
    /// as a LookupType-4 lookup that collapses 'f'+'i' into the
    /// fi-ligature glyph. The round-128 contract: shaping "fi"
    /// with the `liga` feature returns *one* glyph (the ligature),
    /// not two (cmap output) — and that glyph is *different* from
    /// either input glyph.
    #[test]
    fn liga_collapses_fi_via_lookup_type_4() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            assert!(
                face.has_gsub_feature(*b"latn", *b"liga"),
                "DejaVu publishes `liga` — round-128 dispatches its lookup type 4"
            );
            let cmap_only = shape_text_with_font(font, "fi", &[]);
            let liga_on = shape_text_with_font(font, "fi", &[*b"liga"]);
            assert_eq!(cmap_only.len(), 2, "cmap maps 'f' and 'i' to two glyphs");
            assert_eq!(
                liga_on.len(),
                1,
                "round-128 collapses 'fi' into a single ligature glyph"
            );
            assert_ne!(
                liga_on[0], cmap_only[0],
                "the fi-ligature glyph differs from cmap('f')"
            );
            assert_ne!(
                liga_on[0], cmap_only[1],
                "the fi-ligature glyph differs from cmap('i')"
            );
        })
        .unwrap();
    }

    /// `liga` on a run of text where some slots can ligate and
    /// others can't must collapse only the ligatable prefix. DejaVu
    /// publishes "fi", "fl", and "ffi" / "ffl" but not e.g. "ab"; a
    /// string mixing both must keep the non-ligatable letters at
    /// their cmap output.
    #[test]
    fn liga_leaves_uncovered_glyphs_alone() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            // "abfi" → 'a', 'b' (no ligature) + 'fi' (ligature).
            let cmap_only = shape_text_with_font(font, "abfi", &[]);
            let liga_on = shape_text_with_font(font, "abfi", &[*b"liga"]);
            assert_eq!(cmap_only.len(), 4);
            assert_eq!(
                liga_on.len(),
                3,
                "'a', 'b' pass through; 'fi' collapses to one glyph"
            );
            // First two slots must be exactly the cmap output.
            assert_eq!(liga_on[0], cmap_only[0]);
            assert_eq!(liga_on[1], cmap_only[1]);
            // Trailing slot is the fi-ligature, which is a different
            // glyph from either 'f' or 'i'.
            assert_ne!(liga_on[2], cmap_only[2]);
            assert_ne!(liga_on[2], cmap_only[3]);
        })
        .unwrap();
    }

    /// `liga` applied to a string with no covered components is the
    /// cmap-identity. We use "abc" — DejaVu's `liga` lookup only
    /// fires on f/i/l/t component sequences, so a pure-alphabetical
    /// input must pass through unchanged.
    #[test]
    fn liga_is_identity_on_uncovered_run() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "abc", &[]);
            let liga_on = shape_text_with_font(font, "abc", &[*b"liga"]);
            assert_eq!(
                cmap_only, liga_on,
                "no component prefix in 'abc' matches DejaVu's liga lookup"
            );
        })
        .unwrap();
    }

    /// LookupType 3 (Alternate Substitution) is dispatched by
    /// `shape_text` as of round 156. Inter's `aalt` references a
    /// Type-3 lookup that covers lowercase 'a' with a non-cmap
    /// alternate at `alternateIndex = 0`. The round-156 contract:
    /// `shape_text("a", &[aalt])` reshapes the slot via Type 3,
    /// distinct from `cmap('a')`, with length preserved at 1.
    #[test]
    fn aalt_dispatches_lookup_type_3_on_inter() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "a", &[]);
            let aalt = shape_text_with_font(font, "a", &[*b"aalt"]);
            assert_eq!(cmap_only.len(), 1);
            assert_eq!(aalt.len(), 1, "Type 3 is length-preserving");
            assert_ne!(
                cmap_only[0], aalt[0],
                "round-156 reshapes 'a' via aalt's Type-3 alternate-0"
            );
        })
        .unwrap();
    }

    /// `aalt` on DejaVu Sans is a single Type-3 lookup. Re-applying
    /// the feature is a no-op because the AlternateSet coverage
    /// matches the input glyphs only, not the substitutes — so two
    /// applications must produce the same output as one.
    #[test]
    fn aalt_is_idempotent_on_dejavu() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            let once = shape_text_with_font(font, "Iaaly", &[*b"aalt"]);
            let twice = shape_text_with_font(font, "Iaaly", &[*b"aalt", *b"aalt"]);
            assert_eq!(once, twice, "aalt's Type-3 component must be idempotent");
        })
        .unwrap();
    }

    // ----- Round-175: explicit-script + broadened auto-probe -----

    /// The script-tag probe list keeps the round-15 four-tag prefix
    /// at the head. This is the precondition that guarantees existing
    /// Latin / Cyrillic / Greek / DFLT callers see no behaviour
    /// change from the round-175 broadening.
    #[test]
    fn round175_probe_list_prefix_is_round15_priority() {
        let list = script_tag_probe_list();
        assert!(list.len() >= 4, "probe list keeps round-15 four-tag prefix");
        assert_eq!(&list[..4], &[*b"latn", *b"cyrl", *b"grek", *b"DFLT"]);
    }

    /// The round-175 broadening must register every non-Latin script
    /// tag the documentation enumerates — Arabic / Hebrew / Thai /
    /// Lao / Indic v1+v2 / Khmer / Burmese v1+v2 / Hangul / Han /
    /// Kana. Otherwise the module docstring misleads callers.
    #[test]
    fn round175_probe_list_covers_broadened_scripts() {
        let list = script_tag_probe_list();
        for tag in [
            *b"arab", *b"hebr", *b"thai", *b"lao ", *b"deva", *b"dev2", *b"beng", *b"bng2",
            *b"taml", *b"tml2", *b"gujr", *b"gjr2", *b"guru", *b"gur2", *b"knda", *b"knd2",
            *b"mlym", *b"mlm2", *b"orya", *b"ory2", *b"telu", *b"tel2", *b"sinh", *b"khmr",
            *b"mymr", *b"mym2", *b"hang", *b"hani", *b"kana",
        ] {
            assert!(
                list.contains(&tag),
                "round-175 probe list must contain script tag {:?}",
                core::str::from_utf8(&tag).unwrap_or("???")
            );
        }
    }

    /// Explicit-script entry point with an unknown script tag must
    /// resolve every feature to an empty lookup list and return the
    /// pure-cmap output. `zzzz` is not a registered OpenType script
    /// tag (mirrors the unknown-feature-tag test from round 89).
    #[test]
    fn round175_explicit_unknown_script_is_cmap_identity() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "abc", &[]);
            let explicit_unknown =
                shape_text_with_script_with_font(font, "abc", *b"zzzz", &[*b"smcp"]);
            assert_eq!(
                cmap_only, explicit_unknown,
                "unknown script-tag must skip every feature"
            );
        })
        .unwrap();
    }

    /// Explicit-script entry point with an empty `features` slice
    /// always returns the pure-cmap output, regardless of script-tag
    /// validity. This mirrors the auto-probe contract.
    #[test]
    fn round175_explicit_empty_features_is_cmap_identity() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "Hello", &[]);
            let explicit_empty = shape_text_with_script_with_font(font, "Hello", *b"latn", &[]);
            assert_eq!(cmap_only, explicit_empty);
        })
        .unwrap();
    }

    /// Explicit-script entry point matches the auto-probe output when
    /// the auto-probe would have picked the same script. Inter's
    /// `smcp` resolves under `latn`, so requesting it explicitly
    /// against `latn` must agree with the auto-probe result.
    #[test]
    fn round175_explicit_latn_matches_auto_probe_on_smcp() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let auto = shape_text_with_font(font, "abc", &[*b"smcp"]);
            let explicit_latn =
                shape_text_with_script_with_font(font, "abc", *b"latn", &[*b"smcp"]);
            assert_eq!(
                auto, explicit_latn,
                "explicit `latn` resolution must agree with auto-probe on smcp"
            );
        })
        .unwrap();
    }

    /// Explicit-script entry point with `DFLT` matches the auto-probe
    /// for features that resolve under `DFLT` only (rare for Inter;
    /// the assertion here is just that the explicit path doesn't
    /// reach a different `DFLT` feature list than the auto-probe
    /// would after `latn`/`cyrl`/`grek` miss). We probe the bare-cmap
    /// case against a feature that no script publishes — the result
    /// must be cmap identity whether we hit the explicit `DFLT` or
    /// the auto-probe walk-and-fall-through.
    #[test]
    fn round175_explicit_dflt_unknown_feature_is_cmap_identity() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "abc", &[]);
            let auto = shape_text_with_font(font, "abc", &[*b"zzzz"]);
            let explicit_dflt =
                shape_text_with_script_with_font(font, "abc", *b"DFLT", &[*b"zzzz"]);
            assert_eq!(cmap_only, auto);
            assert_eq!(cmap_only, explicit_dflt);
        })
        .unwrap();
    }

    /// The broadened auto-probe must preserve the round-15 four-tag
    /// resolution for an existing Latin feature. Concretely: Inter's
    /// `smcp` still resolves under `latn` and the rebroadened probe
    /// returns the same glyph run as the round-15 baseline did. This
    /// is the no-regression guarantee for the broadening.
    #[test]
    fn round175_broadened_probe_preserves_latn_smcp_result() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            // Reconstruct the round-15 4-tag-only resolution by hand.
            let mut round15_hits: Vec<u16> = Vec::new();
            for tag in [*b"latn", *b"cyrl", *b"grek", *b"DFLT"] {
                let features = font.gsub_features_for_script(tag, None);
                for feat in features {
                    if feat.tag == *b"smcp" {
                        round15_hits.extend_from_slice(&feat.lookup_indices);
                    }
                }
                if !round15_hits.is_empty() {
                    break;
                }
            }
            let round175_hits = resolve_feature_lookups(font, &LayoutPlan::new(), b"smcp");
            assert_eq!(
                round15_hits, round175_hits,
                "broadened probe must preserve the round-15 `smcp`/`latn` resolution"
            );
        })
        .unwrap();
    }

    // ----- Round 183: caller-driven Type-3 alternate-index selection ----

    /// Round 183 surface with an empty `feature_alternates` list must
    /// return the pure-cmap output — no features means no features,
    /// regardless of which entry point the caller picks.
    #[test]
    fn round183_empty_alternates_is_cmap_identity() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "abc", &[]);
            let round183 = shape_text_with_alternates_with_font(font, "abc", &[]);
            assert_eq!(cmap_only, round183);
            let round183_script =
                shape_text_with_script_and_alternates_with_font(font, "abc", *b"latn", &[]);
            assert_eq!(cmap_only, round183_script);
        })
        .unwrap();
    }

    /// Round 183 with `alternate_index = 0` must agree with the
    /// round-156 default surface — the new entry points are a
    /// strict superset of the round-156 contract, not a re-derived
    /// implementation. We probe on `aalt` because the round-156
    /// suite already pins its Type-3 dispatch on Inter.
    #[test]
    fn round183_index_zero_matches_round156_default() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let round156 = shape_text_with_font(font, "abcdefg", &[*b"aalt"]);
            let round183 = shape_text_with_alternates_with_font(font, "abcdefg", &[(*b"aalt", 0)]);
            assert_eq!(
                round156, round183,
                "round-183 with index 0 must reproduce the round-156 default"
            );
        })
        .unwrap();
    }

    /// Round 183 with an out-of-range `alternate_index` must fall
    /// back to cmap-identity per slot — the `oxideav-ttf` accessor
    /// returns `None` and we leave the slot unchanged. We use a
    /// huge index (65535) so the test holds regardless of how many
    /// alternates the fixture ships per glyph.
    #[test]
    fn round183_out_of_range_index_is_cmap_identity() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "abcdefg", &[]);
            let out_of_range =
                shape_text_with_alternates_with_font(font, "abcdefg", &[(*b"aalt", u16::MAX)]);
            assert_eq!(
                cmap_only, out_of_range,
                "an out-of-range alternate index must fall back to cmap-identity per slot"
            );
        })
        .unwrap();
    }

    /// Round 183 explicit-script entry point with an unknown
    /// `script_tag` must return cmap-identity — mirrors the
    /// round-175 unknown-script contract.
    #[test]
    fn round183_explicit_unknown_script_is_cmap_identity() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let cmap_only = shape_text_with_font(font, "abc", &[]);
            let unknown = shape_text_with_script_and_alternates_with_font(
                font,
                "abc",
                *b"zzzz",
                &[(*b"aalt", 0)],
            );
            assert_eq!(cmap_only, unknown);
        })
        .unwrap();
    }

    /// Round 183 with index 0 on the explicit-script entry point
    /// must agree with the round-175 single-script default surface.
    #[test]
    fn round183_explicit_index_zero_matches_round175_default() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let round175 = shape_text_with_script_with_font(font, "abcdefg", *b"latn", &[*b"aalt"]);
            let round183 = shape_text_with_script_and_alternates_with_font(
                font,
                "abcdefg",
                *b"latn",
                &[(*b"aalt", 0)],
            );
            assert_eq!(round175, round183);
        })
        .unwrap();
    }

    /// Round 183 with non-Type-3 features must dispatch their
    /// existing walker semantics — the alternate index is silently
    /// ignored. `liga` on DejaVu is a pure Type-4 (Ligature)
    /// lookup; requesting `(*b"liga", 5)` must still collapse "fi"
    /// the same way `shape_text(text, &[*b"liga"])` does.
    #[test]
    fn round183_alternate_index_ignored_for_non_type_3_features() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            let round128 = shape_text_with_font(font, "fi", &[*b"liga"]);
            let round183_with_bogus_index =
                shape_text_with_alternates_with_font(font, "fi", &[(*b"liga", 5)]);
            assert_eq!(
                round128.len(),
                1,
                "DejaVu's `liga` Type-4 lookup collapses 'fi' to one glyph"
            );
            assert_eq!(
                round128, round183_with_bogus_index,
                "non-Type-3 features must ignore the alternate index"
            );
        })
        .unwrap();
    }

    /// Round 183 length-preservation contract for Type-3 lookups —
    /// the run length is invariant regardless of which alternate
    /// index the caller requests (matches OpenType §6.2.3, mirrors
    /// the round-156 contract).
    #[test]
    fn round183_alternate_index_preserves_run_length() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            for sample in ["a", "ab", "abcdefg", "Hello, world!"] {
                let cmap_only = shape_text_with_font(font, sample, &[]);
                for idx in [0u16, 1, 2, 7, u16::MAX] {
                    let out =
                        shape_text_with_alternates_with_font(font, sample, &[(*b"aalt", idx)]);
                    assert_eq!(
                        cmap_only.len(),
                        out.len(),
                        "Type-3 length-preservation on {sample:?} for alt-index {idx} failed"
                    );
                }
            }
        })
        .unwrap();
    }

    // ---- Round 362: positioned caller-feature entry points ----

    /// The positioned path's glyph IDs must equal the GID-only path's
    /// output: positioning never changes which glyph occupies each
    /// slot, only its advance / offset. We compare against the
    /// `shape_text_with_font` reference for `smcp` on Inter.
    #[test]
    fn position_smcp_gids_match_substitution_path() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let gids = shape_text_with_font(font, "abc", &[*b"smcp"]);
            let placed = position_text_with_features_with_font(font, "abc", 32.0, &[*b"smcp"], 0);
            let placed_gids: Vec<u16> = placed.iter().map(|g| g.glyph_id).collect();
            assert_eq!(
                gids, placed_gids,
                "positioned path must carry the same small-cap GIDs"
            );
            // Every visible glyph gets a positive advance from the
            // font's hmtx — small caps are not zero-width.
            assert!(
                placed.iter().all(|g| g.x_advance > 0.0),
                "small-cap glyphs must have positive advances"
            );
        })
        .unwrap();
    }

    /// Empty feature list positions the pure-cmap run. The glyph IDs
    /// must equal the cmap output and the advances must be the font's
    /// hmtx advances (in pixels).
    #[test]
    fn position_empty_features_is_cmap_positioned() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            let placed = position_text_with_features_with_font(font, "abc", 24.0, &[], 0);
            let cmap: Vec<u16> = "abc"
                .chars()
                .map(|c| font.glyph_index(c).unwrap_or(0))
                .collect();
            let placed_gids: Vec<u16> = placed.iter().map(|g| g.glyph_id).collect();
            assert_eq!(placed_gids, cmap);
            assert_eq!(placed.len(), 3);
            // Non-zero advances for the three letters.
            assert!(placed.iter().all(|g| g.x_advance > 0.0));
        })
        .unwrap();
    }

    /// A `liga`-collapsed run is positioned as one glyph, and its
    /// advance comes from the ligature glyph's own hmtx — not the sum
    /// of the component advances. DejaVu's "fi" → fi-ligature.
    #[test]
    fn position_liga_collapses_and_advances_once() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            let placed = position_text_with_features_with_font(font, "fi", 40.0, &[*b"liga"], 0);
            assert_eq!(
                placed.len(),
                1,
                "the positioned `liga` run is a single ligature glyph"
            );
            assert!(placed[0].x_advance > 0.0);
            // The ligature's advance equals the font's hmtx advance for
            // that gid, scaled — verify against the direct metric.
            let lig_gid = placed[0].glyph_id;
            let scale = 40.0 / font.units_per_em().max(1) as f32;
            let want = font.glyph_advance(lig_gid) as f32 * scale;
            assert!(
                (placed[0].x_advance - want).abs() < 1e-3,
                "ligature advance {} must equal scaled hmtx {want}",
                placed[0].x_advance
            );
        })
        .unwrap();
    }

    /// The explicit-script-tag positioned entry point resolves the
    /// feature against the given script and produces the same GIDs as
    /// the GID-only script-explicit path.
    #[test]
    fn position_script_explicit_matches_substitution() {
        let bytes = INTER_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("Inter parses");
        face.with_font(|font| {
            let gids = shape_text_with_script_with_font(font, "abc", *b"latn", &[*b"smcp"]);
            let placed = position_text_with_script_and_features_with_font(
                font,
                "abc",
                18.0,
                *b"latn",
                &[*b"smcp"],
                0,
            );
            let placed_gids: Vec<u16> = placed.iter().map(|g| g.glyph_id).collect();
            assert_eq!(gids, placed_gids);
        })
        .unwrap();
    }

    /// `face_idx` is propagated onto every positioned glyph.
    #[test]
    fn position_propagates_face_idx() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            let placed = position_text_with_features_with_font(font, "abc", 16.0, &[], 3);
            assert!(placed.iter().all(|g| g.face_idx == 3));
        })
        .unwrap();
    }

    /// `size_px <= 0` and empty text both yield an empty positioned
    /// run.
    #[test]
    fn position_degenerate_inputs_are_empty() {
        let bytes = DEJAVU_BYTES.to_vec();
        let face = crate::Face::from_ttf_bytes(bytes).expect("DejaVu parses");
        face.with_font(|font| {
            assert!(position_text_with_features_with_font(font, "", 16.0, &[], 0).is_empty());
            assert!(position_text_with_features_with_font(font, "abc", 0.0, &[], 0).is_empty());
            assert!(position_text_with_features_with_font(font, "abc", -4.0, &[], 0).is_empty());
            assert!(
                position_text_with_alternates_with_font(font, "abc", 16.0, &[(*b"aalt", 0)], 0)
                    .len()
                    <= 3
            );
        })
        .unwrap();
    }
}
