//! `try`: some textures' copies made several ways and laid out side by side, for settling how
//! copies are made by looking at them.

use crate::clean::Treatment;
use crate::scan::Found;
use crate::upscale::{self, Rgba, Upscaler};
use crate::{fidelity, models, nets, sheet};
use burn::tensor::Device;
use std::collections::HashMap;
use std::path::Path;

/// One way of making a copy: the models that draw it (`rule` for the build's own way) and
/// the treatment.
pub struct Variant {
    pub label: String,
    pub way: Way,
    pub treatment: Treatment,
}

/// Which networks draw a way's copy, by their ids in [`models::MODELS`].
#[derive(Debug, PartialEq)]
pub enum Way {
    /// The build's own way (`gentle`: held closer to the smooth enlargement), with `more`
    /// networks agreeing besides the build's, and `alpha` in place of the build's network for
    /// transparency when one is named.
    Build { gentle: bool, more: Vec<&'static str>, alpha: Option<&'static str> },
    /// What these networks agree on, for colour and for transparency, and nothing else of the
    /// build's way; none is the smooth enlargement.
    Agreed { colour: Vec<&'static str>, alpha: Vec<&'static str> },
}

impl Way {
    /// `rule` or `gentle`, then `+` and more networks to agree; or networks joined by `+`
    /// (`smooth` for none). Either may be followed by `/` and the networks for transparency:
    /// one in place of the build's for `rule` and `gentle`, any for the rest (without `/`,
    /// the build's, or none for `smooth` alone).
    pub fn parse(model: &str) -> Result<Way, String> {
        let (colour, alpha) = match model.split_once('/') {
            Some((colour, alpha)) => (colour, Some(alpha)),
            None => (model, None),
        };
        let names = |list: &str| -> Result<Vec<&'static str>, String> {
            let mut ids = Vec::new();
            for name in list.split('+').filter(|m| !m.is_empty()) {
                match name {
                    "smooth" => {}
                    "rule" | "gentle" => return Err(format!("{model}: `{name}` comes first, before any other model")),
                    _ => ids.push(models::find(name).ok_or_else(|| format!("{model}: unknown model {name}; `sb4-hd-pack models` lists them"))?.id),
                }
            }
            Ok(ids)
        };
        let (first, rest) = colour.split_once('+').unwrap_or((colour, ""));
        if first == "rule" || first == "gentle" {
            let alpha = match alpha.map(names).transpose()?.as_deref() {
                None => None,
                Some([one]) => Some(*one),
                Some(_) => return Err(format!("{model}: the build's way takes one model for transparency")),
            };
            return Ok(Way::Build { gentle: first == "gentle", more: names(rest)?, alpha });
        }
        let colour = names(colour)?;
        let alpha = match alpha {
            Some(alpha) => names(alpha)?,
            None if colour.is_empty() => Vec::new(),
            None => vec![models::find(models::DEFAULT_ALPHA).map_or(models::DEFAULT_ALPHA, |m| m.id)],
        };
        Ok(Way::Agreed { colour, alpha })
    }

    /// Every network the way uses besides the build's own.
    fn models(&self) -> Vec<&'static str> {
        match self {
            Way::Build { more, alpha, .. } => more.iter().copied().chain(*alpha).collect(),
            Way::Agreed { colour, alpha } => colour.iter().chain(alpha).copied().collect(),
        }
    }
}

impl Variant {
    /// `label=model:turns:gate:gate floor:range:range floor:dither`, the floors in 255ths, `-`
    /// for no gate or no range limit; what is left off is as the network draws it. The model
    /// (see [`Way::parse`]) is `rule` (the build's way: its networks, the second faithful one
    /// among them; `rule+model` has one more network agree), `gentle` (the same held closer to
    /// the smooth enlargement), `smooth` (no network) or models joined by `+` (what they agree
    /// on, and nothing else of the build's way), and may be followed by `/` and the models for
    /// transparency.
    pub fn parse(text: &str) -> Result<Variant, String> {
        let (label, spec) = text.split_once('=').ok_or_else(|| format!("{text}: expected label=model:turns:gate:floor:range:floor"))?;
        let mut parts = spec.split(':');
        let way = Way::parse(parts.next().filter(|m| !m.is_empty()).unwrap_or("rule"))?;
        let mut number = |default: f32| -> Result<f32, String> {
            match parts.next() {
                None | Some("") => Ok(default),
                Some("-") => Ok(f32::INFINITY),
                Some(v) => v.parse().map_err(|_| format!("{text}: {v} is not a number")),
            }
        };
        let turns = number(1.0)? as usize;
        let (gate, gate_floor, range, range_floor) = (number(f32::INFINITY)?, number(0.0)? / 255.0, number(f32::INFINITY)?, number(0.0)? / 255.0);
        let dither = number(0.0)?;
        Ok(Variant { label: label.to_string(), way, treatment: Treatment { turns, dither, gate, gate_floor, range, range_floor } })
    }
}

/// Makes each of `picked`'s copies each of the `variants`' ways and writes them to `out`: every
/// copy whole (`<key>-<column>.png`, column 0 the original drawn larger as the console would,
/// column 1 the copy in `pack` when there is one), sheets of `rows` textures cut to their
/// busiest 64 texels, and `index.tsv` naming each sheet's rows.
pub fn run(picked: &[&Found], variants: &[Variant], pack: Option<&Path>, models_dir: &Path, out: &Path, rows: usize, device: &Device) -> Result<(), String> {
    if rows == 0 {
        return Err("--rows must be at least 1".into());
    }
    let mut loaded: HashMap<&str, nets::Net> = HashMap::new();
    let mut wanted: Vec<&str> = vec![models::DEFAULT, models::DEFAULT_DRAWN, models::DEFAULT_ALPHA, models::DEFAULT_AGREEING];
    wanted.extend(variants.iter().flat_map(|v| v.way.models()));
    for id in wanted {
        if !loaded.contains_key(id) {
            let model = models::find(id).ok_or_else(|| format!("unknown model {id}"))?;
            let weights = crate::weights::Weights::load(&models_dir.join(model.file))?;
            loaded.insert(model.id, nets::Net::load(&weights, device)?);
        }
    }
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let net = |id: &str| loaded.get(id).ok_or_else(|| format!("model {id} is not loaded"));
    let nets = |ids: &[&str]| ids.iter().map(|id| net(id)).collect::<Result<Vec<_>, _>>();
    let mut index = String::new();
    let mut columns: Vec<String> = vec!["original".into()];
    columns.extend(pack.map(|_| "pack".to_string()));
    columns.extend(variants.iter().map(|v| v.label.clone()));
    index += &format!("# columns: {}\n", columns.join(", "));
    for (n, chunk) in picked.chunks(rows).enumerate() {
        let mut s = sheet::Sheet::new();
        for (r, f) in chunk.iter().enumerate() {
            let t = &f.texture;
            let wrap = (t.wrap_s, t.wrap_t);
            let original = upscale::decode_level(t, 0);
            let kind = upscale::kind_of(t, &f.uses, &original);
            let mut row = vec![upscale::bilinear(&original, 4, wrap)];
            if let Some(pack) = pack {
                row.push(crate::audit::copy_of(pack, f).unwrap_or_else(|| blank(&original)));
            }
            let mut notes = Vec::new();
            for v in variants {
                let (more, alpha): (&[&str], _) = match &v.way {
                    Way::Build { more, alpha, .. } => (more, alpha.unwrap_or(models::DEFAULT_ALPHA)),
                    Way::Agreed { .. } => (&[], models::DEFAULT_ALPHA),
                };
                // The build's second faithful network, and any more the way names.
                let mut agreeing = vec![models::DEFAULT_AGREEING];
                agreeing.extend(more.iter().filter(|m| **m != models::DEFAULT_AGREEING));
                let up = Upscaler {
                    net: net(models::DEFAULT)?,
                    drawn_net: net(models::DEFAULT_DRAWN)?,
                    alpha_net: net(alpha)?,
                    device,
                    pad: 16,
                    tile: 256,
                    treatment: v.treatment,
                    agreeing: nets(&agreeing)?,
                };
                let cleaned = up.cleaned(&original, kind, wrap);
                let copy = match &v.way {
                    Way::Build { gentle, .. } => up.make(&original, kind, wrap, if *gentle { upscale::Make::Gentle } else { upscale::Make::Network }),
                    Way::Agreed { colour, alpha } => up.upscale_with(&original, kind, wrap, &nets(colour)?, &nets(alpha)?),
                };
                let m = fidelity::measure(&cleaned, &copy, wrap);
                notes.push(format!("{} kept {:.2} excess {:.1}", v.label, m.kept, m.excess));
                row.push(fidelity::true_to(&cleaned, copy.clone(), kind, wrap).unwrap_or(copy));
            }
            for (c, img) in row.iter().enumerate() {
                sheet::write_png(&out.join(format!("{:016x}-{c}.png", f.key)), img)?;
            }
            let (x, y, w, h) = sheet::busiest_window(&original, 64);
            s.push_row(row.iter().map(|i| sheet::crop(i, x * 4, y * 4, w * 4, h * 4)).collect());
            index += &format!("{n:03}\t{}\t{:016x}\t{}|{} fmt {} {}x{} wrap {:?}/{:?}\t{}\n", r + 1, f.key, t.source, t.name, t.format, t.width, t.height, t.wrap_s, t.wrap_t, notes.join("; "));
        }
        sheet::write_png(&out.join(format!("sheet-{n:03}.png")), &s.render())?;
        eprintln!("sheet {n}: {} textures", chunk.len());
    }
    std::fs::write(out.join("index.tsv"), index).map_err(|e| e.to_string())
}

/// A clear picture four times `original`'s size, for a copy the pack does not have.
fn blank(original: &Rgba) -> Rgba {
    Rgba { width: original.width * 4, height: original.height * 4, pixels: vec![0; (original.width * original.height * 64) as usize] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_written_way_is_read_or_refused_and_none_panics() {
        let build = |gentle, more: &[&'static str], alpha| Ok(Way::Build { gentle, more: more.to_vec(), alpha });
        let agreed = |colour: &[&'static str], alpha: &[&'static str]| Ok(Way::Agreed { colour: colour.to_vec(), alpha: alpha.to_vec() });
        // The build's way, with another network for transparency in place of its own.
        assert_eq!(Way::parse("rule"), build(false, &[], None));
        assert_eq!(Way::parse("rule/hdcube-alpha"), build(false, &[], Some("hdcube-alpha")));
        assert_eq!(Way::parse("gentle/hdcube-alpha"), build(true, &[], Some("hdcube-alpha")));
        assert_eq!(Way::parse("rule+pbrify-v4+hdcube3/hdcube-alpha"), build(false, &["pbrify-v4", "hdcube3"], Some("hdcube-alpha")));
        // Networks that agree, with those for transparency after `/`.
        assert_eq!(Way::parse("hdcube3+pbrify-v4/hdcube-alpha"), agreed(&["hdcube3", "pbrify-v4"], &["hdcube-alpha"]));
        assert_eq!(Way::parse("hdcube3"), agreed(&["hdcube3"], &[models::DEFAULT_ALPHA]));
        assert_eq!(Way::parse("hdcube3/smooth"), agreed(&["hdcube3"], &[]));
        assert_eq!(Way::parse("smooth"), agreed(&[], &[]));
        assert_eq!(Way::parse("smooth/hdcube-alpha"), agreed(&[], &["hdcube-alpha"]));
        // What names no network, or names `rule` out of place, is an error that says so.
        for (way, says) in [
            ("auto", "unknown model auto"),
            ("hdcube3+nosuch", "unknown model nosuch"),
            ("hdcube3/nosuch", "unknown model nosuch"),
            ("rule+pbrify-v4/hdcube-alpha+nosuch", "unknown model nosuch"),
            ("hdcube3+rule", "`rule` comes first"),
            ("rule/hdcube-alpha+hdcube3", "one model for transparency"),
            ("rule/smooth", "one model for transparency"),
        ] {
            let error = Way::parse(way).expect_err(way);
            assert!(error.contains(says), "{way}: {error}");
        }
        // Every network a way names is one the try loads.
        assert_eq!(Way::parse("rule+hdcube3/hdcube-alpha").unwrap().models(), ["hdcube3", "hdcube-alpha"]);
        assert_eq!(Way::parse("hdcube3+pbrify-v4/hdcube-alpha").unwrap().models(), ["hdcube3", "pbrify-v4", "hdcube-alpha"]);
        // And a whole way: the model left off is the build's.
        let v = Variant::parse("x=:1:2:1:0.15:2:2.5").unwrap();
        assert_eq!((v.label.as_str(), v.way, v.treatment.dither), ("x", Way::Build { gentle: false, more: Vec::new(), alpha: None }, 2.5));
        assert!(Variant::parse("x=auto:1").is_err());
    }
}
