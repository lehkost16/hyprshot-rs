use crate::{
    Bounds, DevicePixels, Font, FontFeatures, FontId, FontMetrics, FontRun, FontStyle, FontWeight,
    GlyphId, LineLayout, Pixels, PlatformTextSystem, Point, RenderGlyphParams, SUBPIXEL_VARIANTS_X,
    SUBPIXEL_VARIANTS_Y, ShapedGlyph, ShapedRun, SharedString, Size, point, size,
};
use anyhow::{Context as _, Ok, Result};
use collections::HashMap;
use cosmic_text::{
    Attrs, AttrsList, CacheKey, Fallback, Family, Font as CosmicTextFont,
    FontFeatures as CosmicFontFeatures, FontSystem, PlatformFallback, ShapeBuffer, ShapeLine,
    SwashCache, fontdb,
};

use itertools::Itertools;
use parking_lot::RwLock;
use pathfinder_geometry::{
    rect::{RectF, RectI},
    vector::{Vector2F, Vector2I},
};
use smallvec::SmallVec;
use std::{
    borrow::Cow,
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use unicode_script::Script;

struct SystemFontconfig {
    primary: Option<&'static str>,
    mono_primary: Option<&'static str>,
    serif_primary: Option<&'static str>,
    common: &'static [&'static str],
    han: &'static [&'static str],
    font_files: Vec<PathBuf>,
}

#[derive(Clone, Copy)]
struct SystemFontconfigFallback(&'static SystemFontconfig);

impl Fallback for SystemFontconfigFallback {
    fn common_fallback(&self) -> &[&'static str] {
        self.0.common
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        PlatformFallback.forbidden_fallback()
    }

    fn script_fallback(&self, script: Script, locale: &str) -> &[&'static str] {
        match script {
            Script::Han | Script::Bopomofo => self.0.han,
            _ => PlatformFallback.script_fallback(script, locale),
        }
    }
}

fn query_fc_entries(pattern: &str, max: usize) -> Vec<(String, PathBuf)> {
    let std::result::Result::Ok(output) = std::process::Command::new("fc-match")
        .args(["-s", "--format=%{family[0]}\t%{file}\n", pattern])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let std::result::Result::Ok(stdout) = String::from_utf8(output.stdout) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for line in stdout.lines() {
        let Some((family_raw, file_raw)) = line.split_once('\t') else {
            continue;
        };
        let family = family_raw.trim();
        let file = file_raw.trim();
        if family.is_empty() || file.is_empty() {
            continue;
        }
        let path = PathBuf::from(file);
        if !entries
            .iter()
            .any(|(f, p): &(String, PathBuf)| f == family && p == &path)
        {
            entries.push((family.to_string(), path));
            if entries.len() >= max {
                break;
            }
        }
    }
    entries
}

fn collect_unique_families_and_paths(
    entries: Vec<(String, PathBuf)>,
    font_files: &mut Vec<PathBuf>,
) -> Vec<String> {
    let mut families = Vec::new();
    for (family, path) in entries {
        if !families.contains(&family) {
            families.push(family);
        }
        if !font_files.contains(&path) {
            font_files.push(path);
        }
    }
    families
}

fn leak_family_list(mut dynamic: Vec<String>, tail: &[&'static str]) -> &'static [&'static str] {
    let mut out: Vec<&'static str> = Vec::with_capacity(dynamic.len() + tail.len());
    for name in dynamic.drain(..) {
        out.push(Box::leak(name.into_boxed_str()));
    }
    for &fallback in tail {
        if !out.contains(&fallback) {
            out.push(fallback);
        }
    }
    Box::leak(out.into_boxed_slice())
}

fn han_lang_for_locale(locale: &str) -> &'static str {
    let lower = locale.to_ascii_lowercase();
    if lower.starts_with("ja") {
        "ja"
    } else if lower.starts_with("ko") {
        "ko"
    } else if lower.starts_with("zh-tw") || lower.starts_with("zh_tw") {
        "zh-tw"
    } else if lower.starts_with("zh-hk") || lower.starts_with("zh_hk") {
        "zh-hk"
    } else {
        "zh-cn"
    }
}

fn system_fontconfig(locale: &str) -> &'static SystemFontconfig {
    static SYSTEM_FC: OnceLock<SystemFontconfig> = OnceLock::new();
    SYSTEM_FC.get_or_init(|| {
        let mut font_files = Vec::new();
        let sans = collect_unique_families_and_paths(
            query_fc_entries("sans-serif", 8),
            &mut font_files,
        );
        let common = leak_family_list(sans, PlatformFallback.common_fallback());
        let primary = common.first().copied();

        for pattern in [
            "sans-serif:weight=medium",
            "sans-serif:weight=semibold",
            "sans-serif:weight=bold",
        ] {
            let _ = collect_unique_families_and_paths(
                query_fc_entries(pattern, 2),
                &mut font_files,
            );
        }
        let mono_families = collect_unique_families_and_paths(
            query_fc_entries("monospace", 4),
            &mut font_files,
        );
        let mono_primary = mono_families
            .into_iter()
            .next()
            .map(|name| &*Box::leak(name.into_boxed_str()));
        let serif_families =
            collect_unique_families_and_paths(query_fc_entries("serif", 2), &mut font_files);
        let serif_primary = serif_families
            .into_iter()
            .next()
            .map(|name| &*Box::leak(name.into_boxed_str()));

        let han_lang = han_lang_for_locale(locale);
        let han_query = format!("sans-serif:lang={han_lang}");
        let han_dynamic = collect_unique_families_and_paths(
            query_fc_entries(&han_query, 6),
            &mut font_files,
        );
        let han = leak_family_list(
            han_dynamic,
            PlatformFallback.script_fallback(Script::Han, locale),
        );
        for weight in ["medium", "semibold", "bold"] {
            let han_weight_query = format!("sans-serif:lang={han_lang}:weight={weight}");
            let _ = collect_unique_families_and_paths(
                query_fc_entries(&han_weight_query, 2),
                &mut font_files,
            );
        }
        let _ = collect_unique_families_and_paths(
            query_fc_entries("emoji", 2),
            &mut font_files,
        );

        SystemFontconfig {
            primary,
            mono_primary,
            serif_primary,
            common,
            han,
            font_files,
        }
    })
}

pub(crate) struct CosmicTextSystem(RwLock<CosmicTextSystemState>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FontKey {
    family: SharedString,
    features: FontFeatures,
}

impl FontKey {
    fn new(family: SharedString, features: FontFeatures) -> Self {
        Self { family, features }
    }
}

struct CosmicTextSystemState {
    swash_cache: SwashCache,
    font_system: FontSystem,
    scratch: ShapeBuffer,
    /// Contains all already loaded fonts, including all faces. Indexed by `FontId`.
    loaded_fonts: Vec<LoadedFont>,
    /// Caches the `FontId`s associated with a specific family to avoid iterating the font database
    /// for every font face in a family.
    font_ids_by_family_cache: HashMap<FontKey, SmallVec<[FontId; 4]>>,
    /// Maps `(is_han, weight, style_tag, ch)` to the highest-priority fontconfig fallback face.
    fallback_face_cache: HashMap<(bool, u16, u8, char), Option<fontdb::ID>>,
    full_system_fonts_loaded: bool,
}

struct LoadedFont {
    font: Arc<CosmicTextFont>,
    features: CosmicFontFeatures,
    is_known_emoji_font: bool,
}

impl CosmicTextSystem {
    pub(crate) fn new() -> Self {
        let mut db = fontdb::Database::new();
        let locale = std::env::var("LC_ALL")
            .or_else(|_| std::env::var("LC_MESSAGES"))
            .or_else(|_| std::env::var("LANG"))
            .unwrap_or_else(|_| "en-US".to_string());
        let fc = system_fontconfig(&locale);
        for path in &fc.font_files {
            let _ = db.load_font_file(path);
        }
        let full_system_fonts_loaded = db.is_empty();
        if full_system_fonts_loaded {
            db.load_system_fonts();
        }
        if let Some(mono) = fc.mono_primary {
            db.set_monospace_family(mono);
        }
        if let Some(primary) = fc.primary {
            db.set_sans_serif_family(primary);
        }
        if let Some(serif) = fc.serif_primary {
            db.set_serif_family(serif);
        }
        let font_system = FontSystem::new_with_locale_and_db_and_fallback(
            locale,
            db,
            SystemFontconfigFallback(fc),
        );

        Self(RwLock::new(CosmicTextSystemState {
            font_system,
            swash_cache: SwashCache::new(),
            scratch: ShapeBuffer::default(),
            loaded_fonts: Vec::new(),
            font_ids_by_family_cache: HashMap::default(),
            fallback_face_cache: HashMap::default(),
            full_system_fonts_loaded,
        }))
    }
}

impl Default for CosmicTextSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformTextSystem for CosmicTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.0.write().add_fonts(fonts)
    }

    fn all_font_names(&self) -> Vec<String> {
        let mut result = self
            .0
            .read()
            .font_system
            .db()
            .faces()
            .filter_map(|face| face.families.first().map(|family| family.0.clone()))
            .collect_vec();
        result.sort();
        result.dedup();
        result
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        // todo(linux): Do we need to use CosmicText's Font APIs? Can we consolidate this to use font_kit?
        let mut state = self.0.write();
        let key = FontKey::new(font.family.clone(), font.features.clone());
        let candidates = if let Some(font_ids) = state.font_ids_by_family_cache.get(&key) {
            font_ids.as_slice()
        } else {
            let font_ids = state.load_family(&font.family, &font.features)?;
            state.font_ids_by_family_cache.insert(key.clone(), font_ids);
            state.font_ids_by_family_cache[&key].as_ref()
        };

        // todo(linux) ideally we would make fontdb's `find_best_match` pub instead of using font-kit here
        let candidate_properties = candidates
            .iter()
            .map(|font_id| {
                let database_id = state.loaded_font(*font_id).font.id();
                let face_info = state.font_system.db().face(database_id).expect("");
                face_info_into_properties(face_info)
            })
            .collect::<SmallVec<[_; 4]>>();

        let ix =
            font_kit::matching::find_best_match(&candidate_properties, &font_into_properties(font))
                .context("requested font family contains no font matching the other parameters")?;

        Ok(candidates[ix])
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        let metrics = self
            .0
            .read()
            .loaded_font(font_id)
            .font
            .as_swash()
            .metrics(&[]);

        FontMetrics {
            units_per_em: metrics.units_per_em as u32,
            ascent: metrics.ascent,
            descent: -metrics.descent, // todo(linux) confirm this is correct
            line_gap: metrics.leading,
            underline_position: metrics.underline_offset,
            underline_thickness: metrics.stroke_size,
            cap_height: metrics.cap_height,
            x_height: metrics.x_height,
            // todo(linux): Compute this correctly
            bounding_box: Bounds {
                origin: point(0.0, 0.0),
                size: size(metrics.max_width, metrics.ascent + metrics.descent),
            },
        }
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        let lock = self.0.read();
        let glyph_metrics = lock.loaded_font(font_id).font.as_swash().glyph_metrics(&[]);
        let glyph_id = glyph_id.0 as u16;
        // todo(linux): Compute this correctly
        // see https://github.com/servo/font-kit/blob/master/src/loaders/freetype.rs#L614-L620
        Ok(Bounds {
            origin: point(0.0, 0.0),
            size: size(
                glyph_metrics.advance_width(glyph_id),
                glyph_metrics.advance_height(glyph_id),
            ),
        })
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.0.read().advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.0.read().glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.0.write().raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.0.write().rasterize_glyph(params, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.0.write().layout_line(text, font_size, runs)
    }
}

impl CosmicTextSystemState {
    fn loaded_font(&self, font_id: FontId) -> &LoadedFont {
        &self.loaded_fonts[font_id.0]
    }

    #[profiling::function]
    fn add_fonts(&mut self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        let db = self.font_system.db_mut();
        for bytes in fonts {
            match bytes {
                Cow::Borrowed(embedded_font) => {
                    db.load_font_data(embedded_font.to_vec());
                }
                Cow::Owned(bytes) => {
                    db.load_font_data(bytes);
                }
            }
        }
        Ok(())
    }

    #[profiling::function]
    fn load_family(
        &mut self,
        name: &str,
        features: &FontFeatures,
    ) -> Result<SmallVec<[FontId; 4]>> {
        // Resolve Linux system UI font via Fontconfig instead of hardcoding a family name.
        let system_font = system_fontconfig(self.font_system.locale())
            .primary
            .map(str::to_string)
            .or_else(|| {
                self.font_system
                    .db()
                    .faces()
                    .next()
                    .and_then(|f| f.families.first().map(|(fam, _)| fam.clone()))
            })
            .unwrap_or_else(|| "sans-serif".to_string());
        let name = crate::text_system::font_name_with_fallbacks(name, &system_font);

        let mut families = self
            .font_system
            .db()
            .faces()
            .filter(|face| face.families.iter().any(|family| *name == family.0))
            .map(|face| (face.id, face.post_script_name.clone()))
            .collect::<SmallVec<[_; 4]>>();

        if families.is_empty() && !self.full_system_fonts_loaded {
            self.font_system.db_mut().load_system_fonts();
            self.full_system_fonts_loaded = true;
            families = self
                .font_system
                .db()
                .faces()
                .filter(|face| face.families.iter().any(|family| *name == family.0))
                .map(|face| (face.id, face.post_script_name.clone()))
                .collect::<SmallVec<[_; 4]>>();
        }

        let mut loaded_font_ids = SmallVec::new();
        for (font_id, postscript_name) in families {
            let font = self
                .font_system
                .get_font(font_id)
                .context("Could not load font")?;

            // HACK: To let the storybook run and render Windows caption icons. We should actually do better font fallback.
            let allowed_bad_font_names = [
                "SegoeFluentIcons", // NOTE: Segoe fluent icons postscript name is inconsistent
                "Segoe Fluent Icons",
            ];

            if font.as_swash().charmap().map('m') == 0
                && !allowed_bad_font_names.contains(&postscript_name.as_str())
            {
                self.font_system.db_mut().remove_face(font.id());
                continue;
            };

            let font_id = FontId(self.loaded_fonts.len());
            loaded_font_ids.push(font_id);
            self.loaded_fonts.push(LoadedFont {
                font,
                features: features.try_into()?,
                is_known_emoji_font: check_is_known_emoji_font(&postscript_name),
            });
        }

        Ok(loaded_font_ids)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        let glyph_metrics = self.loaded_font(font_id).font.as_swash().glyph_metrics(&[]);
        Ok(Size {
            width: glyph_metrics.advance_width(glyph_id.0 as u16),
            height: glyph_metrics.advance_height(glyph_id.0 as u16),
        })
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        let glyph_id = self.loaded_font(font_id).font.as_swash().charmap().map(ch);
        if glyph_id == 0 {
            None
        } else {
            Some(GlyphId(glyph_id.into()))
        }
    }

    fn raster_bounds(&mut self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let font = &self.loaded_fonts[params.font_id.0].font;
        let subpixel_shift = point(
            params.subpixel_variant.x as f32 / SUBPIXEL_VARIANTS_X as f32 / params.scale_factor,
            params.subpixel_variant.y as f32 / SUBPIXEL_VARIANTS_Y as f32 / params.scale_factor,
        );
        let image = self
            .swash_cache
            .get_image(
                &mut self.font_system,
                CacheKey::new(
                    font.id(),
                    params.glyph_id.0 as u16,
                    (params.font_size * params.scale_factor).into(),
                    (subpixel_shift.x, subpixel_shift.y.trunc()),
                    cosmic_text::CacheKeyFlags::empty(),
                )
                .0,
            )
            .clone()
            .with_context(|| format!("no image for {params:?} in font {font:?}"))?;
        Ok(Bounds {
            origin: point(image.placement.left.into(), (-image.placement.top).into()),
            size: size(image.placement.width.into(), image.placement.height.into()),
        })
    }

    #[profiling::function]
    fn rasterize_glyph(
        &mut self,
        params: &RenderGlyphParams,
        glyph_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        if glyph_bounds.size.width.0 == 0 || glyph_bounds.size.height.0 == 0 {
            anyhow::bail!("glyph bounds are empty");
        } else {
            let bitmap_size = glyph_bounds.size;
            let font = &self.loaded_fonts[params.font_id.0].font;
            let subpixel_shift = point(
                params.subpixel_variant.x as f32 / SUBPIXEL_VARIANTS_X as f32 / params.scale_factor,
                params.subpixel_variant.y as f32 / SUBPIXEL_VARIANTS_Y as f32 / params.scale_factor,
            );
            let mut image = self
                .swash_cache
                .get_image(
                    &mut self.font_system,
                    CacheKey::new(
                        font.id(),
                        params.glyph_id.0 as u16,
                        (params.font_size * params.scale_factor).into(),
                        (subpixel_shift.x, subpixel_shift.y.trunc()),
                        cosmic_text::CacheKeyFlags::empty(),
                    )
                    .0,
                )
                .clone()
                .with_context(|| format!("no image for {params:?} in font {font:?}"))?;

            if params.is_emoji {
                // Convert from RGBA to BGRA.
                for pixel in image.data.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
            }

            Ok((bitmap_size, image.data))
        }
    }

    /// This is used when cosmic_text has chosen a fallback font instead of using the requested
    /// font, typically to handle some unicode characters. When this happens, `loaded_fonts` may not
    /// yet have an entry for this fallback font, and so one is added.
    ///
    /// Note that callers shouldn't use this `FontId` somewhere that will retrieve the corresponding
    /// `LoadedFont.features`, as it will have an arbitrarily chosen or empty value. The only
    /// current use of this field is for the *input* of `layout_line`, and so it's fine to use
    /// `font_id_for_cosmic_id` when computing the *output* of `layout_line`.
    fn font_id_for_cosmic_id(&mut self, id: cosmic_text::fontdb::ID) -> FontId {
        if let Some(ix) = self
            .loaded_fonts
            .iter()
            .position(|loaded_font| loaded_font.font.id() == id)
        {
            FontId(ix)
        } else {
            let font = self.font_system.get_font(id).unwrap();
            let face = self.font_system.db().face(id).unwrap();

            let font_id = FontId(self.loaded_fonts.len());
            self.loaded_fonts.push(LoadedFont {
                font,
                features: CosmicFontFeatures::new(),
                is_known_emoji_font: check_is_known_emoji_font(&face.post_script_name),
            });

            font_id
        }
    }

    fn resolve_fallback_face(
        &mut self,
        is_han: bool,
        ch: char,
        req_weight: cosmic_text::Weight,
        req_style: cosmic_text::Style,
    ) -> Option<fontdb::ID> {
        let style_tag = match req_style {
            cosmic_text::Style::Normal => 0,
            cosmic_text::Style::Italic => 1,
            cosmic_text::Style::Oblique => 2,
        };
        let key = (is_han, req_weight.0, style_tag, ch);
        if let Some(&cached) = self.fallback_face_cache.get(&key) {
            return cached;
        }
        let fc = system_fontconfig(self.font_system.locale());
        let families = if is_han { fc.han } else { fc.common };
        let mut resolved = None;
        for &family in families {
            let candidates: SmallVec<[(fontdb::ID, u8, u16); 4]> = self
                .font_system
                .db()
                .faces()
                .filter(|face| face.families.iter().any(|(f, _)| f == family))
                .map(|face| {
                    let style_rank = if face.style == req_style {
                        0
                    } else if matches!(
                        (face.style, req_style),
                        (cosmic_text::Style::Italic, cosmic_text::Style::Oblique)
                            | (cosmic_text::Style::Oblique, cosmic_text::Style::Italic)
                    ) {
                        1
                    } else {
                        2
                    };
                    (face.id, style_rank, face.weight.0.abs_diff(req_weight.0))
                })
                .sorted_by_key(|&(_, style_rank, weight_diff)| (style_rank, weight_diff))
                .collect();
            for (id, _, _) in candidates {
                if let Some(font) = self.font_system.get_font(id)
                    && font.as_swash().charmap().map(ch) != 0
                {
                    resolved = Some(id);
                    break;
                }
            }
            if resolved.is_some() {
                break;
            }
        }
        self.fallback_face_cache.insert(key, resolved);
        resolved
    }

    #[profiling::function]
    fn layout_line(&mut self, text: &str, font_size: Pixels, font_runs: &[FontRun]) -> LineLayout {
        struct ResolvedSpan {
            range: std::ops::Range<usize>,
            metadata: usize,
            family: String,
            stretch: cosmic_text::Stretch,
            style: cosmic_text::Style,
            weight: cosmic_text::Weight,
            features: CosmicFontFeatures,
        }

        let mut spans: SmallVec<[ResolvedSpan; 4]> = SmallVec::new();
        let mut offs = 0;
        for run in font_runs {
            let end = (offs + run.len).min(text.len());
            let Some(slice) = text.get(offs..end) else {
                offs = end;
                continue;
            };
            let loaded_font = self.loaded_font(run.font_id);
            let base_font = loaded_font.font.clone();
            let base_features = loaded_font.features.clone();
            let base_id = base_font.id();
            let (base_weight, base_style) = {
                let face = self.font_system.db().face(base_id).unwrap();
                (face.weight, face.style)
            };

            // Pre-resolve missing glyphs in Fontconfig family order so cosmic-text's strict
            // weight_diff==0 filter cannot jump to a lower-priority family on Medium/SemiBold/Bold.
            let mut seg_start = offs;
            let mut seg_face = base_id;
            for (rel_idx, ch) in slice.char_indices() {
                let abs_idx = offs + rel_idx;
                let target_face = if ch.is_ascii()
                    || ch.is_whitespace()
                    || base_font.as_swash().charmap().map(ch) != 0
                {
                    base_id
                } else {
                    let is_han = matches!(Script::from(ch), Script::Han | Script::Bopomofo);
                    self.resolve_fallback_face(is_han, ch, base_weight, base_style)
                        .unwrap_or(base_id)
                };
                if abs_idx > seg_start && target_face != seg_face {
                    let face = self.font_system.db().face(seg_face).unwrap();
                    spans.push(ResolvedSpan {
                        range: seg_start..abs_idx,
                        metadata: run.font_id.0,
                        family: face.families.first().unwrap().0.clone(),
                        stretch: face.stretch,
                        style: face.style,
                        weight: face.weight,
                        features: base_features.clone(),
                    });
                    seg_start = abs_idx;
                }
                seg_face = target_face;
            }
            if seg_start < end {
                let face = self.font_system.db().face(seg_face).unwrap();
                spans.push(ResolvedSpan {
                    range: seg_start..end,
                    metadata: run.font_id.0,
                    family: face.families.first().unwrap().0.clone(),
                    stretch: face.stretch,
                    style: face.style,
                    weight: face.weight,
                    features: base_features,
                });
            }
            offs = end;
        }

        let mut attrs_list = AttrsList::new(&Attrs::new());
        for span in &spans {
            attrs_list.add_span(
                span.range.clone(),
                &Attrs::new()
                    .metadata(span.metadata)
                    .family(Family::Name(&span.family))
                    .stretch(span.stretch)
                    .style(span.style)
                    .weight(span.weight)
                    .font_features(span.features.clone()),
            );
        }

        let line = ShapeLine::new(
            &mut self.font_system,
            text,
            &attrs_list,
            cosmic_text::Shaping::Advanced,
            4,
        );
        let mut layout_lines = Vec::with_capacity(1);
        line.layout_to_buffer(
            &mut self.scratch,
            font_size.0,
            None, // We do our own wrapping
            cosmic_text::Wrap::None,
            None,
            &mut layout_lines,
            None,
        );
        let layout = layout_lines.first().unwrap();

        let mut runs: Vec<ShapedRun> = Vec::new();
        for glyph in &layout.glyphs {
            let mut font_id = FontId(glyph.metadata);
            let mut loaded_font = self.loaded_font(font_id);
            if loaded_font.font.id() != glyph.font_id {
                font_id = self.font_id_for_cosmic_id(glyph.font_id);
                loaded_font = self.loaded_font(font_id);
            }
            let is_emoji = loaded_font.is_known_emoji_font;

            // HACK: Prevent crash caused by variation selectors.
            if glyph.glyph_id == 3 && is_emoji {
                continue;
            }

            let shaped_glyph = ShapedGlyph {
                id: GlyphId(glyph.glyph_id as u32),
                position: point(glyph.x.into(), glyph.y.into()),
                index: glyph.start,
                is_emoji,
            };

            if let Some(last_run) = runs
                .last_mut()
                .filter(|last_run| last_run.font_id == font_id)
            {
                last_run.glyphs.push(shaped_glyph);
            } else {
                runs.push(ShapedRun {
                    font_id,
                    glyphs: vec![shaped_glyph],
                });
            }
        }

        LineLayout {
            font_size,
            width: layout.w.into(),
            ascent: layout.max_ascent.into(),
            descent: layout.max_descent.into(),
            runs,
            len: text.len(),
        }
    }
}

impl TryFrom<&FontFeatures> for CosmicFontFeatures {
    type Error = anyhow::Error;

    fn try_from(features: &FontFeatures) -> Result<Self> {
        let mut result = CosmicFontFeatures::new();
        for feature in features.0.iter() {
            let name_bytes: [u8; 4] = feature
                .0
                .as_bytes()
                .try_into()
                .context("Incorrect feature flag format")?;

            let tag = cosmic_text::FeatureTag::new(&name_bytes);

            result.set(tag, feature.1);
        }
        Ok(result)
    }
}

impl From<RectF> for Bounds<f32> {
    fn from(rect: RectF) -> Self {
        Bounds {
            origin: point(rect.origin_x(), rect.origin_y()),
            size: size(rect.width(), rect.height()),
        }
    }
}

impl From<RectI> for Bounds<DevicePixels> {
    fn from(rect: RectI) -> Self {
        Bounds {
            origin: point(DevicePixels(rect.origin_x()), DevicePixels(rect.origin_y())),
            size: size(DevicePixels(rect.width()), DevicePixels(rect.height())),
        }
    }
}

impl From<Vector2I> for Size<DevicePixels> {
    fn from(value: Vector2I) -> Self {
        size(value.x().into(), value.y().into())
    }
}

impl From<RectI> for Bounds<i32> {
    fn from(rect: RectI) -> Self {
        Bounds {
            origin: point(rect.origin_x(), rect.origin_y()),
            size: size(rect.width(), rect.height()),
        }
    }
}

impl From<Point<u32>> for Vector2I {
    fn from(size: Point<u32>) -> Self {
        Vector2I::new(size.x as i32, size.y as i32)
    }
}

impl From<Vector2F> for Size<f32> {
    fn from(vec: Vector2F) -> Self {
        size(vec.x(), vec.y())
    }
}

impl From<FontWeight> for cosmic_text::Weight {
    fn from(value: FontWeight) -> Self {
        cosmic_text::Weight(value.0 as u16)
    }
}

impl From<FontStyle> for cosmic_text::Style {
    fn from(style: FontStyle) -> Self {
        match style {
            FontStyle::Normal => cosmic_text::Style::Normal,
            FontStyle::Italic => cosmic_text::Style::Italic,
            FontStyle::Oblique => cosmic_text::Style::Oblique,
        }
    }
}

fn font_into_properties(font: &crate::Font) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match font.style {
            crate::FontStyle::Normal => font_kit::properties::Style::Normal,
            crate::FontStyle::Italic => font_kit::properties::Style::Italic,
            crate::FontStyle::Oblique => font_kit::properties::Style::Oblique,
        },
        weight: font_kit::properties::Weight(font.weight.0),
        stretch: Default::default(),
    }
}

fn face_info_into_properties(
    face_info: &cosmic_text::fontdb::FaceInfo,
) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match face_info.style {
            cosmic_text::Style::Normal => font_kit::properties::Style::Normal,
            cosmic_text::Style::Italic => font_kit::properties::Style::Italic,
            cosmic_text::Style::Oblique => font_kit::properties::Style::Oblique,
        },
        // both libs use the same values for weight
        weight: font_kit::properties::Weight(face_info.weight.0.into()),
        stretch: match face_info.stretch {
            cosmic_text::Stretch::Condensed => font_kit::properties::Stretch::CONDENSED,
            cosmic_text::Stretch::Expanded => font_kit::properties::Stretch::EXPANDED,
            cosmic_text::Stretch::ExtraCondensed => font_kit::properties::Stretch::EXTRA_CONDENSED,
            cosmic_text::Stretch::ExtraExpanded => font_kit::properties::Stretch::EXTRA_EXPANDED,
            cosmic_text::Stretch::Normal => font_kit::properties::Stretch::NORMAL,
            cosmic_text::Stretch::SemiCondensed => font_kit::properties::Stretch::SEMI_CONDENSED,
            cosmic_text::Stretch::SemiExpanded => font_kit::properties::Stretch::SEMI_EXPANDED,
            cosmic_text::Stretch::UltraCondensed => font_kit::properties::Stretch::ULTRA_CONDENSED,
            cosmic_text::Stretch::UltraExpanded => font_kit::properties::Stretch::ULTRA_EXPANDED,
        },
    }
}

fn check_is_known_emoji_font(postscript_name: &str) -> bool {
    // TODO: Include other common emoji fonts
    postscript_name == "NotoColorEmoji"
}
