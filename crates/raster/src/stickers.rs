//! Stickers (`apps/web/src/stickers/`): sticker ids are `provider:value`.
//! Two providers render offline:
//! - `shapes:<key>`: a built-in graphic (`providers/shapes.ts`), rendered
//!   with its default params like the web's graphic preview (512px PNG).
//! - `flags:<CODE>`: the country flag SVGs the web serves from
//!   `public/flags/`, embedded here and rendered with resvg.
//!
//! The `logos` provider (Iconify, fetched over the network) is not ported.

use editor::{ParamValue, ParamValues};
use tiny_skia::{Pixmap, Transform};

use crate::graphics::{self, DEFAULT_GRAPHIC_SOURCE_SIZE};

/// `stickers/intrinsic-size.ts`: used when a sticker's size can't be resolved.
pub const STICKER_INTRINSIC_SIZE_FALLBACK: f64 = 200.0;

pub const SHAPES_PROVIDER_ID: &str = "shapes";
pub const FLAGS_PROVIDER_ID: &str = "flags";

/// `stickers/categories.ts` (without "all"), in display order.
pub const STICKER_CATEGORIES: [(&str, &str); 2] =
    [(FLAGS_PROVIDER_ID, "Flags"), (SHAPES_PROVIDER_ID, "Shapes")];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickerInfo {
    pub id: String,
    pub name: String,
    pub category: String,
}

/// `parseStickerId`: splits `provider:value` (both trimmed, non-empty).
pub fn parse_sticker_id(sticker_id: &str) -> Option<(&str, &str)> {
    let sticker_id = sticker_id.trim();
    let (provider, value) = sticker_id.split_once(':')?;
    if provider.is_empty() || value.is_empty() {
        return None;
    }
    Some((provider.trim(), value.trim()))
}

pub fn build_sticker_id(provider_id: &str, provider_value: &str) -> String {
    format!("{provider_id}:{provider_value}")
}

/// Everything renderable offline: every country flag, then every shape.
pub fn catalog() -> Vec<StickerInfo> {
    let flags = countries().map(|country| StickerInfo {
        id: build_sticker_id(FLAGS_PROVIDER_ID, &country.code.to_uppercase()),
        name: country.name.to_string(),
        category: FLAGS_PROVIDER_ID.into(),
    });
    let shapes = graphics::definitions()
        .into_iter()
        .map(|definition| StickerInfo {
            id: build_sticker_id(SHAPES_PROVIDER_ID, definition.id),
            name: definition.name.to_string(),
            category: SHAPES_PROVIDER_ID.into(),
        });
    flags.chain(shapes).collect()
}

/// Renders a sticker so its longest side is `max_size` px. Also returns the
/// sticker's intrinsic size (what the web stores as `intrinsicWidth/Height`
/// and uses for the element's aspect ratio). `None` for unknown ids.
pub fn render_sticker(id: &str, max_size: u32) -> Option<(Pixmap, f64, f64)> {
    let (provider, value) = parse_sticker_id(id)?;
    let max_size = max_size.max(1);
    match provider {
        SHAPES_PROVIDER_ID => {
            // Unknown shape keys fall back to the rectangle, like `resolveUrl`.
            let (definition_id, params) =
                shape_preset(value).unwrap_or(("rectangle", ParamValues::new()));
            let pixmap = graphics::render_graphic(definition_id, &params, max_size)?;
            let size = DEFAULT_GRAPHIC_SOURCE_SIZE as f64;
            Some((pixmap, size, size))
        }
        FLAGS_PROVIDER_ID => {
            let svg = flag_svg(value)?;
            render_svg(svg, max_size)
        }
        _ => None,
    }
}

/// `getShapePreset`: a registered graphic id, or one of the legacy shape
/// keys from before shapes were graphics.
fn shape_preset(shape_key: &str) -> Option<(&'static str, ParamValues)> {
    if let Some(definition) = graphics::definition(shape_key) {
        return Some((definition.id, ParamValues::new()));
    }
    let sides = |count: f64| ParamValues::from([("sides".to_string(), ParamValue::Number(count))]);
    Some(match shape_key {
        "square" => ("rectangle", ParamValues::new()),
        "circle" => ("ellipse", ParamValues::new()),
        "triangle" => ("polygon", sides(3.0)),
        "hexagon" => ("polygon", sides(6.0)),
        "diamond" => ("polygon", sides(4.0)),
        _ => return None,
    })
}

fn render_svg(svg: &str, max_size: u32) -> Option<(Pixmap, f64, f64)> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let size = tree.size();
    let (intrinsic_width, intrinsic_height) = (size.width() as f64, size.height() as f64);
    if intrinsic_width <= 0.0 || intrinsic_height <= 0.0 {
        return None;
    }
    let scale = max_size as f64 / intrinsic_width.max(intrinsic_height);
    let width = (intrinsic_width * scale).round().max(1.0) as u32;
    let height = (intrinsic_height * scale).round().max(1.0) as u32;
    let mut pixmap = Pixmap::new(width, height)?;
    let transform =
        Transform::from_scale(width as f32 / size.width(), height as f32 / size.height());
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some((pixmap, intrinsic_width, intrinsic_height))
}

// ---------------------------------------------------------------------------
// Flags (`providers/flags.ts`, `providers/countries-data.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Country {
    pub code: &'static str,
    pub name: &'static str,
    pub region: &'static str,
}

const COUNTRIES_TSV: &str = include_str!("../assets/flags/countries.tsv");

/// The country dataset the flags provider lists, in the web's order.
pub fn countries() -> impl Iterator<Item = Country> {
    COUNTRIES_TSV
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some(Country {
                code: fields.next()?,
                name: fields.next()?,
                region: fields.next().unwrap_or(""),
            })
        })
}

fn flag_svg(code: &str) -> Option<&'static str> {
    let code = code.to_lowercase();
    FLAG_SVGS
        .binary_search_by(|(key, _)| key.cmp(&code.as_str()))
        .ok()
        .map(|index| FLAG_SVGS[index].1)
}

/// `public/flags/<code>.svg`, sorted by code.
static FLAG_SVGS: &[(&str, &str)] = &[
    ("ad", include_str!("../assets/flags/ad.svg")),
    ("ae", include_str!("../assets/flags/ae.svg")),
    ("af", include_str!("../assets/flags/af.svg")),
    ("ag", include_str!("../assets/flags/ag.svg")),
    ("ai", include_str!("../assets/flags/ai.svg")),
    ("al", include_str!("../assets/flags/al.svg")),
    ("am", include_str!("../assets/flags/am.svg")),
    ("ao", include_str!("../assets/flags/ao.svg")),
    ("aq", include_str!("../assets/flags/aq.svg")),
    ("ar", include_str!("../assets/flags/ar.svg")),
    ("arab", include_str!("../assets/flags/arab.svg")),
    ("as", include_str!("../assets/flags/as.svg")),
    ("asean", include_str!("../assets/flags/asean.svg")),
    ("at", include_str!("../assets/flags/at.svg")),
    ("au", include_str!("../assets/flags/au.svg")),
    ("aw", include_str!("../assets/flags/aw.svg")),
    ("ax", include_str!("../assets/flags/ax.svg")),
    ("az", include_str!("../assets/flags/az.svg")),
    ("ba", include_str!("../assets/flags/ba.svg")),
    ("bb", include_str!("../assets/flags/bb.svg")),
    ("bd", include_str!("../assets/flags/bd.svg")),
    ("be", include_str!("../assets/flags/be.svg")),
    ("bf", include_str!("../assets/flags/bf.svg")),
    ("bg", include_str!("../assets/flags/bg.svg")),
    ("bh", include_str!("../assets/flags/bh.svg")),
    ("bi", include_str!("../assets/flags/bi.svg")),
    ("bj", include_str!("../assets/flags/bj.svg")),
    ("bl", include_str!("../assets/flags/bl.svg")),
    ("bm", include_str!("../assets/flags/bm.svg")),
    ("bn", include_str!("../assets/flags/bn.svg")),
    ("bo", include_str!("../assets/flags/bo.svg")),
    ("bq", include_str!("../assets/flags/bq.svg")),
    ("br", include_str!("../assets/flags/br.svg")),
    ("bs", include_str!("../assets/flags/bs.svg")),
    ("bt", include_str!("../assets/flags/bt.svg")),
    ("bv", include_str!("../assets/flags/bv.svg")),
    ("bw", include_str!("../assets/flags/bw.svg")),
    ("by", include_str!("../assets/flags/by.svg")),
    ("bz", include_str!("../assets/flags/bz.svg")),
    ("ca", include_str!("../assets/flags/ca.svg")),
    ("cc", include_str!("../assets/flags/cc.svg")),
    ("cd", include_str!("../assets/flags/cd.svg")),
    ("cefta", include_str!("../assets/flags/cefta.svg")),
    ("cf", include_str!("../assets/flags/cf.svg")),
    ("cg", include_str!("../assets/flags/cg.svg")),
    ("ch", include_str!("../assets/flags/ch.svg")),
    ("ci", include_str!("../assets/flags/ci.svg")),
    ("ck", include_str!("../assets/flags/ck.svg")),
    ("cl", include_str!("../assets/flags/cl.svg")),
    ("cm", include_str!("../assets/flags/cm.svg")),
    ("cn", include_str!("../assets/flags/cn.svg")),
    ("co", include_str!("../assets/flags/co.svg")),
    ("cp", include_str!("../assets/flags/cp.svg")),
    ("cr", include_str!("../assets/flags/cr.svg")),
    ("cu", include_str!("../assets/flags/cu.svg")),
    ("cv", include_str!("../assets/flags/cv.svg")),
    ("cw", include_str!("../assets/flags/cw.svg")),
    ("cx", include_str!("../assets/flags/cx.svg")),
    ("cy", include_str!("../assets/flags/cy.svg")),
    ("cz", include_str!("../assets/flags/cz.svg")),
    ("de", include_str!("../assets/flags/de.svg")),
    ("dg", include_str!("../assets/flags/dg.svg")),
    ("dj", include_str!("../assets/flags/dj.svg")),
    ("dk", include_str!("../assets/flags/dk.svg")),
    ("dm", include_str!("../assets/flags/dm.svg")),
    ("do", include_str!("../assets/flags/do.svg")),
    ("dz", include_str!("../assets/flags/dz.svg")),
    ("eac", include_str!("../assets/flags/eac.svg")),
    ("ec", include_str!("../assets/flags/ec.svg")),
    ("ee", include_str!("../assets/flags/ee.svg")),
    ("eg", include_str!("../assets/flags/eg.svg")),
    ("eh", include_str!("../assets/flags/eh.svg")),
    ("er", include_str!("../assets/flags/er.svg")),
    ("es", include_str!("../assets/flags/es.svg")),
    ("es-ct", include_str!("../assets/flags/es-ct.svg")),
    ("es-ga", include_str!("../assets/flags/es-ga.svg")),
    ("es-pv", include_str!("../assets/flags/es-pv.svg")),
    ("et", include_str!("../assets/flags/et.svg")),
    ("eu", include_str!("../assets/flags/eu.svg")),
    ("fi", include_str!("../assets/flags/fi.svg")),
    ("fj", include_str!("../assets/flags/fj.svg")),
    ("fk", include_str!("../assets/flags/fk.svg")),
    ("fm", include_str!("../assets/flags/fm.svg")),
    ("fo", include_str!("../assets/flags/fo.svg")),
    ("fr", include_str!("../assets/flags/fr.svg")),
    ("ga", include_str!("../assets/flags/ga.svg")),
    ("gb", include_str!("../assets/flags/gb.svg")),
    ("gb-eng", include_str!("../assets/flags/gb-eng.svg")),
    ("gb-nir", include_str!("../assets/flags/gb-nir.svg")),
    ("gb-sct", include_str!("../assets/flags/gb-sct.svg")),
    ("gb-wls", include_str!("../assets/flags/gb-wls.svg")),
    ("gd", include_str!("../assets/flags/gd.svg")),
    ("ge", include_str!("../assets/flags/ge.svg")),
    ("gf", include_str!("../assets/flags/gf.svg")),
    ("gg", include_str!("../assets/flags/gg.svg")),
    ("gh", include_str!("../assets/flags/gh.svg")),
    ("gi", include_str!("../assets/flags/gi.svg")),
    ("gl", include_str!("../assets/flags/gl.svg")),
    ("gm", include_str!("../assets/flags/gm.svg")),
    ("gn", include_str!("../assets/flags/gn.svg")),
    ("gp", include_str!("../assets/flags/gp.svg")),
    ("gq", include_str!("../assets/flags/gq.svg")),
    ("gr", include_str!("../assets/flags/gr.svg")),
    ("gs", include_str!("../assets/flags/gs.svg")),
    ("gt", include_str!("../assets/flags/gt.svg")),
    ("gu", include_str!("../assets/flags/gu.svg")),
    ("gw", include_str!("../assets/flags/gw.svg")),
    ("gy", include_str!("../assets/flags/gy.svg")),
    ("hk", include_str!("../assets/flags/hk.svg")),
    ("hm", include_str!("../assets/flags/hm.svg")),
    ("hn", include_str!("../assets/flags/hn.svg")),
    ("hr", include_str!("../assets/flags/hr.svg")),
    ("ht", include_str!("../assets/flags/ht.svg")),
    ("hu", include_str!("../assets/flags/hu.svg")),
    ("ic", include_str!("../assets/flags/ic.svg")),
    ("id", include_str!("../assets/flags/id.svg")),
    ("ie", include_str!("../assets/flags/ie.svg")),
    ("il", include_str!("../assets/flags/il.svg")),
    ("im", include_str!("../assets/flags/im.svg")),
    ("in", include_str!("../assets/flags/in.svg")),
    ("io", include_str!("../assets/flags/io.svg")),
    ("iq", include_str!("../assets/flags/iq.svg")),
    ("ir", include_str!("../assets/flags/ir.svg")),
    ("is", include_str!("../assets/flags/is.svg")),
    ("it", include_str!("../assets/flags/it.svg")),
    ("je", include_str!("../assets/flags/je.svg")),
    ("jm", include_str!("../assets/flags/jm.svg")),
    ("jo", include_str!("../assets/flags/jo.svg")),
    ("jp", include_str!("../assets/flags/jp.svg")),
    ("ke", include_str!("../assets/flags/ke.svg")),
    ("kg", include_str!("../assets/flags/kg.svg")),
    ("kh", include_str!("../assets/flags/kh.svg")),
    ("ki", include_str!("../assets/flags/ki.svg")),
    ("km", include_str!("../assets/flags/km.svg")),
    ("kn", include_str!("../assets/flags/kn.svg")),
    ("kp", include_str!("../assets/flags/kp.svg")),
    ("kr", include_str!("../assets/flags/kr.svg")),
    ("kw", include_str!("../assets/flags/kw.svg")),
    ("ky", include_str!("../assets/flags/ky.svg")),
    ("kz", include_str!("../assets/flags/kz.svg")),
    ("la", include_str!("../assets/flags/la.svg")),
    ("lb", include_str!("../assets/flags/lb.svg")),
    ("lc", include_str!("../assets/flags/lc.svg")),
    ("li", include_str!("../assets/flags/li.svg")),
    ("lk", include_str!("../assets/flags/lk.svg")),
    ("lr", include_str!("../assets/flags/lr.svg")),
    ("ls", include_str!("../assets/flags/ls.svg")),
    ("lt", include_str!("../assets/flags/lt.svg")),
    ("lu", include_str!("../assets/flags/lu.svg")),
    ("lv", include_str!("../assets/flags/lv.svg")),
    ("ly", include_str!("../assets/flags/ly.svg")),
    ("ma", include_str!("../assets/flags/ma.svg")),
    ("mc", include_str!("../assets/flags/mc.svg")),
    ("md", include_str!("../assets/flags/md.svg")),
    ("me", include_str!("../assets/flags/me.svg")),
    ("mf", include_str!("../assets/flags/mf.svg")),
    ("mg", include_str!("../assets/flags/mg.svg")),
    ("mh", include_str!("../assets/flags/mh.svg")),
    ("mk", include_str!("../assets/flags/mk.svg")),
    ("ml", include_str!("../assets/flags/ml.svg")),
    ("mm", include_str!("../assets/flags/mm.svg")),
    ("mn", include_str!("../assets/flags/mn.svg")),
    ("mo", include_str!("../assets/flags/mo.svg")),
    ("mp", include_str!("../assets/flags/mp.svg")),
    ("mq", include_str!("../assets/flags/mq.svg")),
    ("mr", include_str!("../assets/flags/mr.svg")),
    ("ms", include_str!("../assets/flags/ms.svg")),
    ("mt", include_str!("../assets/flags/mt.svg")),
    ("mu", include_str!("../assets/flags/mu.svg")),
    ("mv", include_str!("../assets/flags/mv.svg")),
    ("mw", include_str!("../assets/flags/mw.svg")),
    ("mx", include_str!("../assets/flags/mx.svg")),
    ("my", include_str!("../assets/flags/my.svg")),
    ("mz", include_str!("../assets/flags/mz.svg")),
    ("na", include_str!("../assets/flags/na.svg")),
    ("nc", include_str!("../assets/flags/nc.svg")),
    ("ne", include_str!("../assets/flags/ne.svg")),
    ("nf", include_str!("../assets/flags/nf.svg")),
    ("ng", include_str!("../assets/flags/ng.svg")),
    ("ni", include_str!("../assets/flags/ni.svg")),
    ("nl", include_str!("../assets/flags/nl.svg")),
    ("no", include_str!("../assets/flags/no.svg")),
    ("np", include_str!("../assets/flags/np.svg")),
    ("nr", include_str!("../assets/flags/nr.svg")),
    ("nu", include_str!("../assets/flags/nu.svg")),
    ("nz", include_str!("../assets/flags/nz.svg")),
    ("om", include_str!("../assets/flags/om.svg")),
    ("pa", include_str!("../assets/flags/pa.svg")),
    ("pc", include_str!("../assets/flags/pc.svg")),
    ("pe", include_str!("../assets/flags/pe.svg")),
    ("pf", include_str!("../assets/flags/pf.svg")),
    ("pg", include_str!("../assets/flags/pg.svg")),
    ("ph", include_str!("../assets/flags/ph.svg")),
    ("pk", include_str!("../assets/flags/pk.svg")),
    ("pl", include_str!("../assets/flags/pl.svg")),
    ("pm", include_str!("../assets/flags/pm.svg")),
    ("pn", include_str!("../assets/flags/pn.svg")),
    ("pr", include_str!("../assets/flags/pr.svg")),
    ("ps", include_str!("../assets/flags/ps.svg")),
    ("pt", include_str!("../assets/flags/pt.svg")),
    ("pw", include_str!("../assets/flags/pw.svg")),
    ("py", include_str!("../assets/flags/py.svg")),
    ("qa", include_str!("../assets/flags/qa.svg")),
    ("re", include_str!("../assets/flags/re.svg")),
    ("ro", include_str!("../assets/flags/ro.svg")),
    ("rs", include_str!("../assets/flags/rs.svg")),
    ("ru", include_str!("../assets/flags/ru.svg")),
    ("rw", include_str!("../assets/flags/rw.svg")),
    ("sa", include_str!("../assets/flags/sa.svg")),
    ("sb", include_str!("../assets/flags/sb.svg")),
    ("sc", include_str!("../assets/flags/sc.svg")),
    ("sd", include_str!("../assets/flags/sd.svg")),
    ("se", include_str!("../assets/flags/se.svg")),
    ("sg", include_str!("../assets/flags/sg.svg")),
    ("sh", include_str!("../assets/flags/sh.svg")),
    ("sh-ac", include_str!("../assets/flags/sh-ac.svg")),
    ("sh-hl", include_str!("../assets/flags/sh-hl.svg")),
    ("sh-ta", include_str!("../assets/flags/sh-ta.svg")),
    ("si", include_str!("../assets/flags/si.svg")),
    ("sj", include_str!("../assets/flags/sj.svg")),
    ("sk", include_str!("../assets/flags/sk.svg")),
    ("sl", include_str!("../assets/flags/sl.svg")),
    ("sm", include_str!("../assets/flags/sm.svg")),
    ("sn", include_str!("../assets/flags/sn.svg")),
    ("so", include_str!("../assets/flags/so.svg")),
    ("sr", include_str!("../assets/flags/sr.svg")),
    ("ss", include_str!("../assets/flags/ss.svg")),
    ("st", include_str!("../assets/flags/st.svg")),
    ("sv", include_str!("../assets/flags/sv.svg")),
    ("sx", include_str!("../assets/flags/sx.svg")),
    ("sy", include_str!("../assets/flags/sy.svg")),
    ("sz", include_str!("../assets/flags/sz.svg")),
    ("tc", include_str!("../assets/flags/tc.svg")),
    ("td", include_str!("../assets/flags/td.svg")),
    ("tf", include_str!("../assets/flags/tf.svg")),
    ("tg", include_str!("../assets/flags/tg.svg")),
    ("th", include_str!("../assets/flags/th.svg")),
    ("tj", include_str!("../assets/flags/tj.svg")),
    ("tk", include_str!("../assets/flags/tk.svg")),
    ("tl", include_str!("../assets/flags/tl.svg")),
    ("tm", include_str!("../assets/flags/tm.svg")),
    ("tn", include_str!("../assets/flags/tn.svg")),
    ("to", include_str!("../assets/flags/to.svg")),
    ("tr", include_str!("../assets/flags/tr.svg")),
    ("tt", include_str!("../assets/flags/tt.svg")),
    ("tv", include_str!("../assets/flags/tv.svg")),
    ("tw", include_str!("../assets/flags/tw.svg")),
    ("tz", include_str!("../assets/flags/tz.svg")),
    ("ua", include_str!("../assets/flags/ua.svg")),
    ("ug", include_str!("../assets/flags/ug.svg")),
    ("um", include_str!("../assets/flags/um.svg")),
    ("un", include_str!("../assets/flags/un.svg")),
    ("us", include_str!("../assets/flags/us.svg")),
    ("uy", include_str!("../assets/flags/uy.svg")),
    ("uz", include_str!("../assets/flags/uz.svg")),
    ("va", include_str!("../assets/flags/va.svg")),
    ("vc", include_str!("../assets/flags/vc.svg")),
    ("ve", include_str!("../assets/flags/ve.svg")),
    ("vg", include_str!("../assets/flags/vg.svg")),
    ("vi", include_str!("../assets/flags/vi.svg")),
    ("vn", include_str!("../assets/flags/vn.svg")),
    ("vu", include_str!("../assets/flags/vu.svg")),
    ("wf", include_str!("../assets/flags/wf.svg")),
    ("ws", include_str!("../assets/flags/ws.svg")),
    ("xk", include_str!("../assets/flags/xk.svg")),
    ("xx", include_str!("../assets/flags/xx.svg")),
    ("ye", include_str!("../assets/flags/ye.svg")),
    ("yt", include_str!("../assets/flags/yt.svg")),
    ("za", include_str!("../assets/flags/za.svg")),
    ("zm", include_str!("../assets/flags/zm.svg")),
    ("zw", include_str!("../assets/flags/zw.svg")),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(pixmap: &Pixmap, x: u32, y: u32) -> [u8; 4] {
        let pixel = pixmap.pixel(x, y).unwrap().demultiply();
        [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
    }

    #[test]
    fn parses_ids() {
        assert_eq!(parse_sticker_id(" flags:NL "), Some(("flags", "NL")));
        assert_eq!(parse_sticker_id("a:b:c"), Some(("a", "b:c")));
        assert_eq!(parse_sticker_id(":x"), None);
        assert_eq!(parse_sticker_id("x:"), None);
        assert_eq!(parse_sticker_id("nope"), None);
    }

    #[test]
    fn catalog_lists_flags_and_shapes() {
        let catalog = catalog();
        assert_eq!(
            catalog
                .iter()
                .filter(|item| item.category == "flags")
                .count(),
            254
        );
        assert!(
            catalog
                .iter()
                .any(|item| item.id == "flags:NL" && item.name == "Netherlands")
        );
        assert!(
            catalog
                .iter()
                .any(|item| item.id == "shapes:star" && item.name == "Star")
        );
        assert!(
            FLAG_SVGS.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "flag table is sorted"
        );
        for item in catalog.iter().filter(|item| item.category == "flags") {
            let (_, code) = parse_sticker_id(&item.id).unwrap();
            assert!(flag_svg(code).is_some(), "missing svg for {code}");
        }
    }

    #[test]
    fn renders_a_flag() {
        let (pixmap, width, height) = render_sticker("flags:NL", 120).unwrap();
        assert_eq!((width, height), (640.0, 480.0));
        assert_eq!((pixmap.width(), pixmap.height()), (120, 90));
        // Red, white and blue horizontal bands.
        assert_eq!(rgba(&pixmap, 60, 10), [174, 28, 40, 255]);
        assert_eq!(rgba(&pixmap, 60, 45), [255, 255, 255, 255]);
        assert_eq!(rgba(&pixmap, 60, 80), [33, 70, 139, 255]);
    }

    #[test]
    fn every_flag_parses() {
        for (code, svg) in FLAG_SVGS {
            assert!(
                render_svg(svg, 16).is_some(),
                "flag {code} failed to render"
            );
        }
    }

    #[test]
    fn renders_shapes_and_legacy_keys() {
        let (circle, width, height) = render_sticker("shapes:circle", 100).unwrap();
        assert_eq!((width, height), (512.0, 512.0));
        assert_eq!(rgba(&circle, 50, 50), [255, 255, 255, 255]);
        assert_eq!(circle.pixel(3, 3).unwrap().alpha(), 0);
        let (triangle, ..) = render_sticker("shapes:triangle", 100).unwrap();
        assert_eq!(triangle.pixel(50, 85).unwrap().alpha(), 0);
        // Unknown shapes resolve to the rectangle.
        let (fallback, ..) = render_sticker("shapes:blob", 100).unwrap();
        assert_eq!(fallback.pixel(1, 1).unwrap().alpha(), 255);
        assert!(render_sticker("logos:mdi:home", 100).is_none());
        assert!(render_sticker("flags:zz-not-a-flag", 100).is_none());
    }

    /// Writes sample renders of every graphic, mask type and a few stickers
    /// to `target/raster-samples/` for eyeballing.
    #[test]
    fn dump_samples() {
        use editor::{CustomMaskPathPoint, MaskType, StrokeAlign};
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/raster-samples");
        std::fs::create_dir_all(&dir).unwrap();
        let save =
            |name: &str, pixmap: &Pixmap| pixmap.save_png(dir.join(format!("{name}.png"))).unwrap();
        // Masks are white on transparent: show them over a dark grey.
        let on_dark = |pixmap: &Pixmap| {
            let mut background = Pixmap::new(pixmap.width(), pixmap.height()).unwrap();
            background.fill(tiny_skia::Color::from_rgba8(40, 40, 48, 255));
            background.draw_pixmap(
                0,
                0,
                pixmap.as_ref(),
                &tiny_skia::PixmapPaint::default(),
                Transform::identity(),
                None,
            );
            background
        };

        for definition in graphics::definitions() {
            let mut params = graphics::default_params(definition.id);
            save(
                &format!("graphic-{}", definition.id),
                &graphics::render_graphic(definition.id, &params, 256).unwrap(),
            );
            params.insert("fill".into(), ParamValue::Text("#3b82f6".into()));
            params.insert("stroke".into(), ParamValue::Text("#f59e0b".into()));
            params.insert("strokeWidth".into(), ParamValue::Number(16.0));
            params.insert("cornerRadius".into(), ParamValue::Number(30.0));
            for align in ["inside", "center", "outside"] {
                params.insert("strokeAlign".into(), ParamValue::Text(align.into()));
                let pixmap = graphics::render_graphic(definition.id, &params, 256).unwrap();
                save(
                    &format!("graphic-{}-stroke-{align}", definition.id),
                    &pixmap,
                );
            }
        }

        for mask_type in MaskType::ALL {
            let mut mask = crate::masks::default_mask(mask_type, 320.0, 180.0);
            mask.params.rotation = 20.0;
            mask.params.stroke_width = 6.0;
            mask.params.stroke_color = "#ff3366".into();
            mask.params.stroke_align = StrokeAlign::Outside;
            if mask_type == MaskType::Custom {
                let point = |id: &str, x: f64, y: f64, handle: f64| CustomMaskPathPoint {
                    id: id.into(),
                    x,
                    y,
                    in_x: -handle,
                    in_y: 0.0,
                    out_x: handle,
                    out_y: 0.0,
                };
                mask.params.path = Some(vec![
                    point("a", 0.0, -0.35, 0.2),
                    point("b", 0.3, 0.3, 0.0),
                    point("c", -0.3, 0.3, 0.0),
                ]);
                mask.params.closed = Some(true);
            }
            let name = format!("{mask_type:?}").to_lowercase();
            let (pixmap, _) = crate::masks::render_mask(&mask, 320, 180);
            save(&format!("mask-{name}"), &on_dark(&pixmap));
            if let Some(stroke) = crate::masks::render_mask_stroke(&mask, 320, 180) {
                save(&format!("mask-{name}-stroke"), &on_dark(&stroke));
            }
            if mask_type == MaskType::Split {
                mask.params.feather = 60.0;
                save(
                    "mask-split-feathered",
                    &on_dark(&crate::masks::render_mask(&mask, 320, 180).0),
                );
            }
        }

        for id in [
            "flags:NL",
            "flags:US",
            "flags:JP",
            "flags:BR",
            "flags:RS",
            "shapes:star",
            "shapes:hexagon",
        ] {
            let (pixmap, ..) = render_sticker(id, 256).unwrap();
            save(&format!("sticker-{}", id.replace(':', "-")), &pixmap);
        }
    }
}
